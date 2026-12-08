//! Private view PNG export (`0700`/`0600`), fail-closed `< 50 ms` hot session crypto-shredding,
//! and 24h expired session / 15 min stale view sweeping.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use super::hot::HotStore;
use super::{ensure_private_dir, validate_session_uuid, verify_private_dir, verify_private_file};
use crate::storage::host::fill_random;

pub const ORPHAN_TTL_MS: i64 = 24 * 3600 * 1000;
pub const HOLD_24H_MS: i64 = 24 * 3600 * 1000;
pub const VIEW_TTL_SECS: u64 = 15 * 60;
/// Grace window before an incomplete session directory (missing `salt.bin`/`hot.db`) can be
/// considered an abandoned orphan. Protects in-flight creations even without staging.
pub const CREATION_GRACE_MS: i64 = 60 * 1000;
/// Grace window before abandoned `.creating-*` staging dirs from a crashed `HotStore::create`
/// are cleaned up by the sweep.
const STAGING_ORPHAN_TTL_MS: i64 = 5 * 60 * 1000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShredReport {
    pub session_uuid: String,
    pub elapsed_ms: f64,
    pub files_removed: usize,
}

/// Writes a `0600` PNG view file atomically inside the verified `0700` private views dir
/// `<onboard_root>/views/<session_uuid>/<filename>`.
pub fn export_view_png(
    onboard_root: &Path,
    session_uuid: &str,
    filename: &str,
    png_bytes: &[u8],
) -> Result<PathBuf, String> {
    validate_session_uuid(session_uuid)?;
    if filename.is_empty() || filename.contains(['/', '\\']) || filename == "." || filename == ".."
    {
        return Err("invalid_view_filename".into());
    }
    let root = ensure_private_dir(onboard_root)?;
    let views_dir = ensure_private_dir(&root.join("views"))?;
    let session_views = ensure_private_dir(&views_dir.join(session_uuid))?;
    let mut nonce = [0u8; 8];
    fill_random(&mut nonce)?;
    let tmp = session_views.join(format!(
        ".tmp.{}.{}",
        std::process::id(),
        u64::from_ne_bytes(nonce)
    ));
    let dest = session_views.join(filename);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)
        .map_err(|_| "view_write_failed")?;
    let wrote = file.write_all(png_bytes).and_then(|()| file.sync_all());
    drop(file);
    if wrote.is_err() {
        let _ = fs::remove_file(&tmp);
        return Err("view_write_failed".into());
    }
    if fs::rename(&tmp, &dest).is_err() {
        let _ = fs::remove_file(&tmp);
        return Err("view_write_failed".into());
    }
    Ok(dest)
}

/// Removes all exported view PNGs for a specific session (or all sessions if `session_uuid` is `None`).
pub fn cleanup_views(onboard_root: &Path, session_uuid: Option<&str>) -> Result<(), String> {
    let root = super::canonical_parent_join(onboard_root)?;
    match fs::symlink_metadata(&root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err("onboard_dir_unreadable".into()),
        Ok(_) => verify_private_dir(&root)?,
    }
    let views = root.join("views");
    match fs::symlink_metadata(&views) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err("views_dir_unreadable".into()),
        Ok(_) => verify_private_dir(&views)?,
    }
    match session_uuid {
        Some(uuid) => {
            validate_session_uuid(uuid)?;
            let dir = views.join(uuid);
            match fs::symlink_metadata(&dir) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err("views_dir_unreadable".into()),
                Ok(_) => {
                    verify_private_dir(&dir)?;
                    fs::remove_dir_all(&dir).map_err(|_| "views_cleanup_failed")?;
                }
            }
        }
        None => {
            fs::remove_dir_all(&views).map_err(|_| "views_cleanup_failed")?;
        }
    }
    Ok(())
}

