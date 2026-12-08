//! Atomic keyfile publishing, permission verification, and dead-PID temp reaping.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use zeroize::Zeroizing;

use crate::storage::host::fill_random;

use super::{Error, Paths};

/// Whether `write_key` published its key or a racer's key was already there.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum KeyPublish {
    Published,
    LostRace,
}

/// Writes the key so it appears whole or not at all. The bytes go to a
/// temp file made `O_EXCL` 0600 (never a chmod after; umask can only narrow it) in
/// the key's folder and are fsynced; `link(2)` then publishes it under the real name,
/// failing if anything is already there, so a crash never leaves a short key and an
/// existing key is never replaced. The temp name is unlinked either way and the folder
/// fsynced. A crash between link and unlink leaves a 0600 temp file holding the key;
/// `reap_stale_key_temps` removes such orphans once their pid is gone.
pub(super) fn write_key(path: &Path, key: &[u8; 32]) -> Result<KeyPublish, Error> {
    let internal = |_| Error::of("internal");
    let dir = path.parent().ok_or_else(|| Error::of("internal"))?;
    let mut nonce = [0u8; 8];
    fill_random(&mut nonce).map_err(internal)?;
    let tmp = dir.join(format!(
        ".agents.key.{}.{}",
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
    let linked = file
        .write_all(key)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::hard_link(&tmp, path));
    let _ = fs::remove_file(&tmp);
    match linked {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => return Ok(KeyPublish::LostRace),
        Err(_) => return Err(Error::of("internal")),
    }
    fs::File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|_| Error::of("internal"))?;
    Ok(KeyPublish::Published)
}

/// Removes key temp files whose creating pid is gone. Best
/// effort: a failure or an unprovable temp never fails the caller. A temp counts
/// as ours only when its name is `.agents.key.<pid>.<nonce>`, it is a regular
/// file (never a symlink) owned by the euid with no group/other bits and at most
/// 32 bytes, and `kill(pid, 0)` says that pid no longer exists; a live pid, a
/// reused pid and this process are all left alone, so a racer mid-publish is
/// never reaped. Unlinking a hard-linked temp only drops that name: a published
/// `agents.key` keeps its bytes and goes back to one link.
pub(super) fn reap_stale_key_temps(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    let mut removed = false;
    for entry in entries.flatten() {
        if !entry.file_name().to_str().is_some_and(is_stale_key_temp) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.uid() != euid || meta.mode() & 0o077 != 0 || meta.len() > 32 {
            continue;
        }
        if fs::remove_file(&path).is_ok() {
            removed = true;
        }
    }
    if removed && let Ok(dir_file) = fs::File::open(dir) {
        let _ = dir_file.sync_all();
    }
}

/// Removes `.agents.init.<pid>.<nonce>` staging directories left behind by a killed `init`
/// whose creating pid is no longer alive. Never touches live pids, symlinks, or foreign dirs.
pub(super) fn reap_stale_init_dirs(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    let mut removed = false;
    for entry in entries.flatten() {
        if !entry.file_name().to_str().is_some_and(is_stale_init_dir) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink()
            || !meta.is_dir()
            || meta.uid() != euid
            || meta.mode() & 0o077 != 0
        {
            continue;
        }
        if fs::remove_dir_all(&path).is_ok() {
            removed = true;
        }
    }
    if removed && let Ok(dir_file) = fs::File::open(dir) {
        let _ = dir_file.sync_all();
    }
}

fn is_stale_init_dir(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(".agents.init.") else {
        return false;
    };
    let Some((pid, nonce)) = rest.split_once('.') else {
        return false;
    };
    if nonce.contains('.') || u64::from_str_radix(nonce, 16).is_err() {
        return false;
    }
    let Ok(pid) = pid.parse::<libc::pid_t>() else {
        return false;
    };
    pid > 0 && pid != libc::pid_t::try_from(std::process::id()).unwrap_or(-1) && !pid_alive(pid)
}

/// Whether a `.agents.key.<pid>.<nonce>` temp name's pid is gone.
fn is_stale_key_temp(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(".agents.key.") else {
        return false;
    };
    let Some((pid, nonce)) = rest.split_once('.') else {
        return false;
    };
    if nonce.contains('.') || nonce.parse::<u64>().is_err() {
        return false;
    }
    let Ok(pid) = pid.parse::<libc::pid_t>() else {
        return false;
    };
    pid > 0 && pid != libc::pid_t::try_from(std::process::id()).unwrap_or(-1) && !pid_alive(pid)
}

fn pid_alive(pid: libc::pid_t) -> bool {
    // SAFETY: signal 0 sends nothing; it only probes whether the pid exists.
    if unsafe { libc::kill(pid, 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Reads and verifies the 32-byte `agents.key` (same permission/owner/no-symlink checks as open).
pub fn read_key_bytes(paths: &Paths) -> Result<Zeroizing<[u8; 32]>, Error> {
    read_key(paths)
}

/// The key must be a 32-byte regular file this user owns, readable by no one
/// else, and never a symlink. Its bytes never pass through env or argv.
pub(super) fn read_key(paths: &Paths) -> Result<Zeroizing<[u8; 32]>, Error> {
    let journal = fs::symlink_metadata(&paths.journal).is_ok();
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(&paths.key)
    {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Err(Error::of(if journal {
                "key_missing"
            } else {
                "not_initialized"
            }));
        }
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            return Err(Error::of("key_unreadable"));
        }
        Err(_) => return Err(Error::of("key_invalid")),
    };
    let meta = file.metadata().map_err(|_| Error::of("key_invalid"))?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.len() != 32 {
        return Err(Error::of("key_invalid"));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(Error::of("key_permissions_too_open"));
    }
    key_dir_private(paths)?;
    // Only once the key and its folder have passed every check: clear temps a
    // crash left behind, so any command, not only `init`, tidies them.
    if let Some(dir) = paths.key.parent() {
        reap_stale_key_temps(dir);
    }
    let mut key = Zeroizing::new([0u8; 32]);
    file.read_exact(key.as_mut())
        .map_err(|_| Error::of("key_invalid"))?;
    Ok(key)
}

/// The key's folder, symlinks followed (a dotfile manager may link `~/.config`), must
/// be ours and closed to group and others, as OpenSSH wants of its key folder.
/// Nothing is chmodded: `key_permissions_too_open`, and the CLI names the folder and fix.
pub(super) fn key_dir_private(paths: &Paths) -> Result<(), Error> {
    let dir = paths.key.parent().ok_or_else(|| Error::of("key_invalid"))?;
    let meta = fs::metadata(dir).map_err(|e| {
        if e.kind() == ErrorKind::PermissionDenied {
            Error::of("key_unreadable")
        } else {
            Error::of("key_invalid")
        }
    })?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(Error::of("key_permissions_too_open"));
    }
    Ok(())
}
