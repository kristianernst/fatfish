//! View file materialization, macOS backup exclusion xattr, and onboard view cleanup / one-hop lookup.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

use crate::ids::Feeder;
use crate::journal::{Filter, Journal, Record};
use crate::storage::host::fill_random;

use super::{Error, MaterializedImage, Reads, Selector, agents};

/// Time Machine's sticky exclusion, what `tmutil addexclusion` sets: the value is the
/// binary plist of the string `com.apple.backupd`.
pub const BACKUP_EXCLUDE_XATTR: &str = "com.apple.metadata:com_apple_backup_excludeItem";
pub const BACKUP_EXCLUDE_VALUE: [u8; 61] = *b"bplist00\x5f\x10\x11com.apple.backupd\x08\
    \0\0\0\0\0\0\x01\x01\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x1c";

/// Applies Time Machine exclusion xattr on macOS (best effort, no-op on other OSes).
pub(crate) fn exclude_from_backup_path(path: &Path) {
    exclude_from_backup(path);
}

/// Keeps a path out of Time Machine, best effort: a failure leaves the path where it is.
/// Linux has no standard backup flag.
#[cfg(target_os = "macos")]
pub(super) fn exclude_from_backup(path: &Path) {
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
pub(super) fn exclude_from_backup(_path: &Path) {}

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
            ensure_private_views_dir(views_dir)?;
            (views_dir.join(format!("{id}.{ext}")), false)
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

fn ensure_private_dir(dir: &Path, create_parents: bool) -> Result<(), Error> {
    if create_parents && let Some(gp) = dir.parent() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(gp)
            .map_err(|_| Error::of("view_unsafe"))?;
    }
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            // SAFETY: geteuid has no preconditions and cannot fail.
            let euid = unsafe { libc::geteuid() };
            if meta.file_type().is_symlink()
                || !meta.is_dir()
                || meta.uid() != euid
                || meta.mode() & 0o077 != 0
            {
                return Err(Error::of("view_unsafe"));
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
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
/// (never a symlink) with byte-identical contents before reusing it.
fn verify_reusable_cache_view(dest: &Path, bytes: &[u8]) -> Result<(), Error> {
    let meta = fs::symlink_metadata(dest).map_err(|_| Error::of("view_unsafe"))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(Error::of("view_unsafe"));
    }
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    if meta.uid() != euid || meta.mode() & 0o077 != 0 {
        return Err(Error::of("view_unsafe"));
    }
    let mut existing = Vec::new();
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(dest)
        .map_err(|_| Error::of("view_unsafe"))?;
    file.read_to_end(&mut existing)
        .map_err(|_| Error::of("view_unsafe"))?;
    if existing == bytes {
        exclude_from_backup(dest);
        return Ok(());
    }
    Err(Error::of("view_exists"))
}

/// Writes an image view file atomically (`0600` + `O_NOFOLLOW | O_EXCL` temp + `hard_link`),
/// refusing symlinks and never clobbering existing files blindly. Sets the Time Machine
/// exclusion xattr on macOS before publish.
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
        .and_then(|()| file.sync_all())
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
    let _ = fs::File::open(dir).and_then(|d| d.sync_all());
    Ok(())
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
            if within_since {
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
    if crate::onboard::verify_private_dir(&root).is_err()
        || crate::onboard::verify_private_dir(&views_dir).is_err()
    {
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
            if crate::onboard::verify_private_dir(&sess_views).is_ok()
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
