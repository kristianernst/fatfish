//! View file materialization, macOS backup exclusion xattr, and onboard view cleanup / one-hop lookup.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, SystemTime};

use zeroize::Zeroizing;

use crate::ids::Feeder;
use crate::journal::{Filter, Journal, Record};
use crate::storage::host::{
    PrivatePathError, check_private_owner_and_mode, fill_random, verify_private_dir,
    verify_private_file,
};

use super::{Error, MaterializedImage, Reads, Selector, agents};

/// Plaintext decrypted view files in `<cache>/views/` expire after 15 minutes of inactivity.
pub const VIEW_TTL_SECS: u64 = 15 * 60;

/// Time Machine's sticky exclusion, what `tmutil addexclusion` sets: the value is the
/// binary plist of the string `com.apple.backupd`.
pub const BACKUP_EXCLUDE_XATTR: &str = "com.apple.metadata:com_apple_backup_excludeItem";
pub const BACKUP_EXCLUDE_VALUE: [u8; 61] = *b"bplist00\x5f\x10\x11com.apple.backupd\x08\
    \0\0\0\0\0\0\x01\x01\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x1c";

/// Keeps a path out of Time Machine, best effort: a failure leaves the path where it is.
/// Linux has no standard backup flag.
#[cfg(target_os = "macos")]
pub fn exclude_from_backup(path: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let (Ok(cpath), Ok(name)) = (
        std::ffi::CString::new(path.as_os_str().as_bytes()),
        std::ffi::CString::new(BACKUP_EXCLUDE_XATTR),
    ) else {
        return;
    };
    // SAFETY: both strings are NUL-terminated and outlive the call; the value is a
    // valid buffer of the length given. XATTR_NOFOLLOW: never tag a symlink's target.
    unsafe {
        libc::setxattr(
            cpath.as_ptr(),
            name.as_ptr(),
            BACKUP_EXCLUDE_VALUE.as_ptr().cast(),
            BACKUP_EXCLUDE_VALUE.len(),
            0,
            libc::XATTR_NOFOLLOW,
        );
    }
}

#[cfg(not(target_os = "macos"))]
pub fn exclude_from_backup(_path: &Path) {}

/// Best-effort TTL sweep for `<cache>/views/`: removes `.png`, `.webp`, and abandoned
/// `.fatfish-view.*` regular files owned by `euid` whose `mtime` is at least 15 minutes
/// (`VIEW_TTL_SECS`) older than `now`. Refuses symlinks on `views_dir` and on every entry.
pub fn sweep_expired_views(views_dir: &Path, now: SystemTime) -> usize {
    sweep_expired_views_with_ttl(views_dir, now, Duration::from_secs(VIEW_TTL_SECS))
}

