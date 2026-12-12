//! HMAC-keyed `feed-stat.v1` stat cache stored at `<paths.cache>/feed-stat.v1`
//! (beside `views/`), mode `0600`, written atomically without fsync.
//!
//! Zero plaintext paths, filenames, timestamps, or owner ids appear anywhere in
//! the file: all identifiers and stat tuples are keyed HMAC-SHA256 digests under
//! a purpose-derived subkey (`HMAC(agents.key, "fatfish:feed-stat:v1")`).
//! Numeric state needed for resumable sync (byte offsets, prompt counters, flags,
//! parser revisions, `device_sequence`, and `feed_epoch`) is stored as authenticated
//! binary integers covered by the full-file HMAC-SHA256 trailer.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use fatfish::engine::{Error, Paths, SyncToken, exclude_from_backup, read_key_bytes};
use fatfish::storage::{PrivatePathError, check_private_owner_and_mode, verify_private_dir};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use zeroize::Zeroizing;

use super::jsonl::FileStat;

const MAGIC: [u8; 4] = *b"FFST";
const VERSION: u16 = 1;
/// Parser revisions for `[shell, claude, codex, cursor, markdown, agent-adapters]`.
/// Bumping any slot invalidates the whole `feed-stat.v1` cache cleanly.
pub(super) const PARSER_REVS: [u16; 6] = [1, 2, 2, 2, 1, 2];

pub(super) const SLOT_SHELL: u8 = 0;
pub(super) const SLOT_CLAUDE: u8 = 1;
pub(super) const SLOT_CODEX: u8 = 2;
pub(super) const SLOT_CURSOR: u8 = 3;
pub(super) const SLOT_MARKDOWN: u8 = 4;
pub(super) const SLOT_AIDER: u8 = 5;

/// Entry flag bit 0: at least one future-dated line was skipped on the last scan,
/// so the file stays dirty until wall clock catches up and clears this bit.
pub(super) const FLAG_FUTURE: u32 = 1 << 0;
/// Entry flag bit 1: scan paused mid-file on `budget_ms`, leaving unconsumed bytes
/// starting at `offset` for the next resumable slice.
pub(super) const FLAG_PARTIAL: u32 = 1 << 1;

const HEADER_LEN: usize = 4 + 2 + 12 + 16 + 8 + 8 + 4; // 54 bytes
const ENTRY_LEN: usize = 16 + 16 + 8 + 4 + 4 + 8; // 56 bytes
const TRAILER_LEN: usize = 32;
const MAX_ENTRIES: usize = 200_000;
const MAX_CACHE_FILE_BYTES: u64 = (HEADER_LEN + MAX_ENTRIES * ENTRY_LEN + TRAILER_LEN) as u64;
const TAIL_WINDOW: u64 = 4096;

/// Path of the cache file (`<paths.cache>/feed-stat.v1`, beside `views/`).
pub(super) fn cache_path(paths: &Paths) -> PathBuf {
    cache_dir(paths).join("feed-stat.v1")
}

fn cache_dir(paths: &Paths) -> &Path {
    paths.views.parent().unwrap_or(&paths.views)
}

/// Purpose-derived 32-byte HMAC subkey for `feed-stat.v1`, zeroized on drop.
pub(super) struct CacheKey(Zeroizing<[u8; 32]>);

impl CacheKey {
    pub(super) fn derive(paths: &Paths) -> Result<Self, Error> {
        let master = read_key_bytes(paths)?;
        Ok(Self::from_master_key(&master))
    }

    pub(super) fn from_master_key(master: &[u8; 32]) -> Self {
        let mut mac =
            <Hmac<Sha256> as KeyInit>::new_from_slice(master).expect("HMAC accepts any key length");
        mac.update(b"fatfish:feed-stat:v1");
        Self(Zeroizing::new(mac.finalize().into_bytes().into()))
    }

    fn hmac(&self) -> Hmac<Sha256> {
        <Hmac<Sha256> as KeyInit>::new_from_slice(self.0.as_ref())
            .expect("HMAC accepts any key length")
    }