/// Cryptographically shreds a hot session in `< 50 ms`:
/// 1. Verifies `onboard_root` and `<session_uuid>` are private non-symlink `0700` dirs,
/// 2. Zero-overwrites, fsyncs, and unlinks `salt.bin` FIRST (failing closed if any step fails),
/// 3. Unlinks `hot.db`, `hot.db-wal`, `hot.db-shm`, `hot.db-journal` and removes `<session_uuid>`,
/// 4. Removes exported view PNGs for this session.
pub fn shred_hot_session(onboard_root: &Path, session_uuid: &str) -> Result<ShredReport, String> {
    let start = Instant::now();
    validate_session_uuid(session_uuid)?;
    let root = super::canonical_parent_join(onboard_root)?;
    match fs::symlink_metadata(&root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ShredReport {
                session_uuid: session_uuid.to_owned(),
                elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
                files_removed: 0,
            });
        }
        Err(_) => return Err("onboard_dir_unreadable".into()),
        Ok(_) => verify_private_dir(&root)?,
    }

    let session_dir = root.join(session_uuid);
    let mut files_removed = 0usize;

    match fs::symlink_metadata(&session_dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("hot_session_dir_unreadable".into()),
        Ok(_) => {
            verify_private_dir(&session_dir)?;

            // Step 1: overwrite + fsync + unlink salt.bin FIRST (fail-closed O(1) crypto erasure).
            let salt_path = session_dir.join("salt.bin");
            match fs::symlink_metadata(&salt_path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err("hot_shred_salt_unreadable".into()),
                Ok(_) => {
                    verify_private_file(&salt_path)?;
                    let mut zeros = Zeroizing::new([0u8; 32]);
                    let mut f = OpenOptions::new()
                        .write(true)
                        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                        .open(&salt_path)
                        .map_err(|_| "hot_shred_salt_open_failed")?;
                    f.write_all(&*zeros)
                        .and_then(|()| f.sync_all())
                        .map_err(|_| "hot_shred_salt_wipe_failed")?;
                    drop(f);
                    zeros.zeroize();
                    fs::remove_file(&salt_path).map_err(|_| "hot_shred_salt_unlink_failed")?;
                    files_removed += 1;
                }
            }

            // Step 2: unlink SQLCipher database and WAL sidecars.
            for name in ["hot.db", "hot.db-wal", "hot.db-shm", "hot.db-journal"] {
                let p = session_dir.join(name);
                match fs::remove_file(&p) {
                    Ok(()) => files_removed += 1,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => return Err("hot_shred_unlink_failed".into()),
                }
            }
            match fs::remove_dir_all(&session_dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err("hot_shred_dir_remove_failed".into()),
            }
        }
    }

    // Step 3: wipe exported views for this session and fsync parent dir.
    cleanup_views(&root, Some(session_uuid))?;
    let _ = File::open(&root).and_then(|d| d.sync_all());

    Ok(ShredReport {
        session_uuid: session_uuid.to_owned(),
        elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
        files_removed,
    })
}

/// Auto-shreds sessions past `hold_until_ms`, committed/discarded without hold, or orphaned > 24h,
/// and sweeps stale view PNGs older than 15 minutes.
pub fn sweep_expired_sessions(
    onboard_root: &Path,
    agents_key: &[u8; 32],
    now_ms: i64,
) -> Result<usize, String> {
    let root = super::canonical_parent_join(onboard_root)?;
    if !root.exists() {
        return Ok(0);
    }
    verify_private_dir(&root)?;
    let mut shredded = 0usize;
    for entry in fs::read_dir(&root).map_err(|_| "onboard_dir_unreadable")? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str.starts_with(".creating-") {
            let path = entry.path();
            if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_dir())
                && verify_private_dir(&path).is_ok()
                && is_older_than(&path, STAGING_ORPHAN_TTL_MS)
            {
                let _ = fs::remove_dir_all(&path);
            }
            continue;
        }
        if validate_session_uuid(name_str).is_err() {
            continue;
        }
        let uuid = name_str;
        let should_shred = match HotStore::open(&root, agents_key, uuid, true) {
            Ok(store) => match store.meta() {
                Ok(meta) => {
                    if let Some(until) = meta.hold_until_ms {
                        now_ms >= until
                    } else if matches!(meta.status.as_str(), "committed" | "discarded" | "expired")
                    {
                        true
                    } else {
                        now_ms.saturating_sub(meta.created_at_ms) >= ORPHAN_TTL_MS
                    }
                }
                Err(e) => {
                    is_structural_corrupt_err(&e) && is_older_than(&entry.path(), ORPHAN_TTL_MS)
                }
            },
            Err(e) => should_shred_unopenable(&entry.path(), &e),
        };
        if should_shred && shred_hot_session(&root, uuid).is_ok() {
            shredded += 1;
        }
    }
    let _ = sweep_stale_views(&root, VIEW_TTL_SECS);
    Ok(shredded)
}