/// Like [`sweep_expired_views`], with an explicit `ttl` for deterministic tests.
pub fn sweep_expired_views_with_ttl(views_dir: &Path, now: SystemTime, ttl: Duration) -> usize {
    if verify_private_dir(views_dir).is_err() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(views_dir) else {
        return 0;
    };
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let is_img = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| matches!(ext, "png" | "webp"));
        let is_temp = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name.starts_with(".fatfish-view."));
        if !is_img && !is_temp {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() || meta.uid() != euid {
            continue;
        }
        // Treat both expired mtimes and suspiciously future mtimes (> 60s skew) as expired
        // so a future-dated file cannot dodge the plaintext TTL sweep indefinitely.
        let expired =
            meta.modified()
                .ok()
                .is_some_and(|modified| match now.duration_since(modified) {
                    Ok(age) => age >= ttl,
                    Err(ahead) => ahead.duration() > Duration::from_secs(60),
                });
        if expired && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Materializes a retained image to `out_path` or default owner-only `0700`
/// `<views_dir>/<id>.<ext>` atomically (`0600`, `O_NOFOLLOW | O_EXCL`, Time-Machine excluded).
pub(super) fn materialize_image<R: Reads + ?Sized>(
    reads: &R,
    id: &str,
    views_dir: &Path,
    out_path: Option<&Path>,
) -> Result<MaterializedImage, Error> {
    if id.is_empty()
        || id.contains(['/', '\\'])
        || id == "."
        || id == ".."
        || id.chars().any(char::is_control)
    {
        return Err(Error::of("not_found"));
    }
    let image = reads.show_image(id)?;
    let ext = match image.encoding.as_str() {
        "image/webp" => "webp",
        "image/png" => "png",
        _ => return Err(Error::of("internal")),
    };
    let (dest, explicit_out) = match out_path {
        Some(path) => {
            let abs = std::path::absolute(path).map_err(|_| Error::of("usage"))?;
            (abs, true)
        }
        None => {
            let abs_views = std::path::absolute(views_dir).map_err(|_| Error::of("usage"))?;
            ensure_private_views_dir(&abs_views)?;
            (abs_views.join(format!("{id}.{ext}")), false)
        }
    };
    write_view_atomically(&dest, &image.bytes, explicit_out)?;
    Ok(MaterializedImage {
        path: dest,
        mime_type: image.encoding,
        width: image.width,
        height: image.height,
    })
}

/// Materializes a retained image to a per-request ephemeral owner-only file inside `views_dir`
/// (`<views_dir>/<id>-rpc-<pid>-<nonce>.<ext>`), keeping `fatfish.app`'s unlink-after-decode
/// lifecycle isolated from CLI/agent 15-minute cached views (`<views_dir>/<id>.<ext>`).
/// Because it lives directly in `views_dir` with a `.png`/`.webp` extension, `SecureImageLoader`,
/// the 15-minute TTL sweeper, and `forget` cleanup all cover it automatically.
pub(super) fn materialize_ephemeral_image<R: Reads + ?Sized>(
    reads: &R,
    id: &str,
    views_dir: &Path,
) -> Result<MaterializedImage, Error> {
    if id.is_empty()
        || id.contains(['/', '\\'])
        || id == "."
        || id == ".."
        || id.chars().any(char::is_control)
    {
        return Err(Error::of("not_found"));
    }
    let image = reads.show_image(id)?;
    let ext = match image.encoding.as_str() {
        "image/webp" => "webp",
        "image/png" => "png",
        _ => return Err(Error::of("internal")),
    };
    let abs_views = std::path::absolute(views_dir).map_err(|_| Error::of("usage"))?;
    ensure_private_views_dir(&abs_views)?;
    let mut nonce = [0u8; 8];
    fill_random(&mut nonce).map_err(|_| Error::of("internal"))?;
    let dest = abs_views.join(format!(
        "{id}-rpc-{}-{:016x}.{ext}",
        std::process::id(),
        u64::from_ne_bytes(nonce)
    ));
    write_view_atomically(&dest, &image.bytes, false)?;
    Ok(MaterializedImage {
        path: dest,
        mime_type: image.encoding,
        width: image.width,
        height: image.height,
    })
}

fn ensure_private_dir(dir: &Path, create_parents: bool) -> Result<(), Error> {
    if create_parents && let Some(gp) = dir.parent() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(gp)
            .map_err(|_| Error::of("view_unsafe"))?;
    }
    match verify_private_dir(dir) {
        Ok(_) => {}
        Err(PrivatePathError::Missing) => {
            DirBuilder::new()
                .mode(0o700)
                .create(dir)
                .map_err(|_| Error::of("view_unsafe"))?;
        }
        Err(_) => return Err(Error::of("view_unsafe")),
    }
    exclude_from_backup(dir);
    Ok(())
}

/// Ensures both the fatfish cache directory (`<cache>`) and `<cache>/views` exist with mode
/// `0700`, belong to this user, are not symlinks, and are marked Time-Machine-excluded on macOS.
fn ensure_private_views_dir(views_dir: &Path) -> Result<(), Error> {
    if let Some(parent) = views_dir.parent() {
        ensure_private_dir(parent, true)?;
    }
    ensure_private_dir(views_dir, false)?;
    Ok(())
}