    pub(super) fn owner_tag(&self, owner_id: &str) -> [u8; 16] {
        let mut mac = self.hmac();
        mac.update(b"owner\0");
        mac.update(owner_id.as_bytes());
        let full = mac.finalize().into_bytes();
        let mut out = [0u8; 16];
        out.copy_from_slice(&full[..16]);
        out
    }

    pub(super) fn path_tag(&self, slot: u8, path: &Path) -> [u8; 16] {
        let mut mac = self.hmac();
        mac.update(b"path\0");
        mac.update(&[slot]);
        mac.update(path.as_os_str().as_encoded_bytes());
        let full = mac.finalize().into_bytes();
        let mut out = [0u8; 16];
        out.copy_from_slice(&full[..16]);
        out
    }

    pub(super) fn stat_tag(&self, stat: &FileStat) -> [u8; 16] {
        let mut mac = self.hmac();
        mac.update(b"stat\0");
        mac.update(&stat.dev.to_le_bytes());
        mac.update(&stat.ino.to_le_bytes());
        mac.update(&stat.size.to_le_bytes());
        mac.update(&stat.mtime_sec.to_le_bytes());
        mac.update(&stat.mtime_nsec.to_le_bytes());
        mac.update(&stat.ctime_sec.to_le_bytes());
        mac.update(&stat.ctime_nsec.to_le_bytes());
        let full = mac.finalize().into_bytes();
        let mut out = [0u8; 16];
        out.copy_from_slice(&full[..16]);
        out
    }

    pub(super) fn tail_tag_bytes(&self, offset: u64, bytes: &[u8]) -> [u8; 8] {
        let mut mac = self.hmac();
        mac.update(b"tail\0");
        mac.update(&offset.to_le_bytes());
        mac.update(bytes);
        let full = mac.finalize().into_bytes();
        let mut out = [0u8; 8];
        out.copy_from_slice(&full[..8]);
        out
    }

    /// Computes the truncated 8-byte HMAC of up to 4 KiB immediately preceding `offset`
    /// using `pread` (`read_exact_at`) so the file cursor is undisturbed.
    pub(super) fn tail_tag_file(&self, file: &File, offset: u64) -> std::io::Result<[u8; 8]> {
        if offset == 0 {
            return Ok([0u8; 8]);
        }
        let start = offset.saturating_sub(TAIL_WINDOW);
        let len = (offset - start) as usize;
        let mut buf = Zeroizing::new([0u8; TAIL_WINDOW as usize]);
        file.read_exact_at(&mut buf[..len], start)?;
        Ok(self.tail_tag_bytes(offset, &buf[..len]))
    }
}

/// Fixed 56-byte cache entry (zero plaintext paths or timestamps).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct CacheEntry {
    pub path_tag: [u8; 16],
    pub stat_tag: [u8; 16],
    pub offset: u64,
    pub counter: u32,
    pub flags: u32,
    pub tail_tag: [u8; 8],
}

impl CacheEntry {
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.path_tag);
        out.extend_from_slice(&self.stat_tag);
        out.extend_from_slice(&self.offset.to_le_bytes());
        out.extend_from_slice(&self.counter.to_le_bytes());
        out.extend_from_slice(&self.flags.to_le_bytes());
        out.extend_from_slice(&self.tail_tag);
    }

    fn decode(raw: &[u8]) -> Option<Self> {
        if raw.len() != ENTRY_LEN {
            return None;
        }
        let mut path_tag = [0u8; 16];
        path_tag.copy_from_slice(&raw[0..16]);
        let mut stat_tag = [0u8; 16];
        stat_tag.copy_from_slice(&raw[16..32]);
        let offset = u64::from_le_bytes(raw[32..40].try_into().ok()?);
        let counter = u32::from_le_bytes(raw[40..44].try_into().ok()?);
        let flags = u32::from_le_bytes(raw[44..48].try_into().ok()?);
        let mut tail_tag = [0u8; 8];
        tail_tag.copy_from_slice(&raw[48..56]);
        Some(Self {
            path_tag,
            stat_tag,
            offset,
            counter,
            flags,
            tail_tag,
        })
    }
}

