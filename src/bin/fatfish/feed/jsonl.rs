//! Streaming JSONL line reader over a reused 256 KiB buffer, plus shared
//! symlink-refusing `lstat` directory walking and metadata helpers for feeders.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::ops::ControlFlow;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use time::OffsetDateTime;
use zeroize::Zeroizing;

/// Reused streaming read buffer size (256 KiB).
pub(super) const BUF_CAPACITY: usize = 256 * 1024;
/// Maximum single JSONL line length kept in memory (8 MiB). Lines exceeding this
/// cap are skipped by scanning forward to the next `\n` without unbounded allocation.
pub(super) const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
/// Racy-stat safety margin (2 seconds), matching git's racy-index rule.
pub(super) const RACY_MARGIN_NS: i128 = 2_000_000_000;

/// Portable POSIX file stat fields for HMAC stat-tagging and window checks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct FileStat {
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime_sec: i64,
    pub mtime_nsec: i64,
    pub ctime_sec: i64,
    pub ctime_nsec: i64,
    pub birth_sec: Option<i64>,
}

impl FileStat {
    pub(super) fn from_meta(meta: &fs::Metadata) -> Self {
        let birth_sec = meta
            .created()
            .ok()
            .and_then(|st| st.duration_since(UNIX_EPOCH).ok())
            .and_then(|d| i64::try_from(d.as_secs()).ok());
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.len(),
            mtime_sec: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
            ctime_sec: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
            birth_sec,
        }
    }

    pub(super) fn mtime_ns(&self) -> i128 {
        i128::from(self.mtime_sec) * 1_000_000_000 + i128::from(self.mtime_nsec)
    }

    /// True when the file's mtime is at least 2 seconds older than `sweep_start`.
    pub(super) fn mtime_at_least_2s_before(&self, sweep_start: SystemTime) -> bool {
        let Some(sweep_ns) = system_time_ns(sweep_start) else {
            return false;
        };
        self.mtime_ns().saturating_add(RACY_MARGIN_NS) <= sweep_ns
    }

    /// True when the file's mtime is at or after `since`.
    pub(super) fn modified_since(&self, since: SystemTime) -> bool {
        let Some(since_ns) = system_time_ns(since) else {
            return true;
        };
        self.mtime_ns() >= since_ns
    }

    pub(super) fn mtime_odt(&self) -> Option<OffsetDateTime> {
        OffsetDateTime::from_unix_timestamp(self.mtime_sec).ok()
    }

    pub(super) fn birth_odt(&self) -> Option<OffsetDateTime> {
        self.birth_sec
            .and_then(|secs| OffsetDateTime::from_unix_timestamp(secs).ok())
    }

    /// Key for sorting dirty files newest-mtime first.
    pub(super) fn mtime_sort_key(&self) -> (i64, i64) {
        (self.mtime_sec, self.mtime_nsec)
    }
}

/// Directory stat tuple for skipping `readdir` on unchanged directories inside `fatfish rpc`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct DirStat {
    dev: u64,
    ino: u64,
    size: u64,
    mtime_sec: i64,
    mtime_nsec: i64,
    ctime_sec: i64,
    ctime_nsec: i64,
}

impl DirStat {
    fn from_meta(meta: &fs::Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.len(),
            mtime_sec: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
            ctime_sec: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
        }
    }

    fn mtime_at_least_2s_before(&self, sweep_start: SystemTime) -> bool {
        let Some(sweep_ns) = system_time_ns(sweep_start) else {
            return false;
        };
        let mtime_ns = i128::from(self.mtime_sec) * 1_000_000_000 + i128::from(self.mtime_nsec);
        mtime_ns.saturating_add(RACY_MARGIN_NS) <= sweep_ns
    }
}

/// One non-symlink directory entry cached across steady RPC sync ticks.
#[derive(Clone, Debug)]
pub(super) struct CachedDirEntry {
    pub name: OsString,
    pub is_dir: bool,
    pub is_file: bool,
}

/// In-memory directory listing cache (`dir_path -> (dir_stat, entries)`) so unchanged
/// directories skip `readdir` completely on steady ticks inside `fatfish rpc`.
#[derive(Default)]
pub(super) struct DirListingCache {
    entries: HashMap<PathBuf, (DirStat, Arc<[CachedDirEntry]>)>,
}