/// Verifies an already-materialized default-cache view file is a regular owner-only file
/// (never a symlink) with byte-identical contents before reusing it, refreshing its `mtime`
/// on the `O_NOFOLLOW`-opened descriptor so actively used views stay alive past the 15-minute TTL.
fn verify_reusable_cache_view(dest: &Path, bytes: &[u8]) -> Result<(), Error> {
    verify_private_file(dest).map_err(|_| Error::of("view_unsafe"))?;
    let mut existing = Zeroizing::new(Vec::new());
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(dest)
        .map_err(|_| Error::of("view_unsafe"))?;
    let meta = file.metadata().map_err(|_| Error::of("view_unsafe"))?;
    if !meta.is_file() || check_private_owner_and_mode(&meta).is_err() {
        return Err(Error::of("view_unsafe"));
    }
    file.read_to_end(&mut existing)
        .map_err(|_| Error::of("view_unsafe"))?;
    if existing.as_slice() == bytes {
        exclude_from_backup(dest);
        let _ = file.set_modified(SystemTime::now());
        return Ok(());
    }
    Err(Error::of("view_exists"))
}

/// Writes an image view file atomically (`0600` + `O_NOFOLLOW | O_EXCL` temp + `hard_link`),
/// refusing symlinks and never clobbering existing files blindly. Sets the Time Machine
/// exclusion xattr on macOS before publish.
///
/// Transient default-cache views (`!explicit_out`) skip `sync_all()` barriers because callers
/// typically unlink them shortly after reading; explicit `--out` writes (`explicit_out`) keep
/// both file and parent-directory `sync_all()` durability barriers.
pub(super) fn write_view_atomically(
    dest: &Path,
    bytes: &[u8],
    explicit_out: bool,
) -> Result<(), Error> {
    let dir = dest.parent().ok_or_else(|| Error::of("usage"))?;
    let dir_ok = if explicit_out {
        fs::metadata(dir).is_ok_and(|m| m.is_dir())
    } else {
        fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir())
    };
    if !dir_ok {
        return Err(Error::of("usage"));
    }
    match fs::symlink_metadata(dest) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(Error::of("view_unsafe"));
            }
            if explicit_out {
                return Err(Error::of("view_exists"));
            }
            return verify_reusable_cache_view(dest, bytes);
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(Error::of("view_unsafe")),
    }

    let mut nonce = [0u8; 8];
    fill_random(&mut nonce).map_err(|_| Error::of("internal"))?;
    let tmp = dir.join(format!(
        ".fatfish-view.{}.{:016x}",
        std::process::id(),
        u64::from_ne_bytes(nonce)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)
        .map_err(|_| Error::of("internal"))?;
    let written = file
        .write_all(bytes)
        .and_then(|()| {
            if explicit_out {
                sync_file(&file)
            } else {
                Ok(())
            }
        })
        .map(|()| exclude_from_backup(&tmp))
        .and_then(|()| fs::hard_link(&tmp, dest));
    let _ = fs::remove_file(&tmp);
    match written {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            if !explicit_out {
                return verify_reusable_cache_view(dest, bytes);
            }
            return Err(Error::of("view_exists"));
        }
        Err(_) => return Err(Error::of("internal")),
    }
    exclude_from_backup(dest);
    if explicit_out {
        let _ = fs::File::open(dir).and_then(|d| sync_dir(&d));
    }
    Ok(())
}

fn sync_file(file: &fs::File) -> std::io::Result<()> {
    #[cfg(test)]
    test_sync_counts::record_file_sync();
    file.sync_all()
}

fn sync_dir(dir: &fs::File) -> std::io::Result<()> {
    #[cfg(test)]
    test_sync_counts::record_dir_sync();
    dir.sync_all()
}