pub fn sweep_stale_views(onboard_root: &Path, max_age_secs: u64) -> Result<usize, String> {
    let root = super::canonical_parent_join(onboard_root)?;
    match fs::symlink_metadata(&root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(_) => return Err("onboard_dir_unreadable".into()),
        Ok(_) => verify_private_dir(&root)?,
    }
    let views = root.join("views");
    match fs::symlink_metadata(&views) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(_) => return Err("views_dir_unreadable".into()),
        Ok(_) => verify_private_dir(&views)?,
    }
    let mut removed = 0usize;
    let now = SystemTime::now();
    let max_age = Duration::from_secs(max_age_secs);
    let is_expired = |meta: &fs::Metadata| {
        meta.modified()
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age >= max_age)
    };
    for entry in fs::read_dir(&views).map_err(|_| "views_dir_unreadable")? {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_dir() {
            if verify_private_dir(&path).is_err() {
                continue;
            }
            let Ok(children) = fs::read_dir(&path) else {
                continue;
            };
            let mut saw_entries = false;
            let mut removed_in_dir = 0usize;
            let mut kept_in_dir = false;
            for child in children {
                let Ok(child) = child else {
                    kept_in_dir = true;
                    continue;
                };
                saw_entries = true;
                let child_path = child.path();
                let Ok(child_meta) = fs::symlink_metadata(&child_path) else {
                    continue;
                };
                if is_expired(&child_meta) {
                    let ok = if child_meta.file_type().is_dir() {
                        fs::remove_dir_all(&child_path).is_ok()
                    } else {
                        fs::remove_file(&child_path).is_ok()
                    };
                    if ok {
                        removed += 1;
                        removed_in_dir += 1;
                    } else {
                        kept_in_dir = true;
                    }
                } else {
                    kept_in_dir = true;
                }
            }
            if !kept_in_dir && (removed_in_dir > 0 || (!saw_entries && is_expired(&meta))) {
                let _ = fs::remove_dir(&path);
            }
        } else if is_expired(&meta) && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

fn is_structural_corrupt_err(err: &str) -> bool {
    matches!(err, "sqlite_query_11" | "hot_meta_missing" | "invalid_salt")
}

/// Decides whether an unopenable session directory is safe to shred.
/// NEVER shreds on transient errors (`SQLITE_BUSY`/`SQLITE_LOCKED`, `EMFILE`/`SQLITE_CANTOPEN`,
/// `SQLITE_IOERR`, `salt_read_failed`), key mismatches (`SQLITE_NOTADB`), or permission/symlink
/// errors; only shreds genuinely incomplete directories past `CREATION_GRACE_MS` or verified
/// structural corruption past `ORPHAN_TTL_MS`.
fn should_shred_unopenable(dir: &Path, err: &str) -> bool {
    if err == "private_file_missing" {
        let missing_core = !dir.join("salt.bin").exists() || !dir.join("hot.db").exists();
        return missing_core && is_older_than(dir, CREATION_GRACE_MS);
    }
    is_structural_corrupt_err(err) && is_older_than(dir, ORPHAN_TTL_MS)
}

fn is_older_than(path: &Path, ttl_ms: i64) -> bool {
    fs::symlink_metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age.as_millis() as i64 >= ttl_ms)
}
