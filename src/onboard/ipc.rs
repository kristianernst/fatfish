//! Zero-network `0600` Unix domain socket turn bridge (`fatfish onboard turn`).
//!
//! Enforces:
//! - `0700` euid-owned non-symlink runtime directory
//! - `0600` socket file permissions
//! - Peer UID credential verification (`getpeereid` on macOS, `SO_PEERCRED` on Linux)
//! - Read/write deadlines (anti-slow-loris) and 64 KiB `Zeroizing` message buffers
//! - Fail-closed `looks_secret` screening before persisting turns into `hot.db`.

use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use super::hot::HotStore;
use super::{
    contains_secret_anywhere, ensure_private_dir, now_wall_ms, validate_session_uuid,
    verify_private_dir,
};

pub const MAX_TURN_BYTES: usize = 64 * 1024;
pub const IO_DEADLINE: Duration = Duration::from_secs(5);
const MAX_UNIX_PATH_BYTES: usize = 96;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TurnRequest {
    pub role: String,
    pub text: String,
}

impl Drop for TurnRequest {
    fn drop(&mut self) {
        self.role.zeroize();
        self.text.zeroize();
    }
}

static UMASK_LOCK: Mutex<()> = Mutex::new(());

struct UmaskGuard {
    prev: libc::mode_t,
}

impl UmaskGuard {
    fn restrict_private() -> Self {
        // SAFETY: `umask` is a standard POSIX syscall with no memory-safety preconditions;
        // callers hold `UMASK_LOCK` to serialize process-wide umask changes.
        let prev = unsafe { libc::umask(0o077) };
        Self { prev }
    }
}

impl Drop for UmaskGuard {
    fn drop(&mut self) {
        // SAFETY: Restoring previously returned umask value while holding `UMASK_LOCK`.
        unsafe {
            libc::umask(self.prev);
        }
    }
}

fn read_line_with_deadline(
    stream: &mut UnixStream,
    out: &mut Zeroizing<Vec<u8>>,
    max_bytes: usize,
    deadline: Instant,
) -> Result<(), String> {
    out.clear();
    let mut chunk = Zeroizing::new([0u8; 1024]);
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err("ipc_read_timeout".into());
        };
        if remaining.is_zero() {
            return Err("ipc_read_timeout".into());
        }
        stream
            .set_read_timeout(Some(remaining))
            .map_err(|_| "ipc_timeout_failed")?;
        match stream.read(&mut chunk[..]) {
            Ok(0) => break,
            Ok(n) => {
                let slice = &chunk[..n];
                if let Some(pos) = slice.iter().position(|&b| b == b'\n') {
                    if out.len().saturating_add(pos + 1) > max_bytes {
                        return Err("ipc_message_too_large".into());
                    }
                    out.extend_from_slice(&slice[..=pos]);
                    break;
                }
                if out.len().saturating_add(n) > max_bytes {
                    return Err("ipc_message_too_large".into());
                }
                out.extend_from_slice(slice);
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return Err("ipc_read_timeout".into());
            }
            Err(_) => return Err("ipc_read_failed".into()),
        }
    }
    if out.is_empty() {
        return Err("ipc_empty_read".into());
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TurnResponse {
    pub ok: bool,
    pub seq: Option<i64>,
    pub code: Option<String>,
}

/// Resolves a short, private `0700`-hosted socket path for `session_uuid` that fits safely
/// inside the POSIX `sun_path` limit (104 bytes on macOS / 108 on Linux).
pub fn socket_path(onboard_root: &Path, session_uuid: &str) -> Result<PathBuf, String> {
    validate_session_uuid(session_uuid)?;
    let short_id = &session_uuid[..13]; // e.g. "12345678-1234"
    let root = ensure_private_dir(onboard_root)?;
    let run_dir = ensure_private_dir(&root.join("u"))?;
    let candidate = run_dir.join(format!("{short_id}.sock"));
    if candidate.as_os_str().as_encoded_bytes().len() <= MAX_UNIX_PATH_BYTES {
        return Ok(candidate);
    }
    // Deep temp paths (e.g. macOS TMPDIR + long test worktree) fall back to a per-UID 0700 dir.
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    let fallback_dir = ensure_private_dir(&std::env::temp_dir().join(format!("ff-u-{euid}")))?;
    let fallback = fallback_dir.join(format!("{short_id}.sock"));
    if fallback.as_os_str().as_encoded_bytes().len() > MAX_UNIX_PATH_BYTES {
        return Err("ipc_socket_path_too_long".into());
    }
    Ok(fallback)
}

/// Verifies the connected peer process runs as our exact effective UID (`geteuid()`).
pub fn verify_peer_uid(stream: &UnixStream) -> Result<u32, String> {
    let fd = stream.as_raw_fd();
    // SAFETY: geteuid has no preconditions and cannot fail.
    let expected = unsafe { libc::geteuid() };

    #[cfg(target_os = "macos")]
    {
        let mut peer_uid: libc::uid_t = u32::MAX;
        let mut peer_gid: libc::gid_t = u32::MAX;
        // SAFETY: `fd` is a live Unix domain socket descriptor; output pointers are valid.
        let rc = unsafe { libc::getpeereid(fd, &mut peer_uid, &mut peer_gid) };
        if rc != 0 {
            return Err("ipc_peer_cred_failed".into());
        }
        if peer_uid != expected {
            return Err("ipc_peer_uid_mismatch".into());
        }
        Ok(peer_uid)
    }

    #[cfg(target_os = "linux")]
    {
        let mut cred = libc::ucred {
            pid: 0,
            uid: u32::MAX,
            gid: u32::MAX,
        };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: `fd` is a live Unix domain socket; `cred` and `len` match SO_PEERCRED.
        let rc = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast(),
                &mut len,
            )
        };
        if rc != 0 || len as usize != std::mem::size_of::<libc::ucred>() {
            return Err("ipc_peer_cred_failed".into());
        }
        if cred.uid != expected {
            return Err("ipc_peer_uid_mismatch".into());
        }
        Ok(cred.uid)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (fd, expected);
        Err("ipc_peer_cred_unsupported".into())
    }
}

