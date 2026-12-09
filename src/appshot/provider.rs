//! Validated headless `--ocr-stdin` provider discovery and subprocess invocation (zero `PATH`
//! lookup, never opens key or journal).

use std::ffi::OsStr;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use crate::appshot::import::ImportedOcr;

/// Optional absolute-path override for the headless OCR provider executable (primarily tests).
pub const OCR_PROVIDER_ENV: &str = "FATFISH_OCR_PROVIDER";
/// Maximum stdout payload accepted from the OCR provider (`128 KiB`).
pub const MAX_OCR_STDOUT_BYTES: usize = 128 * 1024;
/// Hard wall-clock timeout for one headless OCR subprocess invocation (`20 s`, exceeding
/// `OCRCommand.defaultTimeout` = `15 s` so Swift reports structured `timeout` before SIGKILL).
pub const DEFAULT_OCR_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OcrProviderError {
    /// No validated headless OCR provider is installed/available on this machine.
    Unavailable,
    /// Provider did not finish within the hard timeout.
    Timeout,
    /// Provider exited non-zero or failed I/O.
    Failed,
    /// Provider emitted oversized, multi-line, non-UTF-8, or malformed JSON output.
    InvalidOutput,
}

/// Validates a provider executable strictly before spawning (never searches `PATH`):
/// - safe absolute path with no NUL bytes and no `..` traversal components,
/// - non-symlink parent directory owned by `geteuid()` or `root` (`uid == 0`) with `mode & 0o022 == 0`,
/// - regular non-symlink file owned by `geteuid()` or `root` (`uid == 0`) with `mode & 0o022 == 0`,
///   owner execute bit (`0o100`) set (or other-exec `0o001` when root-owned), and no setuid/setgid (`0o6000`) bits.
pub fn validate_provider_executable(path: &Path) -> bool {
    if !is_safe_absolute_path(path) {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    if parent.as_os_str().is_empty() {
        return false;
    }
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };

    let Ok(parent_meta) = fs::symlink_metadata(parent) else {
        return false;
    };
    if parent_meta.file_type().is_symlink()
        || !parent_meta.file_type().is_dir()
        || (parent_meta.uid() != euid && parent_meta.uid() != 0)
        || parent_meta.mode() & 0o022 != 0
    {
        return false;
    }

    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    let owner_ok = meta.uid() == euid || meta.uid() == 0;
    let exec_ok = if meta.uid() == euid {
        meta.mode() & 0o100 != 0
    } else {
        meta.mode() & 0o001 != 0
    };
    !meta.file_type().is_symlink()
        && meta.file_type().is_file()
        && owner_ok
        && meta.mode() & 0o022 == 0
        && exec_ok
        && meta.mode() & 0o6000 == 0
}

fn is_safe_absolute_path(path: &Path) -> bool {
    let raw = path.as_os_str().as_bytes();
    if raw.is_empty() || raw[0] != b'/' || raw.contains(&0) {
        return false;
    }
    !path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
}

/// Discovers the validated headless `--ocr-stdin` provider without ever searching `PATH`.
///
/// Resolution order:
/// 1. Explicit `FATFISH_OCR_PROVIDER` env var (if set, NEVER falls back to standard paths).
/// 2. On macOS only: sibling `fatfish.app` bundle next to `current_exe`, then
///    `/Applications/fatfish.app/Contents/MacOS/fatfish`, then
///    `$HOME/Applications/fatfish.app/Contents/MacOS/fatfish`.
pub fn resolve_ocr_provider() -> Result<PathBuf, OcrProviderError> {
    let env_override = std::env::var_os(OCR_PROVIDER_ENV);
    let current_exe = std::env::current_exe().ok();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    resolve_ocr_provider_with(
        env_override.as_deref(),
        current_exe.as_deref(),
        home.as_deref(),
    )
}