impl DirListingCache {
    /// Lists non-symlink entries in `dir`. When `use_cache` is true and `dir`'s `lstat`
    /// matches the cached entry (and is at least 2 seconds older than `sweep_start`),
    /// returns the cached listing without calling `readdir`.
    pub(super) fn list(
        &mut self,
        dir: &Path,
        sweep_start: SystemTime,
        use_cache: bool,
    ) -> Option<Arc<[CachedDirEntry]>> {
        let meta = fs::symlink_metadata(dir).ok()?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            self.entries.remove(dir);
            return None;
        }
        let stat = DirStat::from_meta(&meta);
        if use_cache
            && stat.mtime_at_least_2s_before(sweep_start)
            && let Some((cached_stat, list)) = self.entries.get(dir)
            && *cached_stat == stat
        {
            return Some(Arc::clone(list));
        }
        let rd = fs::read_dir(dir).ok()?;
        let mut out = Vec::new();
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let is_dir = ft.is_dir();
            let is_file = ft.is_file();
            if is_dir || is_file {
                out.push(CachedDirEntry {
                    name: entry.file_name(),
                    is_dir,
                    is_file,
                });
            }
        }
        let arc: Arc<[CachedDirEntry]> = out.into();
        if use_cache {
            self.entries
                .insert(dir.to_path_buf(), (stat, Arc::clone(&arc)));
        }
        Some(arc)
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Lists non-symlink entries in `dir`, optionally backed by a `DirListingCache`.
pub(super) fn list_dir(
    dir: &Path,
    cache: Option<&mut DirListingCache>,
    sweep_start: SystemTime,
    use_cache: bool,
) -> Option<Arc<[CachedDirEntry]>> {
    if let Some(cache) = cache {
        return cache.list(dir, sweep_start, use_cache);
    }
    let meta = fs::symlink_metadata(dir).ok()?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return None;
    }
    let rd = fs::read_dir(dir).ok()?;
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let is_dir = ft.is_dir();
        let is_file = ft.is_file();
        if is_dir || is_file {
            out.push(CachedDirEntry {
                name: entry.file_name(),
                is_dir,
                is_file,
            });
        }
    }
    Some(out.into())
}

/// Stats a regular, non-symlink file via `lstat`. Returns `None` for symlinks,
/// directories, missing files, or special nodes.
pub(super) fn lstat_regular(path: &Path) -> Option<FileStat> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return None;
    }
    Some(FileStat::from_meta(&meta))
}

/// Opens a regular, non-symlink file with `O_NOFOLLOW | O_CLOEXEC` and verifies
/// via `fstat` that it is a regular file.
pub(super) fn open_regular_nofollow(path: &Path) -> std::io::Result<(File, FileStat)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        return Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok((file, FileStat::from_meta(&meta)))
}

fn system_time_ns(st: SystemTime) -> Option<i128> {
    st.duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| i128::from(d.as_secs()) * 1_000_000_000 + i128::from(d.subsec_nanos()))
}

/// Outcome of streaming a JSONL file or reader slice.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct StreamOutcome {
    /// Byte offset right after the last complete `\n`-terminated line processed.
    /// Partial trailing lines without `\n` do NOT advance `consumed_offset`.
    pub consumed_offset: u64,
    /// True when streaming paused cleanly at a newline boundary due to `deadline`.
    pub hit_deadline: bool,
    /// Number of lines exceeding `MAX_LINE_BYTES` (8 MiB) skipped without buffering.
    pub oversized_lines: usize,
}

/// Streaming JSONL reader over a reused 256 KiB zeroizing buffer.
///
/// Never loads an entire transcript file into memory; skips lines over 8 MiB by
/// scanning forward to `\n`; supports resuming from `start_offset` and pausing
/// cleanly at a newline boundary when `deadline` elapses.
pub(super) struct JsonlReader {
    buf: Zeroizing<Vec<u8>>,
    line_buf: Zeroizing<Vec<u8>>,
}

impl Default for JsonlReader {
    fn default() -> Self {
        Self::new()
    }
}

impl JsonlReader {
    pub(super) fn new() -> Self {
        let buf = vec![0; BUF_CAPACITY];
        Self {
            buf: Zeroizing::new(buf),
            line_buf: Zeroizing::new(Vec::new()),
        }
    }

    /// Streams lines from `file` starting at `start_offset`.
    /// When `flush_eof` is false (tailing mode), any partial trailing bytes without `\n`
    /// are left unconsumed so they wait for the next tick.
    pub(super) fn stream_file(
        &mut self,
        file: &mut File,
        file_len: u64,
        start_offset: u64,
        deadline: Option<Instant>,
        flush_eof: bool,
        on_line: impl FnMut(&[u8]) -> ControlFlow<()>,
    ) -> std::io::Result<StreamOutcome> {
        file.seek(SeekFrom::Start(start_offset))?;
        self.stream_reader(
            file,
            start_offset,
            Some(file_len),
            deadline,
            flush_eof,
            on_line,
        )
    }

