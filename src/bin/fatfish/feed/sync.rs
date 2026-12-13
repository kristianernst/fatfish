//! Resumable multi-feeder sync engine for `fatfish feed-sync` and RPC `"sync"`.
//!
//! Checks `sync_token` and `source_hold` on a read-only `Reader` / warm `ReaderCache`
//! (zero writer opens on clean ticks), maintains an in-memory `SyncSessionCache`
//! inside `fatfish rpc` so unchanged directories skip `readdir`, sorts dirty files
//! newest-mtime first, processes up to `budget_ms` (default 250 ms, clamped 50..=5000),
//! persists `feed-stat.v1` atomically without fsync, and opens `Engine` ONLY when
//! newly parsed lines need to be ingested via `ingest_feed_lines`.

use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use fatfish::clock::MonotonicClock;
use fatfish::engine::{Engine, Error, Line, Paths, Reader, ReaderCache, Reads, Status, SyncToken};
use fatfish::ids::Feeder;
use serde::Serialize;
use serde_json::json;
use time::OffsetDateTime;

use super::agents;
use super::aider;
use super::cache::{
    CacheEntry, CacheFileId, CacheKey, SLOT_AIDER, SLOT_CLAUDE, SLOT_CODEX, SLOT_CURSOR,
    SLOT_MARKDOWN, SLOT_SHELL, StatCache, cache_path,
};
use super::claude;
use super::codex;
use super::cursor;
use super::gemini;
use super::jsonl::{DirListingCache, FileStat, JsonlReader, open_regular_nofollow};
use super::markdown;
use super::opencode;
use super::shell;
use super::{MAX_CHUNK_BYTES, MAX_CHUNK_LINES};
use crate::{Cli, Fail, Ordered, emit, say};

pub(crate) const DEFAULT_BUDGET_MS: u64 = 250;
pub(crate) const MIN_BUDGET_MS: u64 = 50;
pub(crate) const MAX_BUDGET_MS: u64 = 5000;

const ALL_FILE_FEEDERS: [Feeder; 5] = [
    Feeder::Shell,
    Feeder::Transcript,
    Feeder::Codex,
    Feeder::Cursor,
    Feeder::Note,
];

const KNOWN_ADAPTERS: &[&str] = &[
    aider::ADAPTER_NAME,
    gemini::ADAPTER_NAME,
    opencode::ADAPTER_NAME,
];

#[derive(Clone, Debug)]
pub(crate) struct SyncOptions {
    pub feeders: Option<Vec<Feeder>>,
    pub budget_ms: u64,
    pub no_cache: bool,
}

impl Default for SyncOptions {
    fn default() -> Self {
        Self {
            feeders: None,
            budget_ms: DEFAULT_BUDGET_MS,
            no_cache: false,
        }
    }
}

/// Exact wire-contract reply payload for RPC `"sync"` and CLI `feed-sync --json`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub(crate) struct SyncReport {
    pub stored: usize,
    pub duplicates: usize,
    pub tombstoned: usize,
    pub skipped_secrets: usize,
    pub rejected: usize,
    pub complete: bool,
    pub dirty_files: usize,
    pub scanned_files: usize,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct KeyMetaId {
    dev: u64,
    ino: u64,
    len: u64,
    mtime_sec: i64,
    mtime_nsec: i64,
}

impl KeyMetaId {
    fn stat(path: &Path) -> Option<Self> {
        let meta = fs::symlink_metadata(path).ok()?;
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() != 32 {
            return None;
        }
        Some(Self {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            mtime_sec: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
        })
    }
}

/// Long-lived in-memory session cache inside `fatfish rpc`: caches directory listings
/// `(dir_path -> dir_stat, entries)` to skip `readdir` on unchanged dirs, keeps the
/// 256 KiB JSONL buffer allocated, and caches the derived `feed-stat.v1` key & table.
#[derive(Default)]
pub(crate) struct SyncSessionCache {
    dir_cache: DirListingCache,
    jsonl_reader: Option<JsonlReader>,
    cached_key: Option<(KeyMetaId, CacheKey)>,
    cached_stat: Option<(CacheFileId, StatCache)>,
}

impl SyncSessionCache {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn cache_key(&mut self, paths: &Paths) -> Result<&CacheKey, Error> {
        let current_id = KeyMetaId::stat(&paths.key);
        let matches = current_id.is_some()
            && self
                .cached_key
                .as_ref()
                .is_some_and(|(id, _)| Some(*id) == current_id);
        if !matches {
            let key = CacheKey::derive(paths)?;
            let id = KeyMetaId::stat(&paths.key).ok_or_else(|| Error::of("key_invalid"))?;
            self.cached_key = Some((id, key));
        }
        Ok(&self.cached_key.as_ref().expect("set above").1)
    }