pub(super) fn surface_one_hop_onboard_briefs(
    journal: &Journal,
    words: &[&str],
    filter: &Filter,
    records: &mut Vec<Record>,
) -> Result<BTreeMap<String, usize>, Error> {
    if !filter.feeders.is_empty() && !filter.feeders.contains(&Feeder::Note) {
        return Ok(BTreeMap::new());
    }
    let (boosts, missing_ids) = {
        let existing_ids: BTreeSet<&str> = records
            .iter()
            .filter_map(|r| r.envelope["observation_id"].as_str())
            .collect();
        let cand_ids: Vec<&str> = existing_ids.iter().copied().collect();
        let cand_locators: BTreeSet<&str> = records
            .iter()
            .filter_map(|r| r.envelope["item"]["locator"].as_str())
            .collect();
        let loc_refs: Vec<&str> = cand_locators.iter().copied().collect();
        let matched =
            crate::onboard::compact::lookup_one_hop_briefs(journal, words, &cand_ids, &loc_refs)?;
        let mut boosts = BTreeMap::new();
        let mut missing_ids = Vec::new();
        for (brief_id, count) in matched {
            if !existing_ids.contains(brief_id.as_str()) {
                missing_ids.push(brief_id.clone());
            }
            boosts.insert(brief_id, count);
        }
        (boosts, missing_ids)
    };
    let ws = agents();
    for brief_id in missing_ids {
        if let Some(record) = journal.item(&ws, &brief_id)? {
            let within_since = match filter.since.as_deref() {
                Some(since) => record.envelope["time"]["wall_start"]
                    .as_str()
                    .is_some_and(|w| w >= since),
                None => true,
            };
            let has_live_image = !filter.images_only || record.image_availability == "retained";
            if within_since && has_live_image {
                records.push(record);
            }
        }
    }
    Ok(boosts)
}