    /// Streams lines from any `Read` source starting at logical byte offset `start_offset`.
    pub(super) fn stream_reader<R: Read>(
        &mut self,
        mut reader: R,
        start_offset: u64,
        known_len: Option<u64>,
        deadline: Option<Instant>,
        flush_eof: bool,
        mut on_line: impl FnMut(&[u8]) -> ControlFlow<()>,
    ) -> std::io::Result<StreamOutcome> {
        self.line_buf.clear();
        let mut consumed_offset = start_offset;
        let mut pending_bytes: u64 = 0;
        let mut oversized = false;
        let mut oversized_lines = 0usize;
        let mut processed_any_line = false;
        let mut lines_since_check = 0usize;
        let mut pos = 0usize;
        let mut end = 0usize;

        loop {
            if pos == end {
                if pending_bytes == 0
                    && processed_any_line
                    && let Some(dl) = deadline
                    && Instant::now() >= dl
                    && known_len.is_none_or(|len| consumed_offset < len)
                {
                    return Ok(StreamOutcome {
                        consumed_offset,
                        hit_deadline: true,
                        oversized_lines,
                    });
                }
                pos = 0;
                end = read_retry(&mut reader, &mut self.buf)?;
                if end == 0 {
                    if flush_eof && !oversized && !self.line_buf.is_empty() {
                        let _ = on_line(&self.line_buf);
                    }
                    self.clear_line_buf();
                    return Ok(StreamOutcome {
                        consumed_offset,
                        hit_deadline: false,
                        oversized_lines,
                    });
                }
            }

            if pending_bytes == 0
                && processed_any_line
                && lines_since_check >= 64
                && let Some(dl) = deadline
            {
                lines_since_check = 0;
                if Instant::now() >= dl {
                    return Ok(StreamOutcome {
                        consumed_offset,
                        hit_deadline: true,
                        oversized_lines,
                    });
                }
            }

            if let Some(rel_nl) = self.buf[pos..end].iter().position(|&b| b == b'\n') {
                let chunk = &self.buf[pos..pos + rel_nl];
                let step = (rel_nl + 1) as u64;
                pos += rel_nl + 1;

                if oversized {
                    consumed_offset += pending_bytes + step;
                    pending_bytes = 0;
                    oversized = false;
                    oversized_lines += 1;
                    processed_any_line = true;
                    lines_since_check += 1;
                    continue;
                }

                if self.line_buf.is_empty() {
                    consumed_offset += step;
                    processed_any_line = true;
                    lines_since_check += 1;
                    if on_line(chunk).is_break() {
                        return Ok(StreamOutcome {
                            consumed_offset,
                            hit_deadline: false,
                            oversized_lines,
                        });
                    }
                } else if self.line_buf.len().saturating_add(chunk.len()) > MAX_LINE_BYTES {
                    consumed_offset += pending_bytes + step;
                    pending_bytes = 0;
                    self.clear_line_buf();
                    oversized_lines += 1;
                    processed_any_line = true;
                    lines_since_check += 1;
                } else {
                    self.line_buf.extend_from_slice(chunk);
                    consumed_offset += pending_bytes + step;
                    pending_bytes = 0;
                    processed_any_line = true;
                    lines_since_check += 1;
                    let ctrl = on_line(&self.line_buf);
                    self.clear_line_buf();
                    if ctrl.is_break() {
                        return Ok(StreamOutcome {
                            consumed_offset,
                            hit_deadline: false,
                            oversized_lines,
                        });
                    }
                }
            } else {
                let chunk = &self.buf[pos..end];
                pos = end;
                pending_bytes += chunk.len() as u64;
                if !oversized {
                    if self.line_buf.len().saturating_add(chunk.len()) > MAX_LINE_BYTES {
                        self.clear_line_buf();
                        oversized = true;
                    } else {
                        self.line_buf.extend_from_slice(chunk);
                    }
                }
            }
        }
    }

    fn clear_line_buf(&mut self) {
        self.line_buf.clear();
        if self.line_buf.capacity() > BUF_CAPACITY {
            *self.line_buf = Vec::new();
        }
    }
}