    fn put_stat_cache(&mut self, paths: &Paths, id: Option<CacheFileId>, cache: StatCache) {
        if let Some(id) = id.or_else(|| CacheFileId::stat(&cache_path(paths))) {
            self.cached_stat = Some((id, cache));
        } else {
            self.cached_stat = None;
        }
    }

    fn reader_mut(&mut self) -> &mut JsonlReader {
        self.jsonl_reader.get_or_insert_with(JsonlReader::new)
    }
}

struct ReadSnapshot {
    token: SyncToken,
    consented: Vec<Feeder>,
    /// True when every consented file feeder in `ALL_FILE_FEEDERS` is included in `consented`,
    /// allowing `retain_tags` to prune removed files from `feed-stat.v1` on a complete sweep.
    covers_all_consented: bool,
    feed_roots: Vec<String>,
    aider_enabled: bool,
    gemini_enabled: bool,
    opencode_enabled: bool,
    extra: Vec<&'static agents::Adapter>,
}

fn read_snapshot(
    paths: &Paths,
    clock: Rc<MonotonicClock>,
    wait: Duration,
    requested: Option<&[Feeder]>,
    reader_cache: Option<&mut ReaderCache>,
) -> Result<ReadSnapshot, Error> {
    let probe = |r: &Reader| -> Result<ReadSnapshot, Error> {
        let token = r.sync_token()?;
        let candidates: Vec<Feeder> = match requested {
            Some(list) => {
                let mut deduped = Vec::new();
                for &f in list {
                    if ALL_FILE_FEEDERS.contains(&f) && !deduped.contains(&f) {
                        deduped.push(f);
                    }
                }
                deduped
            }
            None => ALL_FILE_FEEDERS.to_vec(),
        };
        let mut consented = Vec::with_capacity(candidates.len());
        for feeder in &candidates {
            if r.source_hold(*feeder)?.is_none() {
                consented.push(*feeder);
            }
        }
        let covers_all_consented = if requested.is_none() {
            true
        } else {
            let mut all_covered = true;
            for &f in &ALL_FILE_FEEDERS {
                if !candidates.contains(&f) && r.source_hold(f)?.is_none() {
                    all_covered = false;
                    break;
                }
            }
            all_covered
        };
        let adapters = if consented.contains(&Feeder::Transcript) {
            r.agent_adapters()?
        } else {
            Vec::new()
        };
        let aider_enabled = adapters.iter().any(|a| a == aider::ADAPTER_NAME);
        let gemini_enabled = adapters.iter().any(|a| a == gemini::ADAPTER_NAME);
        let opencode_enabled = adapters.iter().any(|a| a == opencode::ADAPTER_NAME);
        let feed_roots = if consented.contains(&Feeder::Note) || aider_enabled {
            r.feed_roots()?
        } else {
            Vec::new()
        };
        Ok(ReadSnapshot {
            token,
            consented,
            covers_all_consented,
            feed_roots,
            aider_enabled,
            gemini_enabled,
            opencode_enabled,
            extra: agents::ADAPTERS
                .iter()
                .filter(|a| adapters.iter().any(|id| id == a.id))
                .collect(),
        })
    };

    if let Some(rc) = reader_cache {
        rc.with_reader(paths, clock, wait, probe)
    } else {
        let reader = Reader::open(paths, clock, wait)?;
        probe(&reader)
    }
}

enum DirtyWork {
    Shell {
        path: PathBuf,
        stat: FileStat,
        path_tag: Option<[u8; 16]>,
    },
    Claude {
        path: PathBuf,
        stat: FileStat,
        project: String,
        path_tag: Option<[u8; 16]>,
    },
    Codex {
        path: PathBuf,
        stat: FileStat,
        path_tag: Option<[u8; 16]>,
    },
    Cursor {
        path: PathBuf,
        stat: FileStat,
        session_id: String,
        locator: String,
        path_tag: Option<[u8; 16]>,
    },
    Markdown {
        path: PathBuf,
        stat: FileStat,
        locator: String,
        path_tag: Option<[u8; 16]>,
    },
    Aider {
        path: PathBuf,
        stat: FileStat,
        path_tag: Option<[u8; 16]>,
    },
    Gemini {
        path: PathBuf,
        stat: FileStat,
        path_tag: Option<[u8; 16]>,
    },
    Agent {
        adapter: &'static agents::Adapter,
        path: PathBuf,
        stat: FileStat,
        path_tag: Option<[u8; 16]>,
    },
    OpenCode {
        path: PathBuf,
        stat: FileStat,
        path_tag: Option<[u8; 16]>,
    },
}