fn resolve_ocr_provider_with(
    env_override: Option<&OsStr>,
    current_exe: Option<&Path>,
    home: Option<&Path>,
) -> Result<PathBuf, OcrProviderError> {
    if let Some(raw) = env_override {
        if raw.is_empty() {
            return Err(OcrProviderError::Unavailable);
        }
        let candidate = PathBuf::from(raw);
        return if validate_provider_executable(&candidate) {
            Ok(candidate)
        } else {
            Err(OcrProviderError::Unavailable)
        };
    }

    #[cfg(target_os = "macos")]
    {
        let self_id = current_exe.and_then(regular_identity);
        let mut candidates = Vec::new();

        if let Some(exe) = current_exe {
            let mut dirs = Vec::new();
            if let Some(dir) = exe.parent() {
                dirs.push(dir.to_path_buf());
            }
            if let Ok(real) = fs::canonicalize(exe)
                && let Some(dir) = real.parent()
                && !dirs.iter().any(|existing| existing == dir)
            {
                dirs.push(dir.to_path_buf());
            }
            for dir in dirs {
                candidates.push(dir.join("fatfish.app/Contents/MacOS/fatfish"));
                if dir
                    .file_name()
                    .and_then(OsStr::to_str)
                    .is_some_and(|name| matches!(name, "Helpers" | "Resources"))
                    && let Some(contents) = dir.parent()
                    && contents.file_name() == Some(OsStr::new("Contents"))
                {
                    candidates.push(contents.join("MacOS/fatfish"));
                }
            }
        }

        candidates.push(PathBuf::from(
            "/Applications/fatfish.app/Contents/MacOS/fatfish",
        ));
        if let Some(home) = home
            && is_safe_absolute_path(home)
        {
            candidates.push(home.join("Applications/fatfish.app/Contents/MacOS/fatfish"));
        }

        for candidate in candidates {
            if !validate_provider_executable(&candidate) {
                continue;
            }
            if let (Some(me), Some(them)) = (self_id, regular_identity(&candidate))
                && me == them
            {
                continue;
            }
            return Ok(candidate);
        }
        Err(OcrProviderError::Unavailable)
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = (current_exe, home);
        Err(OcrProviderError::Unavailable)
    }
}

#[cfg(target_os = "macos")]
fn regular_identity(path: &Path) -> Option<(u64, u64)> {
    let meta = fs::metadata(path).ok()?;
    meta.is_file().then_some((meta.dev(), meta.ino()))
}

/// Discovers the validated provider and invokes `<provider> --ocr-stdin` on `stripped_png`.
pub fn run_ocr_on_png(stripped_png: &[u8]) -> Result<ImportedOcr, OcrProviderError> {
    let provider = resolve_ocr_provider()?;
    run_ocr_with_provider(&provider, stripped_png, DEFAULT_OCR_TIMEOUT)
}

/// Invokes a specific validated headless `--ocr-stdin` provider with a scrubbed environment,
/// `current_dir("/")`, bounded `<= 128 KiB` single-line stdout, and hard timeout.
pub fn run_ocr_with_provider(
    provider: &Path,
    stripped_png: &[u8],
    timeout: Duration,
) -> Result<ImportedOcr, OcrProviderError> {
    if !validate_provider_executable(provider) {
        return Err(OcrProviderError::Unavailable);
    }
    let mut cmd = Command::new(provider);
    cmd.arg("--ocr-stdin")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Put the provider in its own process group so timeout/overflow cleanup kills any
    // helper descendants that inherited stdin/stdout pipes.
    // SAFETY: pre_exec calls only async-signal-safe setpgid(0, 0) between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setpgid(0, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let mut child = cmd.spawn().map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied => {
            OcrProviderError::Unavailable
        }
        _ => OcrProviderError::Failed,
    })?;

    let mut stdin_pipe = child.stdin.take().ok_or(OcrProviderError::Failed)?;
    let stdout_pipe = child.stdout.take().ok_or(OcrProviderError::Failed)?;

    let payload = Zeroizing::new(stripped_png.to_vec());
    let writer_handle = thread::spawn(move || {
        let _ = stdin_pipe.write_all(&payload);
        let _ = stdin_pipe.flush();
        drop(stdin_pipe);
        drop(payload);
    });

    let overflow = Arc::new(AtomicBool::new(false));
    let overflow_flag = Arc::clone(&overflow);
    let (tx, rx) = mpsc::sync_channel::<Result<Zeroizing<Vec<u8>>, ()>>(1);
    let reader_handle = thread::spawn(move || {
        let mut buf = Zeroizing::new(Vec::new());
        let read_res = stdout_pipe
            .take(MAX_OCR_STDOUT_BYTES as u64 + 1)
            .read_to_end(&mut buf);
        if buf.len() > MAX_OCR_STDOUT_BYTES {
            overflow_flag.store(true, Ordering::Release);
            let _ = tx.send(Err(()));
            return;
        }
        let _ = tx.send(read_res.map(|_| buf).map_err(|_| ()));
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        if overflow.load(Ordering::Acquire) {
            terminate_child_group(&mut child);
            if rx.recv_timeout(Duration::from_millis(50)).is_ok() {
                let _ = reader_handle.join();
                let _ = writer_handle.join();
            }
            return Err(OcrProviderError::InvalidOutput);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    terminate_child_group(&mut child);
                    if rx.recv_timeout(Duration::from_millis(50)).is_ok() {
                        let _ = reader_handle.join();
                        let _ = writer_handle.join();
                    }
                    return Err(OcrProviderError::Timeout);
                }
                let step = (deadline - now).min(Duration::from_millis(10));
                thread::sleep(step);
            }
            Err(_) => {
                terminate_child_group(&mut child);
                if rx.recv_timeout(Duration::from_millis(50)).is_ok() {
                    let _ = reader_handle.join();
                    let _ = writer_handle.join();
                }
                return Err(OcrProviderError::Failed);
            }
        }
    };

    let remaining = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(50));
    let raw_stdout = match rx.recv_timeout(remaining) {
        Ok(Ok(buf)) => {
            let _ = reader_handle.join();
            let _ = writer_handle.join();
            buf
        }
        Ok(Err(())) => {
            let _ = reader_handle.join();
            let _ = writer_handle.join();
            return Err(if overflow.load(Ordering::Acquire) {
                OcrProviderError::InvalidOutput
            } else {
                OcrProviderError::Failed
            });
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            terminate_child_group(&mut child);
            if rx.recv_timeout(Duration::from_millis(50)).is_ok() {
                let _ = reader_handle.join();
                let _ = writer_handle.join();
            }
            return Err(OcrProviderError::Timeout);
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let _ = reader_handle.join();
            let _ = writer_handle.join();
            return Err(OcrProviderError::Failed);
        }
    };

    if !status.success() {
        return Err(OcrProviderError::Failed);
    }

    parse_ocr_stdout(&raw_stdout)
}