/// Lightweight file identity used by `SyncSessionCache` to reuse the parsed
/// `StatCache` in memory when `feed-stat.v1` has not changed externally.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct CacheFileId {
    dev: u64,
    ino: u64,
    size: u64,
    mtime_sec: i64,
    mtime_nsec: i64,
}

impl CacheFileId {
    pub(super) fn stat(path: &Path) -> Option<Self> {
        let meta = fs::symlink_metadata(path).ok()?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return None;
        }
        if check_private_owner_and_mode(&meta).is_err() {
            return None;
        }
        Some(Self {
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.len(),
            mtime_sec: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
        })
    }
}

/// In-memory representation of `<paths.cache>/feed-stat.v1`.
#[derive(Clone, Debug)]
pub(super) struct StatCache {
    owner_tag: [u8; 16],
    device_sequence: i64,
    feed_epoch: u64,
    entries: BTreeMap<[u8; 16], CacheEntry>,
}

impl StatCache {
    pub(super) fn empty(key: &CacheKey, token: &SyncToken) -> Self {
        Self {
            owner_tag: key.owner_tag(&token.owner_id),
            device_sequence: token.next_device_sequence,
            feed_epoch: token.feed_epoch,
            entries: BTreeMap::new(),
        }
    }

    /// True if this in-memory cache is still valid for `token`.
    pub(super) fn valid_for(&self, key: &CacheKey, token: &SyncToken) -> bool {
        self.owner_tag == key.owner_tag(&token.owner_id)
            && self.feed_epoch == token.feed_epoch
            && token.next_device_sequence >= self.device_sequence
    }

    /// Loads `<paths.cache>/feed-stat.v1` if present, private (`0600`, owned by `euid`,
    /// non-symlink), authenticated via constant-time HMAC, and valid for `token`.
    /// Any mismatch cleanly discards the cache and returns `(empty, false)`.
    pub(super) fn load(paths: &Paths, key: &CacheKey, token: &SyncToken) -> (Self, bool) {
        let path = cache_path(paths);
        if verify_private_dir(cache_dir(paths)).is_err() {
            return (Self::empty(key, token), false);
        }
        let Ok(file) = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)
        else {
            return (Self::empty(key, token), false);
        };
        let Ok(meta) = file.metadata() else {
            return (Self::empty(key, token), false);
        };
        if !meta.file_type().is_file()
            || check_private_owner_and_mode(&meta).is_err()
            || meta.len() > MAX_CACHE_FILE_BYTES
        {
            return (Self::empty(key, token), false);
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        if file
            .take(MAX_CACHE_FILE_BYTES.saturating_add(1))
            .read_to_end(&mut bytes)
            .is_err()
        {
            return (Self::empty(key, token), false);
        }
        match Self::decode(&bytes, key, token) {
            Some(cache) => (cache, true),
            None => (Self::empty(key, token), false),
        }
    }

    /// Decodes and verifies a `feed-stat.v1` blob in constant time against `key` and `token`.
    pub(super) fn decode(bytes: &[u8], key: &CacheKey, token: &SyncToken) -> Option<Self> {
        if bytes.len() < HEADER_LEN + TRAILER_LEN {
            return None;
        }
        let (body, trailer) = bytes.split_at(bytes.len() - TRAILER_LEN);
        let mut mac = key.hmac();
        mac.update(body);
        mac.verify_slice(trailer).ok()?;

        if body[0..4] != MAGIC {
            return None;
        }
        if u16::from_le_bytes(body[4..6].try_into().ok()?) != VERSION {
            return None;
        }
        for (i, &want) in PARSER_REVS.iter().enumerate() {
            let off = 6 + i * 2;
            if u16::from_le_bytes(body[off..off + 2].try_into().ok()?) != want {
                return None;
            }
        }
        let mut owner_tag = [0u8; 16];
        owner_tag.copy_from_slice(&body[18..34]);
        if owner_tag != key.owner_tag(&token.owner_id) {
            return None;
        }
        let device_sequence = i64::from_le_bytes(body[34..42].try_into().ok()?);
        if token.next_device_sequence < device_sequence {
            return None;
        }
        let feed_epoch = u64::from_le_bytes(body[42..50].try_into().ok()?);
        if feed_epoch != token.feed_epoch {
            return None;
        }
        let entry_count = u32::from_le_bytes(body[50..54].try_into().ok()?) as usize;
        if entry_count > MAX_ENTRIES || body.len() != HEADER_LEN + entry_count * ENTRY_LEN {
            return None;
        }

        let mut entries = BTreeMap::new();
        for chunk in body[HEADER_LEN..].chunks_exact(ENTRY_LEN) {
            let entry = CacheEntry::decode(chunk)?;
            entries.insert(entry.path_tag, entry);
        }
        Some(Self {
            owner_tag,
            device_sequence,
            feed_epoch,
            entries,
        })
    }