impl DirtyWork {
    fn sort_key(&self) -> ((i64, i64), &Path) {
        match self {
            Self::Shell { path, stat, .. }
            | Self::Claude { path, stat, .. }
            | Self::Codex { path, stat, .. }
            | Self::Cursor { path, stat, .. }
            | Self::Markdown { path, stat, .. }
            | Self::Aider { path, stat, .. }
            | Self::Gemini { path, stat, .. }
            | Self::Agent { path, stat, .. }
            | Self::OpenCode { path, stat, .. } => (stat.mtime_sort_key(), path.as_path()),
        }
    }
}

/// Runs one resumable sync slice (used by both CLI `feed-sync` and RPC `"sync"`).
pub(crate) fn run_sync(
    paths: &Paths,
    wait: Duration,
    opts: &SyncOptions,
    mut session: Option<&mut SyncSessionCache>,
    mut reader_cache: Option<&mut ReaderCache>,
) -> Result<SyncReport, Error> {
    let clock = Rc::new(MonotonicClock::default());
    let snap = read_snapshot(
        paths,
        clock.clone(),
        wait,
        opts.feeders.as_deref(),
        reader_cache.as_deref_mut(),
    )?;
    if snap.consented.is_empty() {
        return Ok(SyncReport {
            complete: true,
            ..SyncReport::default()
        });
    }

    let sweep_start = SystemTime::now();
    let now = OffsetDateTime::now_utc();
    let budget_ms = opts.budget_ms.clamp(MIN_BUDGET_MS, MAX_BUDGET_MS);
    let deadline = Instant::now() + Duration::from_millis(budget_ms);
    let use_cache = !opts.no_cache;

    // Prepare CacheKey and StatCache (reusing SyncSessionCache when available in rpc).
    let owned_key = if use_cache && session.is_none() {
        Some(CacheKey::derive(paths)?)
    } else {
        None
    };
    let stat_cache: Option<StatCache> = if use_cache {
        if let Some(sess) = session.as_deref_mut() {
            let _ = sess.cache_key(paths)?;
            Some(StatCache::load_or_reuse(sess, paths, &snap.token))
        } else {
            let key = owned_key.as_ref().expect("derived above");
            Some(StatCache::load(paths, key, &snap.token).0)
        }
    } else {
        None
    };

    let mut scanned_files = 0usize;
    let mut live_tags: HashSet<[u8; 16]> = HashSet::new();
    let mut dirty: Vec<DirtyWork> = Vec::new();

    // Helper closure over key + stat_cache for clean/dirty classification.
    let mut classify = |slot: u8,
                        path: &Path,
                        stat: &FileStat,
                        key: Option<&CacheKey>,
                        cache: Option<&StatCache>|
     -> (bool, Option<[u8; 16]>) {
        scanned_files += 1;
        if let (Some(k), Some(c)) = (key, cache) {
            let pt = k.path_tag(slot, path);
            live_tags.insert(pt);
            let st = k.stat_tag(stat);
            if c.is_clean(&pt, &st, stat, sweep_start) {
                return (true, Some(pt));
            }
            return (false, Some(pt));
        }
        (false, None)
    };

    if !use_cache && let Some(sess) = session.as_deref_mut() {
        sess.dir_cache.clear();
    }

    // Walk consented feeders.
    for &feeder in &snap.consented {
        match feeder {
            Feeder::Shell => {
                let files = shell::discover_files();
                let key = active_key(use_cache, session.as_deref(), owned_key.as_ref());
                for (path, stat) in files {
                    let (clean, pt) = classify(SLOT_SHELL, &path, &stat, key, stat_cache.as_ref());
                    if !clean {
                        dirty.push(DirtyWork::Shell {
                            path,
                            stat,
                            path_tag: pt,
                        });
                    }
                }
            }
            Feeder::Transcript => {
                if let Some(root) = claude::default_root() {
                    let dir_cache = session.as_deref_mut().map(|s| &mut s.dir_cache);
                    let files = claude::discover_files(&root, dir_cache, sweep_start, use_cache);
                    let key = active_key(use_cache, session.as_deref(), owned_key.as_ref());
                    for (path, stat, project) in files {
                        let (clean, pt) =
                            classify(SLOT_CLAUDE, &path, &stat, key, stat_cache.as_ref());
                        if !clean {
                            dirty.push(DirtyWork::Claude {
                                path,
                                stat,
                                project,
                                path_tag: pt,
                            });
                        }
                    }
                }
                if snap.aider_enabled {
                    let files = aider::discover_files(&snap.feed_roots, sweep_start);
                    let key = active_key(use_cache, session.as_deref(), owned_key.as_ref());
                    for (path, stat) in files {
                        let (clean, pt) =
                            classify(SLOT_AIDER, &path, &stat, key, stat_cache.as_ref());
                        if !clean {
                            dirty.push(DirtyWork::Aider {
                                path,
                                stat,
                                path_tag: pt,
                            });
                        }
                    }
                }
                if snap.gemini_enabled {
                    let files = gemini::discover_files(sweep_start);
                    let key = active_key(use_cache, session.as_deref(), owned_key.as_ref());
                    for (path, stat) in files {
                        let (clean, pt) =
                            classify(SLOT_AIDER, &path, &stat, key, stat_cache.as_ref());
                        if !clean {
                            dirty.push(DirtyWork::Gemini {
                                path,
                                stat,
                                path_tag: pt,
                            });
                        }
                    }
                }
                for &adapter in &snap.extra {
                    let key = active_key(use_cache, session.as_deref(), owned_key.as_ref());
                    adapter.discover(sweep_start, |path, stat| {
                        let (clean, path_tag) =
                            classify(SLOT_AIDER, &path, &stat, key, stat_cache.as_ref());
                        if !clean {
                            dirty.push(DirtyWork::Agent {
                                adapter,
                                path,
                                stat,
                                path_tag,
                            })
                        }
                    });
                }
                if snap.opencode_enabled {
                    let files = opencode::discover_files(sweep_start);
                    let key = active_key(use_cache, session.as_deref(), owned_key.as_ref());
                    for (path, stat) in files {
                        let (clean, pt) =
                            classify(SLOT_AIDER, &path, &stat, key, stat_cache.as_ref());
                        if !clean {
                            dirty.push(DirtyWork::OpenCode {
                                path,
                                stat,
                                path_tag: pt,
                            });
                        }
                    }
                }
            }
            Feeder::Codex => {
                if let Some(root) = codex::default_root() {
                    let dir_cache = session.as_deref_mut().map(|s| &mut s.dir_cache);
                    let files = codex::discover_files(&root, dir_cache, sweep_start, use_cache);
                    let key = active_key(use_cache, session.as_deref(), owned_key.as_ref());
                    for (path, stat) in files {
                        let (clean, pt) =
                            classify(SLOT_CODEX, &path, &stat, key, stat_cache.as_ref());
                        if !clean {
                            dirty.push(DirtyWork::Codex {
                                path,
                                stat,
                                path_tag: pt,
                            });
                        }
                    }
                }
            }
            Feeder::Cursor => {
                if let Some(root) = cursor::default_root() {
                    let dir_cache = session.as_deref_mut().map(|s| &mut s.dir_cache);
                    let files = cursor::discover_files(&root, dir_cache, sweep_start, use_cache);
                    let key = active_key(use_cache, session.as_deref(), owned_key.as_ref());
                    for (path, stat, session_id, locator) in files {
                        let (clean, pt) =
                            classify(SLOT_CURSOR, &path, &stat, key, stat_cache.as_ref());
                        if !clean {
                            dirty.push(DirtyWork::Cursor {
                                path,
                                stat,
                                session_id,
                                locator,
                                path_tag: pt,
                            });
                        }
                    }
                }
            }
            Feeder::Note => {
                for root_str in &snap.feed_roots {
                    let root = Path::new(root_str);
                    let dir_cache = session.as_deref_mut().map(|s| &mut s.dir_cache);
                    let files = markdown::discover_files(root, dir_cache, sweep_start, use_cache);
                    let key = active_key(use_cache, session.as_deref(), owned_key.as_ref());
                    for (path, stat, locator) in files {
                        let (clean, pt) =
                            classify(SLOT_MARKDOWN, &path, &stat, key, stat_cache.as_ref());
                        if !clean {
                            dirty.push(DirtyWork::Markdown {
                                path,
                                stat,
                                locator,
                                path_tag: pt,
                            });
                        }
                    }
                }
            }
            Feeder::Git | Feeder::Window => {}
        }
    }

    let dirty_files = dirty.len();
    if dirty.is_empty() {
        // Put the untouched StatCache back into SyncSessionCache so next tick stays warm!
        if let (Some(sess), Some(cache)) = (session, stat_cache) {
            sess.put_stat_cache(paths, None, cache);
        }
        return Ok(SyncReport {
            complete: true,
            dirty_files: 0,
            scanned_files,
            ..SyncReport::default()
        });
    }

    // Sort dirty files newest-mtime first (tie-break by path for determinism).
    dirty.sort_by(|a, b| {
        let (ma, pa) = a.sort_key();
        let (mb, pb) = b.sort_key();
        mb.cmp(&ma).then_with(|| pa.cmp(pb))
    });

    let mut local_reader = if session.is_none() {
        Some(JsonlReader::new())
    } else {
        None
    };

    let mut report = SyncReport {
        complete: true,
        dirty_files,
        scanned_files,
        ..SyncReport::default()
    };
    let mut pending_lines: Vec<Line> = Vec::new();
    let mut pending_markdown: Vec<(Vec<markdown::MarkdownSection>, String, Option<CacheEntry>)> =
        Vec::new();
    let mut cache_updates: Vec<CacheEntry> = Vec::new();

    for (idx, item) in dirty.into_iter().enumerate() {
        if idx > 0 && (Instant::now() >= deadline || pending_lines.len() >= MAX_CHUNK_LINES) {
            report.complete = false;
            break;
        }
        match item {
            DirtyWork::Shell { path, path_tag, .. } => {
                let Ok(res) = shell::parse_file(&path, now) else {
                    continue;
                };
                report.skipped_secrets += res.counts.secrets;
                report.rejected += res.counts.rejected;
                if let (Some(k), Some(pt)) = (
                    active_key(use_cache, session.as_deref(), owned_key.as_ref()),
                    path_tag,
                ) {
                    cache_updates.push(shell::build_cache_entry(k, pt, &res.stat, &res.counts));
                }
                pending_lines.extend(res.lines);
            }
            DirtyWork::Claude {
                path,
                project,
                path_tag,
                ..
            } => {
                let Ok((mut file, open_stat)) = open_regular_nofollow(&path) else {
                    continue;
                };
                let (start_offset, prior_flags) = match (
                    stat_cache.as_ref(),
                    active_key(use_cache, session.as_deref(), owned_key.as_ref()),
                    path_tag,
                ) {
                    (Some(c), Some(k), Some(pt)) => c
                        .tail_resume(&pt, &open_stat, &file, k)
                        .map_or((0, 0), |(off, _, fl)| (off, fl)),
                    _ => (0, 0),
                };
                let reader = match session.as_deref_mut() {
                    Some(sess) => sess.reader_mut(),
                    None => local_reader.as_mut().expect("local reader"),
                };
                let Ok(res) = claude::parse_file(
                    reader,
                    &mut file,
                    &open_stat,
                    &project,
                    start_offset,
                    now,
                    Some(deadline),
                ) else {
                    continue;
                };
                report.skipped_secrets += res.counts.secrets;
                report.rejected += res.counts.rejected;
                let hit_deadline = res.outcome.hit_deadline;
                if let (Some(k), Some(pt)) = (
                    active_key(use_cache, session.as_deref(), owned_key.as_ref()),
                    path_tag,
                ) {
                    cache_updates.push(claude::build_cache_entry(
                        k,
                        pt,
                        &open_stat,
                        &file,
                        &res,
                        prior_flags,
                    ));
                }
                pending_lines.extend(res.lines);
                if hit_deadline {
                    report.complete = false;
                    break;
                }
            }
            DirtyWork::Codex { path, path_tag, .. } => {
                let Ok((mut file, open_stat)) = open_regular_nofollow(&path) else {
                    continue;
                };
                let (start_offset, start_counter, prior_flags) = match (
                    stat_cache.as_ref(),
                    active_key(use_cache, session.as_deref(), owned_key.as_ref()),
                    path_tag,
                ) {
                    (Some(c), Some(k), Some(pt)) => c
                        .tail_resume(&pt, &open_stat, &file, k)
                        .unwrap_or((0, 0, 0)),
                    _ => (0, 0, 0),
                };
                let reader = match session.as_deref_mut() {
                    Some(sess) => sess.reader_mut(),
                    None => local_reader.as_mut().expect("local reader"),
                };
                let Ok(res) = codex::parse_file(
                    reader,
                    &mut file,
                    &open_stat,
                    start_offset,
                    start_counter,
                    now,
                    Some(deadline),
                ) else {
                    continue;
                };
                report.skipped_secrets += res.counts.secrets;
                report.rejected += res.counts.rejected;
                let hit_deadline = res.outcome.hit_deadline;
                if let (Some(k), Some(pt)) = (
                    active_key(use_cache, session.as_deref(), owned_key.as_ref()),
                    path_tag,
                ) {
                    cache_updates.push(codex::build_cache_entry(
                        k,
                        pt,
                        &open_stat,
                        &file,
                        &res,
                        prior_flags,
                    ));
                }
                pending_lines.extend(res.lines);
                if hit_deadline {
                    report.complete = false;
                    break;
                }
            }
            DirtyWork::Cursor {
                path,
                session_id,
                locator,
                path_tag,
                ..
            } => {
                let Ok((mut file, open_stat)) = open_regular_nofollow(&path) else {
                    continue;
                };
                let reader = match session.as_deref_mut() {
                    Some(sess) => sess.reader_mut(),
                    None => local_reader.as_mut().expect("local reader"),
                };
                let Ok(res) =
                    cursor::parse_file(reader, &mut file, &open_stat, &session_id, &locator, now)
                else {
                    continue;
                };
                report.skipped_secrets += res.counts.secrets;
                report.rejected += res.counts.rejected;
                if let (Some(k), Some(pt)) = (
                    active_key(use_cache, session.as_deref(), owned_key.as_ref()),
                    path_tag,
                ) {
                    cache_updates.push(cursor::build_cache_entry(k, pt, &open_stat, &res));
                }
                pending_lines.extend(res.lines);
            }
            DirtyWork::Markdown {
                path,
                locator,
                path_tag,
                ..
            } => {
                let Ok(parsed) = markdown::parse_file(&path) else {
                    continue;
                };
                let entry = active_key(use_cache, session.as_deref(), owned_key.as_ref())
                    .zip(path_tag)
                    .map(|(k, pt)| markdown::build_cache_entry(k, pt, &parsed.stat));
                pending_markdown.push((parsed.sections, locator, entry));
            }
            DirtyWork::Aider { path, path_tag, .. } => {
                let Ok(res) = aider::parse_file(&path, now) else {
                    continue;
                };
                report.skipped_secrets += res.counts.secrets;
                report.rejected += res.counts.rejected;
                if let (Some(k), Some(pt)) = (
                    active_key(use_cache, session.as_deref(), owned_key.as_ref()),
                    path_tag,
                ) {
                    cache_updates.push(aider::build_cache_entry(k, pt, &res.stat, &res.counts));
                }
                pending_lines.extend(res.lines);
            }
            DirtyWork::Gemini { path, path_tag, .. } => {
                let Ok(res) = gemini::parse_file(&path, now) else {
                    continue;
                };
                report.skipped_secrets += res.counts.secrets;
                report.rejected += res.counts.rejected;
                if let (Some(k), Some(pt)) = (
                    active_key(use_cache, session.as_deref(), owned_key.as_ref()),
                    path_tag,
                ) {
                    cache_updates.push(gemini::build_cache_entry(k, pt, &res.stat, &res.counts));
                }
                pending_lines.extend(res.lines);
            }
            DirtyWork::Agent {
                adapter,
                path,
                path_tag,
                ..
            } => {
                let reader = match session.as_deref_mut() {
                    Some(sess) => sess.reader_mut(),
                    None => local_reader.as_mut().expect("local reader"),
                };
                let Ok((lines, counts, stat)) = agents::parse_file(adapter, &path, now, reader)
                else {
                    continue;
                };
                report.skipped_secrets += counts.secrets;
                report.rejected += counts.rejected;
                if let (Some(k), Some(pt)) = (
                    active_key(use_cache, session.as_deref(), owned_key.as_ref()),
                    path_tag,
                ) {
                    cache_updates.push(gemini::build_cache_entry(k, pt, &stat, &counts));
                }
                pending_lines.extend(lines);
            }
            DirtyWork::OpenCode { path, path_tag, .. } => {
                let Ok(res) = opencode::parse_file(&path, now) else {
                    continue;
                };
                report.skipped_secrets += res.counts.secrets;
                report.rejected += res.counts.rejected;
                if res.cacheable
                    && let (Some(k), Some(pt)) = (
                        active_key(use_cache, session.as_deref(), owned_key.as_ref()),
                        path_tag,
                    )
                {
                    cache_updates.push(opencode::build_cache_entry(k, pt, &res.stat, &res.counts));
                }
                pending_lines.extend(res.lines);
            }
        }
    }

    // Resolve any dirty Markdown sections on a read-only connection so unchanged or
    // tombstoned Markdown sections never trigger a writer open.
    if !pending_markdown.is_empty() {
        let mut resolve_all = |r: &Reader| -> Result<(), Error> {
            for (sections, locator, entry) in pending_markdown.drain(..) {
                let resolved = markdown::resolve_sections(r, sections, &locator)?;
                report.duplicates += resolved.unchanged_ids.len();
                report.tombstoned += resolved.tombstoned;
                report.skipped_secrets += resolved.counts.secrets;
                report.rejected += resolved.counts.rejected;
                pending_lines.extend(resolved.lines);
                if let Some(entry) = entry {
                    cache_updates.push(entry);
                }
            }
            Ok(())
        };
        if let Some(rc) = reader_cache.as_deref_mut() {
            rc.with_reader(paths, clock.clone(), wait, resolve_all)?;
        } else {
            let reader = Reader::open(paths, clock.clone(), wait)?;
            resolve_all(&reader)?;
        }
    }

    // Open Engine ONLY when there is at least one newly parsed line to ingest.
    let mut post_token = snap.token;
    let mut any_write_failed = false;
    if !pending_lines.is_empty() {
        if let Some(rc) = reader_cache {
            rc.invalidate();
        }
        let mut engine = Engine::open(paths, clock, wait)?;
        let mut iter = pending_lines.into_iter().peekable();
        while iter.peek().is_some() {
            let mut chunk = Vec::with_capacity(MAX_CHUNK_LINES.min(iter.len()));
            let mut chunk_bytes = 0usize;
            while let Some(next) = iter.peek() {
                let est = next.text().len()
                    + next.reference().map_or(0, str::len)
                    + next.locator().map_or(0, str::len)
                    + 64;
                if !chunk.is_empty()
                    && (chunk.len() >= MAX_CHUNK_LINES
                        || chunk_bytes.saturating_add(est) > MAX_CHUNK_BYTES)
                {
                    break;
                }
                chunk_bytes = chunk_bytes.saturating_add(est);
                chunk.push(iter.next().expect("peeked"));
            }
            let ingested = engine.ingest_feed_lines(chunk)?;
            report.tombstoned += ingested.tombstoned;
            for status in ingested.statuses {
                match status {
                    Status::Ok(_) => report.stored += 1,
                    Status::Dup(_) => report.duplicates += 1,
                    Status::Rejected(r) => {
                        if r.code == "write_failed" {
                            any_write_failed = true;
                        }
                        report.rejected += 1;
                    }
                    Status::Refused { .. } => report.rejected += 1,
                    Status::Gap => {}
                }
            }
        }
        post_token = engine.sync_token()?;
    }

    // Persist `feed-stat.v1` atomically (mode 0600, no fsync) ONLY after ingest succeeded.
    if use_cache
        && !any_write_failed
        && let Some(mut cache) = stat_cache
    {
        for entry in cache_updates {
            cache.upsert(entry);
        }
        if snap.covers_all_consented && report.complete {
            cache.retain_tags(&live_tags);
        }
        let saved_id = if let Some(sess) = session {
            let key = &sess.cached_key.as_ref().expect("set").1;
            let id = cache.save(paths, key, &post_token).ok().flatten();
            sess.put_stat_cache(paths, id, cache);
            id
        } else if let Some(key) = owned_key.as_ref() {
            cache.save(paths, key, &post_token).ok().flatten()
        } else {
            None
        };
        let _ = saved_id;
    }

    Ok(report)
}