fn terminate_child_group(child: &mut Child) {
    if let Ok(pgid) = libc::pid_t::try_from(child.id())
        && pgid > 0
    {
        // SAFETY: `pgid` is a positive child pid placed in its own process group by `setpgid(0, 0)`.
        unsafe {
            libc::kill(-pgid, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn parse_ocr_stdout(raw: &[u8]) -> Result<ImportedOcr, OcrProviderError> {
    if raw.is_empty() || raw.len() > MAX_OCR_STDOUT_BYTES {
        return Err(OcrProviderError::InvalidOutput);
    }
    let text = std::str::from_utf8(raw).map_err(|_| OcrProviderError::InvalidOutput)?;
    let trimmed = text.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() || trimmed.contains('\n') {
        return Err(OcrProviderError::InvalidOutput);
    }
    let ocr: ImportedOcr =
        serde_json::from_str(trimmed).map_err(|_| OcrProviderError::InvalidOutput)?;
    if ocr.v != 1 {
        return Err(OcrProviderError::InvalidOutput);
    }
    Ok(ocr)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_private_dir(tag: &str) -> PathBuf {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = fs::canonicalize(std::env::temp_dir()).unwrap();
        let dir = base.join(format!(
            "fatfish-ocr-provider-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        dir
    }

    fn write_script(path: &Path, body: &str, mode: u32) {
        fs::write(path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn validates_executable_permissions_symlinks_parent_and_paths() {
        let dir = temp_private_dir("validate");
        let bin = dir.join("ocr-helper");
        write_script(&bin, "#!/bin/sh\nexit 0\n", 0o700);
        assert!(validate_provider_executable(&bin));

        // Non-executable file rejected.
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(!validate_provider_executable(&bin));

        // Group-writable and world-writable executable rejected.
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o720)).unwrap();
        assert!(!validate_provider_executable(&bin));
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o702)).unwrap();
        assert!(!validate_provider_executable(&bin));
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(validate_provider_executable(&bin));

        // Symlinked executable rejected.
        let link = dir.join("ocr-link");
        symlink(&bin, &link).unwrap();
        assert!(!validate_provider_executable(&link));

        // Symlinked parent directory rejected.
        let link_dir = dir.join("dir-link");
        symlink(&dir, &link_dir).unwrap();
        assert!(!validate_provider_executable(&link_dir.join("ocr-helper")));

        // Group-writable parent directory rejected.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o770)).unwrap();
        assert!(!validate_provider_executable(&bin));
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(validate_provider_executable(&bin));

        // Relative paths and parent traversal rejected.
        assert!(!validate_provider_executable(Path::new("relative/ocr")));
        assert!(!validate_provider_executable(&dir.join("../ocr-helper")));

        // Invalid override never falls back to other candidates.
        let override_res = resolve_ocr_provider_with(Some(link.as_os_str()), None, Some(&dir));
        assert_eq!(override_res, Err(OcrProviderError::Unavailable));
        assert_eq!(
            resolve_ocr_provider_with(Some(OsStr::new("")), None, Some(&dir)),
            Err(OcrProviderError::Unavailable)
        );
        assert_eq!(
            resolve_ocr_provider_with(Some(bin.as_os_str()), None, None),
            Ok(bin)
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_discovers_sibling_and_home_app_bundles_without_self_invocation() {
        let dir = temp_private_dir("bundle-discovery");
        let fake_cli = dir.join("fatfish");
        write_script(&fake_cli, "#!/bin/sh\nexit 0\n", 0o700);

        let bundle_macos = dir.join("fatfish.app/Contents/MacOS");
        fs::create_dir_all(&bundle_macos).unwrap();
        fs::set_permissions(&bundle_macos, fs::Permissions::from_mode(0o700)).unwrap();
        let app_bin = bundle_macos.join("fatfish");
        write_script(&app_bin, "#!/bin/sh\nexit 0\n", 0o700);

        // Discovers sibling fatfish.app bundle next to current_exe.
        assert_eq!(
            resolve_ocr_provider_with(None, Some(&fake_cli), Some(&dir)),
            Ok(app_bin.clone())
        );

        // Never selects itself if current_exe IS the app binary (skipping to fallback or Unavailable).
        let home = dir.join("home");
        let home_macos = home.join("Applications/fatfish.app/Contents/MacOS");
        fs::create_dir_all(&home_macos).unwrap();
        fs::set_permissions(&home_macos, fs::Permissions::from_mode(0o700)).unwrap();
        let home_bin = home_macos.join("fatfish");
        write_script(&home_bin, "#!/bin/sh\nexit 0\n", 0o700);

        let resolved = resolve_ocr_provider_with(None, Some(&app_bin), Some(&home));
        assert!(resolved.as_ref().is_ok_and(|p| p != &app_bin));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn runs_provider_with_scrubbed_env_bounded_stdout_and_hard_timeout() {
        let dir = temp_private_dir("run");

        // 1. Happy path: verifies `--ocr-stdin`, scrubbed env, cwd `/`, and stdin bytes.
        let good = dir.join("good.sh");
        write_script(
            &good,
            concat!(
                "#!/bin/sh\n",
                "if [ \"$1\" != \"--ocr-stdin\" ]; then exit 10; fi\n",
                "if [ \"$(pwd)\" != \"/\" ]; then exit 11; fi\n",
                "if [ -n \"${FATFISH_HOME:-}\" ] || [ -n \"${HOME:-}\" ]; then exit 12; fi\n",
                "cat >/dev/null\n",
                "printf '{\"v\":1,\"engine\":\"vn-text/3\",\"status\":\"ok\",\"lines\":[{\"t\":\"Hello OCR\",\"c\":0.98}]}\\n'\n",
            ),
            0o700,
        );
        let ocr = run_ocr_with_provider(&good, b"\x89PNG\r\n\x1a\n", DEFAULT_OCR_TIMEOUT).unwrap();
        assert_eq!(ocr.v, 1);
        assert_eq!(ocr.engine, "vn-text/3");
        assert_eq!(ocr.status, "ok");
        assert_eq!(ocr.lines.len(), 1);
        assert_eq!(ocr.lines[0].t, "Hello OCR");

        // 2. Oversized stdout (> 128 KiB) rejected cleanly.
        let loud = dir.join("loud.sh");
        write_script(
            &loud,
            "#!/bin/sh\ndd if=/dev/zero bs=1024 count=200 2>/dev/null | tr '\\0' 'a'\n",
            0o700,
        );
        assert_eq!(
            run_ocr_with_provider(&loud, b"x", DEFAULT_OCR_TIMEOUT).unwrap_err(),
            OcrProviderError::InvalidOutput
        );

        // 3. Multi-line output rejected cleanly.
        let multi = dir.join("multi.sh");
        write_script(
            &multi,
            "#!/bin/sh\nprintf '{\"v\":1,\"status\":\"ok\",\"lines\":[]}\\nextra\\n'\n",
            0o700,
        );
        assert_eq!(
            run_ocr_with_provider(&multi, b"x", DEFAULT_OCR_TIMEOUT).unwrap_err(),
            OcrProviderError::InvalidOutput
        );

        // 4. Timeout kills child and returns Timeout.
        let slow = dir.join("slow.sh");
        write_script(&slow, "#!/bin/sh\nsleep 10\n", 0o700);
        let t0 = Instant::now();
        assert_eq!(
            run_ocr_with_provider(&slow, b"x", Duration::from_millis(150)).unwrap_err(),
            OcrProviderError::Timeout
        );
        assert!(t0.elapsed() < Duration::from_secs(3));

        let _ = fs::remove_dir_all(&dir);
    }
}
