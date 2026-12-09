use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

#[cfg(test)]
pub(crate) struct TempDir(pub(crate) PathBuf);

#[cfg(test)]
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Typed failure returned by [`verify_private_dir`], [`verify_private_file`], and
/// [`check_private_owner_and_mode`] so callers map to their own domain error codes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PrivatePathError {
    Missing,
    WrongType,
    WrongOwner,
    PermissionsTooOpen,
}

/// Verifies `meta` (from `lstat` or `fstat`) is owned by `geteuid()` and has no
/// group/other permission bits (`mode & 0o077 == 0`).
pub fn check_private_owner_and_mode(meta: &fs::Metadata) -> Result<(), PrivatePathError> {
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    if meta.uid() != euid {
        return Err(PrivatePathError::WrongOwner);
    }
    if meta.mode() & 0o077 != 0 {
        return Err(PrivatePathError::PermissionsTooOpen);
    }
    Ok(())
}

/// Verifies via `lstat` that `path` is a non-symlink directory owned by `geteuid()`
/// with mode `0700` (no group/other bits set).
pub fn verify_private_dir(path: &Path) -> Result<fs::Metadata, PrivatePathError> {
    let meta = fs::symlink_metadata(path).map_err(|_| PrivatePathError::Missing)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(PrivatePathError::WrongType);
    }
    check_private_owner_and_mode(&meta)?;
    Ok(meta)
}

/// Verifies via `lstat` that `path` is a non-symlink regular file owned by `geteuid()`
/// with mode `0600` (no group/other bits set).
pub fn verify_private_file(path: &Path) -> Result<fs::Metadata, PrivatePathError> {
    let meta = fs::symlink_metadata(path).map_err(|_| PrivatePathError::Missing)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(PrivatePathError::WrongType);
    }
    check_private_owner_and_mode(&meta)?;
    Ok(meta)
}

/// Retries `op` with jittered exponential backoff (5 ms .. 50 ms) while `is_retryable`
/// holds and the elapsed time plus the next base delay stays within `wait`.
#[cfg_attr(not(any(feature = "embed-ort", test)), allow(dead_code))]
pub fn retry_busy<T, E>(
    wait: Duration,
    is_retryable: impl Fn(&E) -> bool,
    mut op: impl FnMut() -> Result<T, E>,
) -> Result<T, E> {
    let start = Instant::now();
    let mut delay = Duration::from_millis(5);
    loop {
        match op() {
            Ok(value) => return Ok(value),
            Err(err) if is_retryable(&err) && start.elapsed() + delay <= wait => {
                let mut jitter = [0u8];
                let _ = fill_random(&mut jitter);
                std::thread::sleep(delay + delay * u32::from(jitter[0]) / 512);
                delay = (delay * 2).min(Duration::from_millis(50));
            }
            Err(err) => return Err(err),
        }
    }
}

pub(crate) fn fill_random(buf: &mut [u8]) -> Result<(), String> {
    File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(buf))
        .map_err(|_| "os_randomness_unavailable".into())
}

pub(crate) fn random_key() -> Result<Zeroizing<[u8; 32]>, String> {
    let mut key = Zeroizing::new([0u8; 32]);
    fill_random(key.as_mut_slice())?;
    Ok(key)
}

pub(crate) fn random_uuid() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    fill_random(&mut bytes)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink};

    #[test]
    fn retry_busy_retries_only_retryable_errors_within_budget() {
        let mut attempts = 0u32;
        let ok = retry_busy(
            Duration::from_millis(100),
            |e: &&str| *e == "busy",
            || {
                attempts += 1;
                if attempts < 3 { Err("busy") } else { Ok(42) }
            },
        );
        assert_eq!(ok, Ok(42));
        assert_eq!(attempts, 3);

        let mut non_retryable_calls = 0u32;
        let fatal: Result<(), &str> = retry_busy(
            Duration::from_millis(100),
            |e: &&str| *e == "busy",
            || {
                non_retryable_calls += 1;
                Err("fatal")
            },
        );
        assert_eq!(fatal, Err("fatal"));
        assert_eq!(non_retryable_calls, 1);

        let mut zero_wait_calls = 0u32;
        let timed_out: Result<(), &str> = retry_busy(
            Duration::ZERO,
            |e: &&str| *e == "busy",
            || {
                zero_wait_calls += 1;
                Err("busy")
            },
        );
        assert_eq!(timed_out, Err("busy"));
        assert_eq!(zero_wait_calls, 1);
    }

    #[test]
    fn verify_private_dir_and_file_enforce_type_symlink_and_mode() {
        let root = TempDir(
            std::env::temp_dir().join(format!("fatfish-host-priv-{}", random_uuid().unwrap())),
        );
        fs::DirBuilder::new().mode(0o700).create(&root.0).unwrap();

        assert!(verify_private_dir(&root.0).is_ok());
        assert_eq!(
            verify_private_dir(&root.0.join("missing")).unwrap_err(),
            PrivatePathError::Missing
        );

        let file_path = root.0.join("secret.bin");
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file_path)
            .unwrap();
        assert!(verify_private_file(&file_path).is_ok());
        assert_eq!(
            verify_private_dir(&file_path).unwrap_err(),
            PrivatePathError::WrongType
        );
        assert_eq!(
            verify_private_file(&root.0).unwrap_err(),
            PrivatePathError::WrongType
        );

        let dir_link = root.0.join("dir_link");
        symlink(&root.0, &dir_link).unwrap();
        assert_eq!(
            verify_private_dir(&dir_link).unwrap_err(),
            PrivatePathError::WrongType
        );

        let file_link = root.0.join("file_link");
        symlink(&file_path, &file_link).unwrap();
        assert_eq!(
            verify_private_file(&file_link).unwrap_err(),
            PrivatePathError::WrongType
        );

        fs::set_permissions(&file_path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            verify_private_file(&file_path).unwrap_err(),
            PrivatePathError::PermissionsTooOpen
        );

        let open_dir = root.0.join("open_dir");
        fs::DirBuilder::new().mode(0o755).create(&open_dir).unwrap();
        fs::set_permissions(&open_dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            verify_private_dir(&open_dir).unwrap_err(),
            PrivatePathError::PermissionsTooOpen
        );
    }
}