/// Binds a `0600` Unix domain socket listener inside a verified `0700` directory.
pub fn bind_turn_listener(
    onboard_root: &Path,
    session_uuid: &str,
) -> Result<(UnixListener, PathBuf), String> {
    let path = socket_path(onboard_root, session_uuid)?;
    let dir = path.parent().ok_or("invalid_socket_dir")?;
    verify_private_dir(dir)?;

    if let Ok(meta) = fs::symlink_metadata(&path) {
        if meta.file_type().is_socket() {
            // Probe first so we never unlink/hijack a live listener's socket.
            match UnixStream::connect(&path) {
                Ok(_) => return Err("ipc_already_listening".into()),
                Err(e)
                    if matches!(e.kind(), ErrorKind::ConnectionRefused | ErrorKind::NotFound) =>
                {
                    let _ = fs::remove_file(&path);
                }
                Err(_) => return Err("ipc_socket_path_occupied".into()),
            }
        } else {
            return Err("ipc_socket_path_occupied".into());
        }
    }

    let listener = {
        let _lock = UMASK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _guard = UmaskGuard::restrict_private();
        let l = UnixListener::bind(&path).map_err(|_| "ipc_bind_failed")?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            .map_err(|_| "ipc_chmod_failed")?;
        l
    };
    Ok((listener, path))
}