    pub(super) fn encode(&self, key: &CacheKey, token: &SyncToken) -> Vec<u8> {
        let count = self.entries.len().min(MAX_ENTRIES);
        let owner_tag = key.owner_tag(&token.owner_id);
        let mut out = Vec::with_capacity(HEADER_LEN + count * ENTRY_LEN + TRAILER_LEN);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        for rev in PARSER_REVS {
            out.extend_from_slice(&rev.to_le_bytes());
        }
        out.extend_from_slice(&owner_tag);
        out.extend_from_slice(&token.next_device_sequence.to_le_bytes());
        out.extend_from_slice(&token.feed_epoch.to_le_bytes());
        out.extend_from_slice(&(count as u32).to_le_bytes());
        for entry in self.entries.values().take(count) {
            entry.encode(&mut out);
        }
        let mut mac = key.hmac();
        mac.update(&out);
        out.extend_from_slice(&mac.finalize().into_bytes());
        out
    }

    /// Persists `<paths.cache>/feed-stat.v1` atomically (mode `0600`, `O_NOFOLLOW | O_CLOEXEC | O_EXCL`
    /// temp + rename, zero fsyncs). Updates `self` metadata to `token`.
    pub(super) fn save(
        &mut self,
        paths: &Paths,
        key: &CacheKey,
        token: &SyncToken,
    ) -> std::io::Result<Option<CacheFileId>> {
        let dir = cache_dir(paths);
        ensure_private_cache_dir(dir)?;
        let dest = cache_path(paths);
        if let Ok(meta) = fs::symlink_metadata(&dest)
            && (meta.file_type().is_symlink() || !meta.is_file())
        {
            return Err(std::io::Error::new(
                ErrorKind::PermissionDenied,
                "feed-stat destination is unsafe",
            ));
        }
        self.owner_tag = key.owner_tag(&token.owner_id);
        self.device_sequence = token.next_device_sequence;
        self.feed_epoch = token.feed_epoch;
        let bytes = self.encode(key, token);

        let nonce = random_nonce()?;
        let tmp = dir.join(format!(
            ".feed-stat.{}.{:016x}",
            std::process::id(),
            u64::from_ne_bytes(nonce)
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&tmp)?;
        if let Err(err) = file.write_all(&bytes) {
            drop(file);
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        drop(file);
        exclude_from_backup(&tmp);
        if let Err(err) = fs::rename(&tmp, &dest) {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        exclude_from_backup(&dest);
        reap_stale_cache_temps(dir);
        Ok(CacheFileId::stat(&dest))
    }

    /// Clean test: `stat_tag` matches, file `mtime` is at least 2s older than
    /// `sweep_start`, and neither `FLAG_FUTURE` nor `FLAG_PARTIAL` is set.
    pub(super) fn is_clean(
        &self,
        path_tag: &[u8; 16],
        stat_tag: &[u8; 16],
        stat: &FileStat,
        sweep_start: SystemTime,
    ) -> bool {
        self.entries.get(path_tag).is_some_and(|entry| {
            entry.stat_tag == *stat_tag
                && stat.mtime_at_least_2s_before(sweep_start)
                && (entry.flags & (FLAG_FUTURE | FLAG_PARTIAL)) == 0
        })
    }

    /// For tailing feeders (`claude`, `codex`): returns `Some((offset, counter, prior_flags))`
    /// iff `entry.offset > 0`, `stat.size > entry.offset`, not a completed future-flagged scan,
    /// and the recomputed 4 KiB tail tag immediately before `entry.offset` matches `entry.tail_tag`.
    pub(super) fn tail_resume(
        &self,
        path_tag: &[u8; 16],
        stat: &FileStat,
        file: &File,
        key: &CacheKey,
    ) -> Option<(u64, u32, u32)> {
        let entry = self.entries.get(path_tag)?;
        if entry.offset == 0
            || stat.size <= entry.offset
            || ((entry.flags & FLAG_FUTURE) != 0 && (entry.flags & FLAG_PARTIAL) == 0)
        {
            return None;
        }
        let actual = key.tail_tag_file(file, entry.offset).ok()?;
        if actual == entry.tail_tag {
            Some((entry.offset, entry.counter, entry.flags))
        } else {
            None
        }
    }

    pub(super) fn upsert(&mut self, entry: CacheEntry) {
        self.entries.insert(entry.path_tag, entry);
    }

    pub(super) fn retain_tags(&mut self, live: &HashSet<[u8; 16]>) {
        self.entries.retain(|tag, _| live.contains(tag));
    }
}

fn ensure_private_cache_dir(dir: &Path) -> std::io::Result<()> {
    if let Some(parent) = dir.parent() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    match verify_private_dir(dir) {
        Ok(_) => {}
        Err(PrivatePathError::Missing) => {
            DirBuilder::new().mode(0o700).create(dir)?;
        }
        Err(_) => {
            return Err(std::io::Error::new(
                ErrorKind::PermissionDenied,
                "cache directory is not private",
            ));
        }
    }
    exclude_from_backup(dir);
    Ok(())
}

fn random_nonce() -> std::io::Result<[u8; 8]> {
    let mut nonce = [0u8; 8];
    File::open("/dev/urandom")?.read_exact(&mut nonce)?;
    Ok(nonce)
}

/// Best-effort sweep of orphaned `.feed-stat.<pid>.<hex>` temp files left by a killed process
/// whose PID is no longer alive. Never touches live PIDs, symlinks, or foreign files.
fn reap_stale_cache_temps(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    let self_pid = libc::pid_t::try_from(std::process::id()).unwrap_or(-1);
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(rest) = name.strip_prefix(".feed-stat.") else {
            continue;
        };
        let Some((pid_str, nonce)) = rest.split_once('.') else {
            continue;
        };
        if nonce.len() != 16 || u64::from_str_radix(nonce, 16).is_err() {
            continue;
        }
        let Ok(pid) = pid_str.parse::<libc::pid_t>() else {
            continue;
        };
        if pid <= 0 || pid == self_pid {
            continue;
        }
        // SAFETY: signal 0 probes liveness without delivering a signal.
        let alive = unsafe { libc::kill(pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
        if alive {
            continue;
        }
        let path = entry.path();
        if let Ok(meta) = fs::symlink_metadata(&path)
            && !meta.file_type().is_symlink()
            && meta.is_file()
            && meta.uid() == euid
            && meta.mode() & 0o077 == 0
        {
            let _ = fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    use super::*;

    fn token(owner: &str, seq: i64, epoch: u64) -> SyncToken {
        SyncToken {
            owner_id: owner.to_owned(),
            next_device_sequence: seq,
            feed_epoch: epoch,
        }
    }

    fn fake_stat(size: u64, mtime_sec: i64) -> FileStat {
        FileStat {
            dev: 1,
            ino: 42,
            size,
            mtime_sec,
            mtime_nsec: 123_456,
            ctime_sec: mtime_sec,
            ctime_nsec: 123_456,
            birth_sec: Some(mtime_sec),
        }
    }

    #[test]
    fn round_trip_zero_plaintext_and_invalidation_conditions() {
        let root = std::env::temp_dir().join(format!("fatfish-cache-unit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let paths = Paths::under(&root).unwrap();
        let key = CacheKey::from_master_key(&[0x5Au8; 32]);
        let tok = token("owner-canary-xyz", 10, 3);

        let canary_path = Path::new("/Users/canary-user/secret-project/transcript-99.jsonl");
        let stat = fake_stat(4096, 1_700_000_000);
        let ptag = key.path_tag(SLOT_CLAUDE, canary_path);
        let stag = key.stat_tag(&stat);
        let ttag = key.tail_tag_bytes(4096, b"tail bytes");

        let mut cache = StatCache::empty(&key, &tok);
        cache.upsert(CacheEntry {
            path_tag: ptag,
            stat_tag: stag,
            offset: 4096,
            counter: 7,
            flags: 0,
            tail_tag: ttag,
        });
        cache.save(&paths, &key, &tok).unwrap();

        let disk_path = cache_path(&paths);
        let meta = fs::symlink_metadata(&disk_path).unwrap();
        assert_eq!(meta.mode() & 0o777, 0o600);
        let raw = fs::read(&disk_path).unwrap();
        assert_eq!(raw.len(), HEADER_LEN + ENTRY_LEN + TRAILER_LEN);
        // Zero plaintext canary strings anywhere in feed-stat.v1.
        for needle in [
            b"canary-user".as_slice(),
            b"secret-project".as_slice(),
            b"transcript-99".as_slice(),
            b"owner-canary".as_slice(),
        ] {
            assert!(
                !raw.windows(needle.len()).any(|w| w == needle),
                "plaintext leaked in feed-stat.v1"
            );
        }

        // Valid load + clean test respects 2s racy margin and FLAG_FUTURE.
        let (loaded, ok) = StatCache::load(&paths, &key, &tok);
        assert!(ok);
        let old_sweep = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_005);
        let racy_sweep = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_001);
        assert!(loaded.is_clean(&ptag, &stag, &stat, old_sweep));
        assert!(!loaded.is_clean(&ptag, &stag, &stat, racy_sweep));

        // Advancing device_sequence keeps cache valid; rollback invalidates it.
        assert!(StatCache::decode(&raw, &key, &token("owner-canary-xyz", 15, 3)).is_some());
        assert!(StatCache::decode(&raw, &key, &token("owner-canary-xyz", 9, 3)).is_none());
        // feed_epoch mismatch invalidates it.
        assert!(StatCache::decode(&raw, &key, &token("owner-canary-xyz", 10, 4)).is_none());
        // owner_id mismatch invalidates it.
        assert!(StatCache::decode(&raw, &key, &token("other-owner", 10, 3)).is_none());
        // Wrong key fails constant-time trailer HMAC.
        let wrong_key = CacheKey::from_master_key(&[0xA5u8; 32]);
        assert!(StatCache::decode(&raw, &wrong_key, &tok).is_none());
        // Flipped bit in header/entry/trailer fails HMAC.
        let mut tampered = raw.clone();
        tampered[20] ^= 1;
        assert!(StatCache::decode(&tampered, &key, &tok).is_none());
        // Parser rev mismatch (even if re-MAC'd) fails decode.
        let mut bad_rev = raw.clone();
        bad_rev[6] = 99;
        let body_len = bad_rev.len() - TRAILER_LEN;
        let mut mac = key.hmac();
        mac.update(&bad_rev[..body_len]);
        bad_rev[body_len..].copy_from_slice(&mac.finalize().into_bytes());
        assert!(StatCache::decode(&bad_rev, &key, &tok).is_none());

        // Mode 0644 refused on load.
        fs::set_permissions(&disk_path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!StatCache::load(&paths, &key, &tok).1);

        // Symlink refused on load and save.
        fs::remove_file(&disk_path).unwrap();
        let victim = root.join("victim");
        fs::write(&victim, b"keep").unwrap();
        std::os::unix::fs::symlink(&victim, &disk_path).unwrap();
        assert!(!StatCache::load(&paths, &key, &tok).1);
        assert!(cache.save(&paths, &key, &tok).is_err());
        assert_eq!(fs::read(&victim).unwrap(), b"keep");

        let _ = fs::remove_dir_all(&root);
    }
}