fn read_retry(reader: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    loop {
        match reader.read(buf) {
            Ok(n) => return Ok(n),
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};
    use std::time::Duration;

    use super::*;

    #[test]
    fn streams_multi_chunk_partial_tail_and_skips_over_8mib_line() {
        let mut data = Vec::new();
        data.extend_from_slice(b"line-1\n");
        let after_1 = data.len() as u64;
        // 300 KiB line crossing the 256 KiB buffer boundary.
        let medium = vec![b'm'; 300 * 1024];
        data.extend_from_slice(&medium);
        data.push(b'\n');
        // 8.5 MiB oversized line must be skipped cleanly without OOM.
        data.extend(std::iter::repeat_n(b'x', MAX_LINE_BYTES + 512 * 1024));
        data.push(b'\n');
        data.extend_from_slice(b"line-after-giant\n");
        let after_giant = data.len() as u64;
        // Partial trailing line without `\n`.
        data.extend_from_slice(b"partial-no-nl");

        let mut reader = JsonlReader::new();
        let mut seen: Vec<Vec<u8>> = Vec::new();
        let out = reader
            .stream_reader(
                Cursor::new(&data),
                0,
                Some(data.len() as u64),
                None,
                false,
                |line| {
                    seen.push(line.to_vec());
                    ControlFlow::Continue(())
                },
            )
            .unwrap();
        assert_eq!(out.consumed_offset, after_giant);
        assert!(!out.hit_deadline);
        assert_eq!(out.oversized_lines, 1);
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[0], b"line-1");
        assert_eq!(seen[1], medium);
        assert_eq!(seen[2], b"line-after-giant");

        // Now simulate the writer finishing the partial trailing line + appending another.
        data.extend_from_slice(b"-done\nline-final\n");
        seen.clear();
        let out2 = reader
            .stream_reader(
                Cursor::new(&data[after_giant as usize..]),
                after_giant,
                Some(data.len() as u64),
                None,
                false,
                |line| {
                    seen.push(line.to_vec());
                    ControlFlow::Continue(())
                },
            )
            .unwrap();
        assert_eq!(out2.consumed_offset, data.len() as u64);
        assert_eq!(
            seen,
            vec![b"partial-no-nl-done".to_vec(), b"line-final".to_vec()]
        );

        // Early stop via ControlFlow::Break advances consumed_offset only to line 1's newline.
        seen.clear();
        let out3 = reader
            .stream_reader(
                Cursor::new(&data),
                0,
                Some(data.len() as u64),
                None,
                false,
                |line| {
                    seen.push(line.to_vec());
                    ControlFlow::Break(())
                },
            )
            .unwrap();
        assert_eq!(out3.consumed_offset, after_1);
        assert_eq!(seen, vec![b"line-1".to_vec()]);
    }

    #[test]
    fn deadline_pauses_cleanly_at_newline_and_resumes_to_exact_completion() {
        let dir =
            std::env::temp_dir().join(format!("fatfish-jsonl-deadline-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.jsonl");
        {
            let mut f = File::create(&path).unwrap();
            for i in 0..400u32 {
                writeln!(f, "{{\"i\":{i}}}").unwrap();
            }
        }
        let (mut file, stat) = open_regular_nofollow(&path).unwrap();
        let mut reader = JsonlReader::new();
        let mut collected = Vec::new();
        // Expired deadline: must process at least one 64-line chunk, pause cleanly at `\n`,
        // and resume from `consumed_offset` to read every remaining line exactly once.
        let past = Instant::now() - Duration::from_millis(1);
        let first = reader
            .stream_file(&mut file, stat.size, 0, Some(past), false, |line| {
                collected.push(String::from_utf8(line.to_vec()).unwrap());
                ControlFlow::Continue(())
            })
            .unwrap();
        assert!(first.hit_deadline);
        assert!(first.consumed_offset > 0 && first.consumed_offset < stat.size);
        let count_first = collected.len();
        assert!(count_first > 0 && count_first < 400);

        let second = reader
            .stream_file(
                &mut file,
                stat.size,
                first.consumed_offset,
                None,
                false,
                |line| {
                    collected.push(String::from_utf8(line.to_vec()).unwrap());
                    ControlFlow::Continue(())
                },
            )
            .unwrap();
        assert!(!second.hit_deadline);
        assert_eq!(second.consumed_offset, stat.size);
        assert_eq!(collected.len(), 400);
        for (i, line) in collected.iter().enumerate() {
            assert_eq!(line, &format!("{{\"i\":{i}}}"));
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