/// Serves one or more turn exchanges on `listener`, persisting valid turns to `store`.
/// Returns once `max_turns` have been handled or `timeout` elapses.
pub fn serve_turns(
    listener: &UnixListener,
    sock_path: &Path,
    store: &HotStore,
    max_turns: usize,
    timeout: Duration,
) -> Result<Vec<TurnRequest>, String> {
    listener
        .set_nonblocking(true)
        .map_err(|_| "ipc_nonblocking_failed")?;
    let deadline = Instant::now() + timeout;
    let mut handled = Vec::new();

    while handled.len() < max_turns && Instant::now() < deadline {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let conn_deadline = (Instant::now() + IO_DEADLINE).min(deadline);
                let _ = stream.set_write_timeout(Some(
                    conn_deadline.saturating_duration_since(Instant::now()),
                ));
                let resp = match handle_turn_connection(&mut stream, store, conn_deadline) {
                    Ok((req, seq)) => {
                        handled.push(req);
                        TurnResponse {
                            ok: true,
                            seq: Some(seq),
                            code: None,
                        }
                    }
                    Err(code) => TurnResponse {
                        ok: false,
                        seq: None,
                        code: Some(code),
                    },
                };
                if let Ok(line) = serde_json::to_string(&resp) {
                    let _ = stream.write_all(line.as_bytes());
                    let _ = stream.write_all(b"\n");
                    let _ = stream.flush();
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => break,
        }
    }
    let _ = fs::remove_file(sock_path);
    Ok(handled)
}

fn handle_turn_connection(
    stream: &mut UnixStream,
    store: &HotStore,
    deadline: Instant,
) -> Result<(TurnRequest, i64), String> {
    verify_peer_uid(stream)?;
    let mut raw = Zeroizing::new(Vec::new());
    read_line_with_deadline(stream, &mut raw, MAX_TURN_BYTES, deadline)?;
    let req: TurnRequest = serde_json::from_slice(&raw).map_err(|_| "ipc_invalid_json")?;
    if !matches!(req.role.as_str(), "agent" | "human") {
        return Err("ipc_invalid_role".into());
    }
    let text = req.text.trim();
    if text.is_empty() {
        return Err("ipc_empty_text".into());
    }
    if contains_secret_anywhere(&[text]) {
        return Err("secret_detected".into());
    }
    let seq = store.insert_turn(now_wall_ms(), &req.role, text)?;
    Ok((req, seq))
}

/// Sends a single turn over the `0600` UDS bridge, verifying peer UID before writing.
pub fn send_turn(
    onboard_root: &Path,
    session_uuid: &str,
    role: &str,
    text: &str,
) -> Result<TurnResponse, String> {
    if !matches!(role, "agent" | "human") {
        return Err("ipc_invalid_role".into());
    }
    if text.trim().is_empty() {
        return Err("ipc_empty_text".into());
    }
    if contains_secret_anywhere(&[text]) {
        return Err("secret_detected".into());
    }
    let path = socket_path(onboard_root, session_uuid)?;
    let meta = fs::symlink_metadata(&path).map_err(|_| "ipc_socket_missing")?;
    if !meta.file_type().is_socket() {
        return Err("ipc_not_a_socket".into());
    }
    if meta.permissions().mode() & 0o077 != 0 {
        return Err("ipc_socket_permissions_too_open".into());
    }
    let mut stream = UnixStream::connect(&path).map_err(|_| "ipc_connect_failed")?;
    stream
        .set_read_timeout(Some(IO_DEADLINE))
        .map_err(|_| "ipc_timeout_failed")?;
    stream
        .set_write_timeout(Some(IO_DEADLINE))
        .map_err(|_| "ipc_timeout_failed")?;
    verify_peer_uid(&stream)?;

    let payload = Zeroizing::new(
        serde_json::to_vec(&TurnRequest {
            role: role.to_owned(),
            text: text.to_owned(),
        })
        .map_err(|_| "ipc_encode_failed")?,
    );
    if payload.len() >= MAX_TURN_BYTES {
        return Err("ipc_message_too_large".into());
    }
    stream
        .write_all(&payload)
        .and_then(|()| stream.write_all(b"\n"))
        .and_then(|()| stream.flush())
        .map_err(|_| "ipc_write_failed")?;

    let mut reply = Zeroizing::new(Vec::new());
    let reply_deadline = Instant::now() + IO_DEADLINE;
    read_line_with_deadline(&mut stream, &mut reply, MAX_TURN_BYTES, reply_deadline)?;
    let resp: TurnResponse = serde_json::from_slice(&reply).map_err(|_| "ipc_invalid_response")?;
    Ok(resp)
}