fn active_key<'a>(
    use_cache: bool,
    session: Option<&'a SyncSessionCache>,
    owned: Option<&'a CacheKey>,
) -> Option<&'a CacheKey> {
    if !use_cache {
        return None;
    }
    if let Some(sess) = session {
        sess.cached_key.as_ref().map(|(_, k)| k)
    } else {
        owned
    }
}

impl StatCache {
    fn load_or_reuse(sess: &mut SyncSessionCache, paths: &Paths, token: &SyncToken) -> Self {
        // Borrow-split `cached_key` and `cached_stat` cleanly.
        let disk_id = CacheFileId::stat(&cache_path(paths));
        if let (Some(disk_id), Some((cached_id, cache)), Some((_, key))) =
            (disk_id, sess.cached_stat.take(), sess.cached_key.as_ref())
        {
            if cached_id == disk_id && cache.valid_for(key, token) {
                return cache;
            }
        } else {
            sess.cached_stat = None;
        }
        let key = &sess.cached_key.as_ref().expect("set").1;
        StatCache::load(paths, key, token).0
    }
}

pub(crate) fn known_adapters() -> Vec<&'static str> {
    KNOWN_ADAPTERS
        .iter()
        .copied()
        .chain(agents::ADAPTERS.iter().map(|a| a.id))
        .collect()
}