pub(super) fn cleanup_forgotten_onboard_views(journal: &Journal, selector: &Selector) {
    let Ok(root) = crate::onboard::hot::onboard_root_from_journal_dir(journal.directory()) else {
        return;
    };
    if matches!(selector, Selector::All) {
        let _ = crate::onboard::hot::cleanup_views(&root, None);
        return;
    }
    let views_dir = root.join("views");
    if verify_private_dir(&root).is_err() || verify_private_dir(&views_dir).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(&views_dir) else {
        return;
    };
    let mut live_sessions = BTreeSet::new();
    let mut cursor = String::new();
    loop {
        let Ok(rows) = journal.db().query(
            "SELECT session_id FROM sessions WHERE session_id>?1 ORDER BY session_id ASC LIMIT 500",
            &[crate::storage::Param::Text(&cursor)],
        ) else {
            break;
        };
        if rows.is_empty() {
            break;
        }
        for r in &rows {
            if let Some(crate::storage::Cell::Text(s)) = r.first() {
                cursor = s.clone();
                live_sessions.insert(s.clone());
            }
        }
        if rows.len() < 500 {
            break;
        }
    }
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(uuid) = name.to_str() else { continue };
        let still_hot = fs::symlink_metadata(root.join(uuid)).is_ok();
        if !still_hot && !live_sessions.contains(uuid) {
            let _ = crate::onboard::hot::cleanup_views(&root, Some(uuid));
        } else if !live_sessions.contains(uuid)
            || matches!(
                selector,
                Selector::Id(_) | Selector::Ref(_) | Selector::Feeder(_)
            )
        {
            // Wipe exported cold-frame view PNGs whenever a session is forgotten (even with
            // `--hold 24h`) or a frame/ref/feeder is forgotten; active hot `f-*.png` views stay intact.
            let sess_views = views_dir.join(uuid);
            if verify_private_dir(&sess_views).is_ok()
                && let Ok(files) = fs::read_dir(&sess_views)
            {
                for f in files.flatten() {
                    let fname = f.file_name();
                    if fname.to_str().is_some_and(|n| n.starts_with("cold-f-")) {
                        let _ = fs::remove_file(f.path());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod test_sync_counts {
    use std::cell::Cell;

    thread_local! {
        static FILE_SYNCS: Cell<usize> = const { Cell::new(0) };
        static DIR_SYNCS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn reset() {
        FILE_SYNCS.with(|c| c.set(0));
        DIR_SYNCS.with(|c| c.set(0));
    }

    pub(super) fn record_file_sync() {
        FILE_SYNCS.with(|c| c.set(c.get() + 1));
    }

    pub(super) fn record_dir_sync() {
        DIR_SYNCS.with(|c| c.set(c.get() + 1));
    }

    pub(super) fn counts() -> (usize, usize) {
        (FILE_SYNCS.with(Cell::get), DIR_SYNCS.with(Cell::get))
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::MetadataExt;

    use super::*;
    use crate::storage::host::{TempDir, random_uuid};

    #[cfg(target_os = "macos")]
    fn has_backup_exclusion_xattr(path: &Path) -> bool {
        use std::os::unix::ffi::OsStrExt;
        let cpath = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        let cname = std::ffi::CString::new(BACKUP_EXCLUDE_XATTR).unwrap();
        let mut buf = [0u8; 64];
        // SAFETY: valid NUL-terminated C strings and output buffer.
        let n = unsafe {
            libc::getxattr(
                cpath.as_ptr(),
                cname.as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                0,
                libc::XATTR_NOFOLLOW,
            )
        };
        n as usize == BACKUP_EXCLUDE_VALUE.len()
            && buf[..BACKUP_EXCLUDE_VALUE.len()] == BACKUP_EXCLUDE_VALUE
    }

    #[test]
    fn transient_cache_view_skips_fsync_while_explicit_out_syncs_file_and_dir() {
        let root = TempDir(
            std::env::temp_dir().join(format!("fatfish-view-sync-{}", random_uuid().unwrap())),
        );
        let views_dir = root.0.join("cache").join("views");
        ensure_private_views_dir(&views_dir).unwrap();
        let payload = b"RIFF....WEBPVP8 synthetic-view-bytes";

        // Default transient cache write (`explicit_out = false`): zero fsyncs, 0600, atomic.
        test_sync_counts::reset();
        let cache_dest = views_dir.join("item-1.webp");
        write_view_atomically(&cache_dest, payload, false).unwrap();
        assert_eq!(test_sync_counts::counts(), (0, 0));
        assert_eq!(fs::read(&cache_dest).unwrap(), payload);
        assert_eq!(
            fs::symlink_metadata(&cache_dest).unwrap().mode() & 0o777,
            0o600
        );
        #[cfg(target_os = "macos")]
        assert!(has_backup_exclusion_xattr(&cache_dest));
        // Re-using an identical default cache view succeeds with zero fsyncs.
        write_view_atomically(&cache_dest, payload, false).unwrap();
        assert_eq!(test_sync_counts::counts(), (0, 0));
        // No leftover `.fatfish-view.*` temp files.
        let leftovers: Vec<_> = fs::read_dir(&views_dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".fatfish-view.")
            })
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");

        // Explicit `--out` write (`explicit_out = true`): keeps BOTH file and parent-dir fsyncs.
        test_sync_counts::reset();
        let out_dest = root.0.join("exported.webp");
        write_view_atomically(&out_dest, payload, true).unwrap();
        assert_eq!(test_sync_counts::counts(), (1, 1));
        assert_eq!(fs::read(&out_dest).unwrap(), payload);
        assert_eq!(
            fs::symlink_metadata(&out_dest).unwrap().mode() & 0o777,
            0o600
        );
        #[cfg(target_os = "macos")]
        assert!(has_backup_exclusion_xattr(&out_dest));

        // Explicit `--out` still refuses overwriting an existing file without extra fsyncs.
        test_sync_counts::reset();
        let err = write_view_atomically(&out_dest, payload, true).unwrap_err();
        assert_eq!(err.code, "view_exists");
        assert_eq!(test_sync_counts::counts(), (0, 0));
    }

    #[test]
    fn materialize_image_skips_fsync_for_default_views_dir_and_syncs_explicit_out() {
        use std::rc::Rc;
        use std::time::Duration;

        use zeroize::Zeroizing;

        use super::super::{AppshotStore, Engine, Paths};
        use crate::appshot::{APPSHOT_WEBP_PROJECTION, PreparedAppshot, webp::synthetic_webp_vp8l};
        use crate::clock::ManualClock;

        let root = TempDir(
            std::env::temp_dir().join(format!("fatfish-mat-sync-{}", random_uuid().unwrap())),
        );
        let paths = Paths::under(&root.0).unwrap();
        let clock: Rc<dyn crate::clock::WallClock> =
            Rc::new(ManualClock::new(1_790_812_800_000_000_000));
        Engine::init(&paths, clock.clone(), Duration::ZERO).unwrap();
        let mut engine = Engine::open(&paths, clock, Duration::ZERO).unwrap();
        engine.set_window_images(true).unwrap();

        let webp = synthetic_webp_vp8l(64, 48);
        let appshot = PreparedAppshot {
            locator: "SyntheticApp".into(),
            reference: Some("mat-sync-1".into()),
            text: Zeroizing::new("Synthetic window capture for view sync test".into()),
            mime_type: "image/webp",
            projection_version: APPSHOT_WEBP_PROJECTION,
            image_bytes: Zeroizing::new(webp.clone()),
            original_width: 64,
            original_height: 48,
            stored_width: 64,
            stored_height: 48,
            pixels_per_unit: 1.0,
            opaque_masks: Vec::new(),
            tiled_dhash: None,
            pinned: false,
        };
        let AppshotStore::Paired(id) = engine.store_appshot(&appshot, false).unwrap() else {
            panic!("expected paired appshot");
        };

        // Default cache view (`out_path = None`): zero fsyncs.
        test_sync_counts::reset();
        let cached = engine.materialize_image(&id, &paths.views, None).unwrap();
        assert_eq!(test_sync_counts::counts(), (0, 0));
        assert_eq!(cached.path, paths.views.join(format!("{id}.webp")));
        assert_eq!(fs::read(&cached.path).unwrap(), webp);
        assert_eq!(
            fs::symlink_metadata(&cached.path).unwrap().mode() & 0o777,
            0o600
        );

        // Explicit `--out` (`out_path = Some(...)`): durable file + parent-dir fsyncs.
        test_sync_counts::reset();
        let out_file = root.0.join("user-export.webp");
        let exported = engine
            .materialize_image(&id, &paths.views, Some(&out_file))
            .unwrap();
        assert_eq!(test_sync_counts::counts(), (1, 1));
        assert_eq!(exported.path, out_file);
        assert_eq!(fs::read(&exported.path).unwrap(), webp);
        assert_eq!(
            fs::symlink_metadata(&exported.path).unwrap().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn sweep_expired_views_removes_stale_keeps_fresh_refreshes_reused_and_never_follows_symlinks() {
        use std::os::unix::fs::symlink;

        let root = TempDir(
            std::env::temp_dir().join(format!("fatfish-view-ttl-{}", random_uuid().unwrap())),
        );
        let views_dir = root.0.join("cache").join("views");
        ensure_private_views_dir(&views_dir).unwrap();

        let now = SystemTime::now();
        let old_time = now - Duration::from_secs(20 * 60);
        let fresh_time = now - Duration::from_secs(5 * 60);

        let payload = b"RIFF....WEBPVP8 synthetic-ttl-bytes";
        let old_webp = views_dir.join("old-item.webp");
        let old_png = views_dir.join("old-item.png");
        let fresh_png = views_dir.join("fresh-item.png");
        let stale_tmp = views_dir.join(".fatfish-view.99999.deadbeef01234567");
        let fresh_tmp = views_dir.join(".fatfish-view.99999.01234567deadbeef");
        let unrelated = views_dir.join("notes.txt");

        write_view_atomically(&old_webp, payload, false).unwrap();
        write_view_atomically(&old_png, payload, false).unwrap();
        write_view_atomically(&fresh_png, payload, false).unwrap();
        fs::write(&stale_tmp, b"partial").unwrap();
        fs::write(&fresh_tmp, b"inflight").unwrap();
        fs::write(&unrelated, b"keep").unwrap();

        for p in [&old_webp, &old_png, &stale_tmp, &unrelated] {
            fs::File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(old_time)
                .unwrap();
        }
        for p in [&fresh_png, &fresh_tmp] {
            fs::File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(fresh_time)
                .unwrap();
        }

        // Plant a symlink pointing at an outside victim file with a backdated mtime.
        let victim = root.0.join("victim.png");
        fs::write(&victim, b"do-not-delete").unwrap();
        fs::File::options()
            .write(true)
            .open(&victim)
            .unwrap()
            .set_modified(old_time)
            .unwrap();
        let sym = views_dir.join("evil-link.png");
        symlink(&victim, &sym).unwrap();

        // Sweep with default 15-minute TTL removes only the 3 expired view/temp files.
        let removed = sweep_expired_views(&views_dir, now);
        assert_eq!(removed, 3);
        assert!(!old_webp.exists());
        assert!(!old_png.exists());
        assert!(!stale_tmp.exists());
        assert!(fresh_png.exists());
        assert!(fresh_tmp.exists());
        assert!(unrelated.exists());
        assert!(victim.exists());
        assert_eq!(fs::read(&victim).unwrap(), b"do-not-delete");
        assert!(fs::symlink_metadata(&sym).unwrap().file_type().is_symlink());

        // Reusing `fresh_png` via `write_view_atomically(..., false)` refreshes its mtime to now!
        let before_reuse = fs::symlink_metadata(&fresh_png)
            .unwrap()
            .modified()
            .unwrap();
        write_view_atomically(&fresh_png, payload, false).unwrap();
        let after_reuse = fs::symlink_metadata(&fresh_png)
            .unwrap()
            .modified()
            .unwrap();
        assert!(
            after_reuse > before_reuse,
            "reused cache view must refresh mtime: before={before_reuse:?} after={after_reuse:?}"
        );

        // Sweep with a short 60s TTL sweeps the 5-min-old `fresh_tmp` while keeping the
        // just-refreshed `fresh_png` alive until its own 60s TTL elapses.
        assert_eq!(
            sweep_expired_views_with_ttl(
                &views_dir,
                after_reuse + Duration::from_secs(1),
                Duration::from_secs(60)
            ),
            1
        );
        assert!(fresh_png.exists());
        assert!(!fresh_tmp.exists());
        assert_eq!(
            sweep_expired_views_with_ttl(
                &views_dir,
                after_reuse + Duration::from_secs(61),
                Duration::from_secs(60)
            ),
            1
        );
        assert!(!fresh_png.exists());

        // Suspicious future mtime (> 60s ahead of `now`) is also swept so files cannot dodge TTL.
        let future_png = views_dir.join("future.png");
        write_view_atomically(&future_png, payload, false).unwrap();
        fs::File::options()
            .write(true)
            .open(&future_png)
            .unwrap()
            .set_modified(now + Duration::from_secs(3600))
            .unwrap();
        assert_eq!(sweep_expired_views(&views_dir, now), 1);
        assert!(!future_png.exists());

        // A symlinked views_dir itself is refused without touching its target directory.
        let real_dir = root.0.join("real-target");
        ensure_private_dir(&real_dir, false).unwrap();
        let target_png = real_dir.join("keep.png");
        write_view_atomically(&target_png, payload, false).unwrap();
        fs::File::options()
            .write(true)
            .open(&target_png)
            .unwrap()
            .set_modified(old_time)
            .unwrap();
        let dir_link = root.0.join("views-symlink");
        symlink(&real_dir, &dir_link).unwrap();
        assert_eq!(sweep_expired_views(&dir_link, now), 0);
        assert!(target_png.exists());
    }
}