impl Cli {
    pub(crate) fn feed_sync(&self, wait: Duration) -> Result<u8, Fail> {
        let known = known_adapters();
        let list_adapters = self.args.has("--list-adapters");
        let enable = self.args.all("--enable-adapter");
        let disable = self.args.all("--disable-adapter");
        if list_adapters && (!enable.is_empty() || !disable.is_empty()) {
            return Err(Fail::Usage(
                "feed-sync --list-adapters cannot be combined with --enable-adapter or --disable-adapter"
                    .into(),
            ));
        }
        let paths = self.paths.as_ref().expect("feed paths");
        if list_adapters {
            let reader = Reader::open(paths, Rc::new(MonotonicClock::default()), wait)?;
            let adapters = reader.agent_adapters()?;
            if self.json {
                emit(Ordered(&[
                    ("v", json!(1)),
                    ("ok", json!(true)),
                    ("adapters", json!(adapters)),
                    ("available", json!(known)),
                ]))?;
            } else if adapters.is_empty() {
                say("No extra agent adapters enabled.")?;
            } else {
                for name in &adapters {
                    say(name)?;
                }
            }
            return Ok(0);
        }
        for &name in enable.iter().chain(disable.iter()) {
            if !known.contains(&name) {
                return Err(Fail::Usage(format!(
                    "Unknown adapter: {name}. Known adapters: {}",
                    known.join(", ")
                )));
            }
        }
        if enable.iter().any(|a| disable.contains(a)) {
            return Err(Fail::Usage(
                "Cannot both enable and disable the same adapter in one call".into(),
            ));
        }

        let budget_ms = match self.args.one("--budget-ms") {
            None => DEFAULT_BUDGET_MS,
            Some(raw) => raw
                .parse::<u64>()
                .map_err(|_| {
                    Fail::Usage(
                        "--budget-ms must be an integer, for example --budget-ms 250".into(),
                    )
                })?
                .clamp(MIN_BUDGET_MS, MAX_BUDGET_MS),
        };
        let no_cache = self.args.has("--no-cache");

        if !enable.is_empty() || !disable.is_empty() {
            let mut engine = Engine::open(paths, Rc::new(MonotonicClock::default()), wait)?;
            let mut adapters = engine.agent_adapters()?;
            for name in &enable {
                if !adapters.iter().any(|a| a == name) {
                    adapters.push((*name).to_owned());
                }
            }
            for name in &disable {
                adapters.retain(|a| a != name);
            }
            engine.set_agent_adapters(&adapters)?;
        }

        let opts = SyncOptions {
            feeders: None,
            budget_ms,
            no_cache,
        };
        let report = run_sync(paths, wait, &opts, None, None)?;
        self.note_stored(report.stored);

        if self.json {
            emit(Ordered(&[
                ("v", json!(1)),
                ("ok", json!(true)),
                ("stored", json!(report.stored)),
                ("duplicates", json!(report.duplicates)),
                ("tombstoned", json!(report.tombstoned)),
                ("skipped_secrets", json!(report.skipped_secrets)),
                ("rejected", json!(report.rejected)),
                ("complete", json!(report.complete)),
                ("dirty_files", json!(report.dirty_files)),
                ("scanned_files", json!(report.scanned_files)),
            ]))?;
        } else {
            let mut line = format!(
                "Synced {} stored, {} duplicates, {} tombstoned, {} rejected ({}/{} files dirty).",
                report.stored,
                report.duplicates,
                report.tombstoned,
                report.rejected,
                report.dirty_files,
                report.scanned_files
            );
            if !report.complete {
                line.push_str(" More files remain; run feed-sync again.");
            }
            say(&line)?;
            if report.skipped_secrets > 0 {
                let s = if report.skipped_secrets == 1 { "" } else { "s" };
                eprintln!(
                    "Skipped {} item{s} that may hold a secret.",
                    report.skipped_secrets
                );
            }
        }
        Ok(0)
    }
}
