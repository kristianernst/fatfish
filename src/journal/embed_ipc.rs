//! Keyless, idle-exiting Unix-domain IPC for `fatfish embed --worker`.
//!
//! Privilege separation: this module owns ZERO journal keys and ZERO SQLite
//! handles. The worker verifies pinned model/runtime hashes once at startup,
//! binds an owner-only `0600` Unix domain socket inside a `0700` runtime dir,
//! authenticates every caller's UID via `LOCAL_PEERCRED` / `SO_PEERCRED`,
//! serves batched `[B, seq]` (`B = 1..=16`) embedding requests, and exits via
//! `_exit(0)` after its idle TTL (default 90s) so 100% of ORT RSS returns to
//! the OS immediately.

use std::path::Path;
use std::process::Command;

use super::install::RUNTIME_TELEMETRY_OFF;

pub const DEFAULT_IDLE_SECS: u64 = 90;

/// Builds the detached keyless `fatfish embed --worker` command with ONNX Runtime
/// telemetry forced off and optional `--home` isolation.
pub fn worker_command(exe: &Path, home: Option<&Path>) -> Command {
    let mut child = Command::new(exe);
    child.args(["embed", "--worker"]);
    if let Some(home) = home {
        child.arg("--home").arg(home);
    }
    child.env(RUNTIME_TELEMETRY_OFF.0, RUNTIME_TELEMETRY_OFF.1);
    child
}

#[cfg(feature = "embed-ort")]
pub use ipc::{connect_or_start_for_model, embed_worker_ready, run_worker};
#[cfg(all(feature = "embed-ort", test))]
pub use ipc::{serve, socket_paths};

#[cfg(not(feature = "embed-ort"))]
pub fn embed_worker_ready(_model_dir: &Path) -> bool {
    false
}

#[cfg(not(feature = "embed-ort"))]
pub fn run_worker(_base_dir: &Path, _idle_secs: u64) -> Result<(), String> {
    Err("embedding runtime unavailable on this build".into())
}

#[cfg(feature = "embed-ort")]
mod ipc {
    use std::fs::{self, DirBuilder, File, OpenOptions};
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use sha2::{Digest, Sha256};
    use zeroize::Zeroizing;

    use super::super::hybrid::{DIM, Encoder, MODEL_ID};
    use super::super::install;
    use super::worker_command;

    pub const MAX_BATCH: usize = 16;
    const MAX_ITEM_BYTES: usize = 512 * 1024;
    const MAX_BATCH_BYTES: usize = 4 * 1024 * 1024;
    const REQUEST_DEADLINE: Duration = Duration::from_secs(10);
    const WORKER_START_TIMEOUT: Duration = Duration::from_secs(8);
    const WORKER_POLL_INTERVAL: Duration = Duration::from_millis(20);
    pub(super) const MAGIC: [u8; 4] = *b"FFE1";
    pub(super) const KIND_DOCUMENT: u8 = 0;
    const KIND_QUERY: u8 = 1;
    const KIND_PING: u8 = 2;
    const STATUS_OK: u8 = 0;
    pub(super) const STATUS_ERR: u8 = 1;
    /// Conservative cap under macOS `sun_path` (104 bytes) and Linux (108 bytes).
    const MAX_SUN_PATH: usize = 100;

    /// Resolves the owner-only `0700` runtime directory and socket path for a
    /// fatfish base folder (the parent of `agents.key` / `models/`).
    ///
    /// Falls back to a per-UID `/tmp/ff-emb-<uid>/<hash>.sock` when the home path
    /// exceeds `sun_path` limits (common under long macOS `TMPDIR` test paths).
    pub fn socket_paths(base_dir: &Path) -> Result<(PathBuf, PathBuf), String> {
        let run_dir = base_dir.join("run");
        let direct = run_dir.join("embed.sock");
        if direct.as_os_str().as_encoded_bytes().len() <= MAX_SUN_PATH {
            return Ok((run_dir, direct));
        }
        let canonical = fs::canonicalize(base_dir).unwrap_or_else(|_| base_dir.to_path_buf());
        let digest = Sha256::digest(canonical.as_os_str().as_encoded_bytes());
        let mut tag = String::with_capacity(16);
        for b in &digest[..8] {
            tag.push_str(&format!("{b:02x}"));
        }
        // SAFETY: geteuid has no preconditions and always succeeds.
        let uid = unsafe { libc::geteuid() };
        let tmp_dir = PathBuf::from(format!("/tmp/ff-emb-{uid}"));
        let sock = tmp_dir.join(format!("{tag}.sock"));
        Ok((tmp_dir, sock))
    }

    /// Derives the worker socket path from a `model_dir` (`<base>/models/embeddinggemma-2`).
    fn base_from_model_dir(model_dir: &Path) -> Option<PathBuf> {
        model_dir.parent()?.parent().map(Path::to_path_buf)
    }

    /// Read-only verification that `dir` is a real directory (not a symlink),
    /// owned by our euid, with mode `0700` (no group/other bits).
    fn check_private_dir(dir: &Path) -> Result<(), String> {
        let meta = fs::symlink_metadata(dir).map_err(|_| "embed_ipc_dir_invalid")?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err("embed_ipc_dir_invalid".into());
        }
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        if meta.uid() != uid || (meta.mode() & 0o077) != 0 {
            return Err("embed_ipc_dir_permissions".into());
        }
        Ok(())
    }

    /// Ensures `dir` exists as a real `0700` directory owned by our euid.
    /// Uses non-recursive create and ALWAYS re-stats via `symlink_metadata` afterward
    /// so a `/tmp` symlink or pre-existing squatting dir can never bypass verification.
    pub(super) fn ensure_private_dir(dir: &Path) -> Result<(), String> {
        match DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err("embed_ipc_dir_create_failed".into()),
        }
        check_private_dir(dir)
    }

    fn verify_socket_file(sock: &Path) -> Result<(), String> {
        let meta = fs::symlink_metadata(sock).map_err(|_| "embed_ipc_socket_missing")?;
        if meta.file_type().is_symlink() {
            return Err("embed_ipc_socket_symlink".into());
        }
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        if meta.uid() != uid || (meta.mode() & 0o077) != 0 {
            return Err("embed_ipc_socket_permissions".into());
        }
        Ok(())
    }

    /// Verifies the connected peer belongs to our own effective UID using
    /// `LOCAL_PEERCRED` on macOS and `SO_PEERCRED` on Linux.
    fn verify_peer_uid(stream: &UnixStream) -> bool {
        // SAFETY: geteuid has no preconditions.
        let my_uid = unsafe { libc::geteuid() };
        let fd = stream.as_raw_fd();

        #[cfg(target_os = "macos")]
        {
            // SAFETY: libc::xucred is a plain C struct of integers where all-zero is valid.
            let mut cred: libc::xucred = unsafe { std::mem::zeroed() };
            let mut len = std::mem::size_of::<libc::xucred>() as libc::socklen_t;
            // SOL_LOCAL is 0 on macOS/Darwin; LOCAL_PEERCRED fills xucred.
            // SAFETY: fd is an open Unix stream and cred/len match LOCAL_PEERCRED.
            let rc = unsafe {
                libc::getsockopt(
                    fd,
                    0,
                    libc::LOCAL_PEERCRED,
                    (&raw mut cred).cast(),
                    &raw mut len,
                )
            };
            rc == 0
                && len as usize == std::mem::size_of::<libc::xucred>()
                && cred.cr_version == libc::XUCRED_VERSION
                && cred.cr_uid == my_uid
        }

        #[cfg(target_os = "linux")]
        {
            let mut cred = libc::ucred {
                pid: 0,
                uid: u32::MAX,
                gid: u32::MAX,
            };
            let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
            // SAFETY: fd is an open Unix stream and cred/len match SO_PEERCRED.
            let rc = unsafe {
                libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_PEERCRED,
                    (&raw mut cred).cast(),
                    &raw mut len,
                )
            };
            rc == 0 && len as usize == std::mem::size_of::<libc::ucred>() && cred.uid == my_uid
        }

        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = (fd, my_uid);
            false
        }
    }

    /// Acquires an exclusive non-blocking flock for one worker per runtime dir.
    fn acquire_worker_lock(run_dir: &Path, sock_name: &str) -> Result<File, String> {
        let lock_path = run_dir.join(format!("{sock_name}.lock"));
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&lock_path)
            .map_err(|_| "embed_worker_lock_failed")?;
        // SAFETY: valid open fd; lock lives until File drops.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err("embed_worker_already_running".into());
        }
        Ok(lock)
    }

    /// Runs the keyless embedding worker server on `sock_path` inside `run_dir`.
    ///
    /// Serves batched `[1..=16]` document/query requests until `idle_ttl` elapses
    /// with no traffic. When `hard_exit` is true (CLI worker), unlinks the socket
    /// and calls `_exit(0)` so 100% of ONNX Runtime RSS returns to the OS.
    #[cfg(test)]
    pub fn serve(
        run_dir: &Path,
        sock_path: &Path,
        encoder: Arc<dyn Encoder>,
        idle_ttl: Duration,
        hard_exit: bool,
    ) -> Result<(), String> {
        ensure_private_dir(run_dir)?;
        let sock_name = sock_path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("embed_ipc_socket_invalid")?;
        let lock = acquire_worker_lock(run_dir, sock_name)?;
        serve_with_lock(sock_path, lock, encoder, idle_ttl, hard_exit)
    }

    #[derive(Debug, Eq, PartialEq)]
    pub(super) enum AcceptAction {
        Continue,
        Backoff,
        Break,
    }

    pub(super) fn classify_accept_error(err: &std::io::Error) -> AcceptAction {
        if matches!(
            err.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
        ) {
            return AcceptAction::Continue;
        }
        match err.raw_os_error() {
            Some(libc::EBADF | libc::EINVAL | libc::ENOTSOCK | libc::EOPNOTSUPP | libc::EFAULT) => {
                AcceptAction::Break
            }
            _ => AcceptAction::Backoff,
        }
    }

    fn serve_with_lock(
        sock_path: &Path,
        _lock: File,
        encoder: Arc<dyn Encoder>,
        idle_ttl: Duration,
        hard_exit: bool,
    ) -> Result<(), String> {
        // Under the exclusive worker lock, any existing socket file is stale.
        if let Ok(meta) = fs::symlink_metadata(sock_path) {
            if meta.file_type().is_symlink() {
                return Err("embed_ipc_socket_symlink".into());
            }
            let _ = fs::remove_file(sock_path);
        }

        let listener = UnixListener::bind(sock_path).map_err(|_| "embed_ipc_bind_failed")?;
        fs::set_permissions(sock_path, fs::Permissions::from_mode(0o600))
            .map_err(|_| "embed_ipc_chmod_failed")?;
        listener
            .set_nonblocking(true)
            .map_err(|_| "embed_ipc_nonblock_failed")?;

        let mut last_active = Instant::now();
        let mut accept_backoff = Duration::from_millis(10);
        loop {
            let elapsed = last_active.elapsed();
            if elapsed >= idle_ttl {
                break;
            }
            let remaining = idle_ttl - elapsed;
            let timeout_ms = remaining.as_millis().min(i32::MAX as u128).max(1) as libc::c_int;
            let mut pfd = libc::pollfd {
                fd: listener.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: pfd points to a single valid pollfd struct for this call.
            let ready = unsafe { libc::poll(&raw mut pfd, 1, timeout_ms) };
            if ready < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if ready == 0 {
                if last_active.elapsed() >= idle_ttl {
                    break;
                }
                continue;
            }
            if (pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
                break;
            }
            match listener.accept() {
                Ok((stream, _)) => {
                    accept_backoff = Duration::from_millis(10);
                    if !verify_peer_uid(&stream) {
                        continue;
                    }
                    let _ = handle_connection(stream, encoder.as_ref());
                    last_active = Instant::now();
                }
                Err(err) => match classify_accept_error(&err) {
                    AcceptAction::Continue => continue,
                    AcceptAction::Break => break,
                    AcceptAction::Backoff => {
                        let Some(left) = idle_ttl.checked_sub(last_active.elapsed()) else {
                            break;
                        };
                        if left.is_zero() {
                            break;
                        }
                        std::thread::sleep(accept_backoff.min(left));
                        accept_backoff = (accept_backoff * 2).min(Duration::from_millis(200));
                    }
                },
            }
        }

        let _ = fs::remove_file(sock_path);
        if hard_exit {
            // SAFETY: socket already unlinked; `_exit(0)` returns 100% of ORT arena RSS
            // to the OS immediately without running hanging C++ teardown handlers.
            unsafe { libc::_exit(0) };
        }
        Ok(())
    }

    fn read_exact_deadline(
        stream: &mut UnixStream,
        mut buf: &mut [u8],
        deadline: Instant,
    ) -> Result<(), String> {
        while !buf.is_empty() {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return Err("embed_ipc_timeout".into());
            };
            if remaining.is_zero() {
                return Err("embed_ipc_timeout".into());
            }
            stream
                .set_read_timeout(Some(remaining))
                .map_err(|_| "embed_ipc_timeout_failed")?;
            match stream.read(buf) {
                Ok(0) => return Err("embed_ipc_eof".into()),
                Ok(n) => buf = &mut buf[n..],
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Err("embed_ipc_read_failed".into()),
            }
        }
        Ok(())
    }

    fn handle_connection(mut stream: UnixStream, encoder: &dyn Encoder) -> Result<(), String> {
        let deadline = Instant::now() + REQUEST_DEADLINE;
        stream
            .set_nonblocking(false)
            .map_err(|_| "embed_ipc_nonblock_failed")?;
        stream
            .set_read_timeout(Some(REQUEST_DEADLINE))
            .map_err(|_| "embed_ipc_timeout_failed")?;
        stream
            .set_write_timeout(Some(REQUEST_DEADLINE))
            .map_err(|_| "embed_ipc_timeout_failed")?;

        let mut hdr = [0u8; 6];
        read_exact_deadline(&mut stream, &mut hdr, deadline)
            .map_err(|_| "embed_ipc_read_header")?;
        if hdr[..4] != MAGIC {
            let _ = write_error(&mut stream);
            return Err("embed_ipc_bad_magic".into());
        }
        let kind = hdr[4];
        let count = usize::from(hdr[5]);
        if kind == KIND_PING && count == 0 {
            let resp = [MAGIC[0], MAGIC[1], MAGIC[2], MAGIC[3], STATUS_OK, 0];
            stream
                .write_all(&resp)
                .map_err(|_| "embed_ipc_write_failed")?;
            return Ok(());
        }
        if (kind != KIND_DOCUMENT && kind != KIND_QUERY) || count == 0 || count > MAX_BATCH {
            let _ = write_error(&mut stream);
            return Err("embed_ipc_bad_request".into());
        }

        let mut texts: Vec<Zeroizing<String>> = Vec::with_capacity(count);
        let mut total_bytes = 0usize;
        for _ in 0..count {
            let mut len_buf = [0u8; 4];
            read_exact_deadline(&mut stream, &mut len_buf, deadline)
                .map_err(|_| "embed_ipc_read_len")?;
            let len = u32::from_le_bytes(len_buf) as usize;
            total_bytes = total_bytes.saturating_add(len);
            if len == 0 || len > MAX_ITEM_BYTES || total_bytes > MAX_BATCH_BYTES {
                let _ = write_error(&mut stream);
                return Err("embed_ipc_item_size".into());
            }
            let mut buf = Zeroizing::new(vec![0u8; len]);
            read_exact_deadline(&mut stream, &mut buf, deadline)
                .map_err(|_| "embed_ipc_read_body")?;
            let raw = std::mem::take(&mut *buf);
            let text = Zeroizing::new(String::from_utf8(raw).map_err(|_| "embed_ipc_utf8")?);
            texts.push(text);
        }

        let refs: Vec<&str> = texts.iter().map(|s| s.as_str()).collect();
        let encoded = match kind {
            KIND_DOCUMENT => encoder.embed_documents(&refs),
            KIND_QUERY => refs
                .iter()
                .map(|q| encoder.embed_query(q))
                .collect::<Result<Vec<_>, _>>(),
            _ => Err("embed_ipc_bad_kind".into()),
        };
        let Ok(vecs) = encoded else {
            let _ = write_error(&mut stream);
            return Err("embed_ipc_encode_failed".into());
        };
        if vecs.len() != count || vecs.iter().any(|v| v.len() != DIM) {
            let _ = write_error(&mut stream);
            return Err("embed_ipc_dim_mismatch".into());
        }

        let mut out = Vec::with_capacity(6 + count * DIM * 4);
        out.extend_from_slice(&MAGIC);
        out.push(STATUS_OK);
        out.push(count as u8);
        for vec in &vecs {
            for &v in vec {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        stream
            .write_all(&out)
            .map_err(|_| "embed_ipc_write_failed")?;
        Ok(())
    }

    fn write_error(stream: &mut UnixStream) -> std::io::Result<()> {
        stream.write_all(&[MAGIC[0], MAGIC[1], MAGIC[2], MAGIC[3], STATUS_ERR, 0])
    }

    /// Client talking to a live keyless `embed --worker` over its `0600` Unix socket.
    pub struct Client {
        sock_path: PathBuf,
        model_id: String,
    }

    impl Client {
        pub fn connect(sock_path: PathBuf) -> Result<Self, String> {
            let parent = sock_path.parent().ok_or("embed_ipc_socket_invalid")?;
            check_private_dir(parent)?;
            verify_socket_file(&sock_path)?;
            let client = Self {
                sock_path,
                model_id: MODEL_ID.to_owned(),
            };
            client.ping()?;
            Ok(client)
        }

        pub fn ping(&self) -> Result<(), String> {
            let mut stream = self.open_stream()?;
            let req = [MAGIC[0], MAGIC[1], MAGIC[2], MAGIC[3], KIND_PING, 0];
            stream
                .write_all(&req)
                .map_err(|_| "embed_ipc_write_failed")?;
            let mut resp = [0u8; 6];
            stream
                .read_exact(&mut resp)
                .map_err(|_| "embed_ipc_read_failed")?;
            if resp[..4] == MAGIC && resp[4] == STATUS_OK && resp[5] == 0 {
                Ok(())
            } else {
                Err("embed_ipc_ping_failed".into())
            }
        }

        fn open_stream(&self) -> Result<UnixStream, String> {
            let parent = self.sock_path.parent().ok_or("embed_ipc_socket_invalid")?;
            check_private_dir(parent)?;
            verify_socket_file(&self.sock_path)?;
            let stream =
                UnixStream::connect(&self.sock_path).map_err(|_| "embed_ipc_connect_failed")?;
            if !verify_peer_uid(&stream) {
                return Err("embed_ipc_peer_uid_mismatch".into());
            }
            let timeout = Some(Duration::from_secs(30));
            stream
                .set_read_timeout(timeout)
                .map_err(|_| "embed_ipc_timeout_failed")?;
            stream
                .set_write_timeout(timeout)
                .map_err(|_| "embed_ipc_timeout_failed")?;
            Ok(stream)
        }

        fn request_batch(&self, kind: u8, texts: &[&str]) -> Result<Vec<Vec<f32>>, String> {
            if texts.is_empty() {
                return Ok(Vec::new());
            }
            let mut results = Vec::with_capacity(texts.len());
            for chunk in texts.chunks(MAX_BATCH) {
                let mut stream = self.open_stream()?;
                let mut buf = Zeroizing::new(Vec::new());
                buf.extend_from_slice(&MAGIC);
                buf.push(kind);
                buf.push(chunk.len() as u8);
                let mut total_bytes = 0usize;
                for &text in chunk {
                    let bytes = text.as_bytes();
                    total_bytes = total_bytes.saturating_add(bytes.len());
                    if bytes.is_empty()
                        || bytes.len() > MAX_ITEM_BYTES
                        || total_bytes > MAX_BATCH_BYTES
                    {
                        return Err("embed_ipc_item_size".into());
                    }
                    buf.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                    buf.extend_from_slice(bytes);
                }
                stream
                    .write_all(&buf)
                    .map_err(|_| "embed_ipc_write_failed")?;

                let mut hdr = [0u8; 6];
                stream
                    .read_exact(&mut hdr)
                    .map_err(|_| "embed_ipc_read_failed")?;
                if hdr[..4] != MAGIC || hdr[4] != STATUS_OK || usize::from(hdr[5]) != chunk.len() {
                    return Err("embed_ipc_worker_error".into());
                }
                let mut payload = vec![0u8; chunk.len() * DIM * 4];
                stream
                    .read_exact(&mut payload)
                    .map_err(|_| "embed_ipc_read_failed")?;
                for row in payload.chunks_exact(DIM * 4) {
                    let vec: Vec<f32> = row
                        .chunks_exact(4)
                        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                        .collect();
                    results.push(vec);
                }
            }
            Ok(results)
        }
    }

    impl Encoder for Client {
        fn model_id(&self) -> &str {
            &self.model_id
        }

        fn embed_document(&self, text: &str) -> Result<Vec<f32>, String> {
            let mut out = self.request_batch(KIND_DOCUMENT, &[text])?;
            out.pop().ok_or_else(|| "embed_ipc_empty".into())
        }

        fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
            let mut out = self.request_batch(KIND_QUERY, &[text])?;
            out.pop().ok_or_else(|| "embed_ipc_empty".into())
        }

        fn embed_documents(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, String> {
            self.request_batch(KIND_DOCUMENT, texts)
        }
    }

    pub(super) fn spawn_detached(mut cmd: Command) -> std::io::Result<Child> {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
    }

    fn reap_detached(mut child: Child) {
        let _ = std::thread::Builder::new()
            .name("ff-reap-worker".into())
            .spawn(move || {
                let _ = child.wait();
            });
    }

    fn runtime_file_present(model_dir: &Path) -> bool {
        if let Some(path) = std::env::var_os("FATFISH_ORT_LIB") {
            return Path::new(&path).is_file();
        }
        model_dir.parent().is_some_and(|models| {
            models
                .join("onnxruntime")
                .join(install::runtime_file())
                .is_file()
        })
    }

    /// Read-only check whether a live worker currently holds the exclusive worker flock.
    fn worker_lock_held(run_dir: &Path, sock_name: &str) -> bool {
        if check_private_dir(run_dir).is_err() {
            return false;
        }
        let lock_path = run_dir.join(format!("{sock_name}.lock"));
        let Ok(meta) = fs::symlink_metadata(&lock_path) else {
            return false;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            return false;
        }
        let Ok(lock) = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&lock_path)
        else {
            return false;
        };
        // SAFETY: valid open fd; a non-blocking shared flock fails with EWOULDBLOCK
        // iff a live worker holds LOCK_EX on this lockfile.
        let rc = unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) };
        if rc == 0 {
            // SAFETY: valid open fd locked by this call.
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_UN) };
            false
        } else {
            std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock
        }
    }

    /// True when a worker for `model_dir` is already answering or actively warming up under lock.
    pub fn embed_worker_ready(model_dir: &Path) -> bool {
        if try_connect_for_model(model_dir).is_some() {
            return true;
        }
        let Some(base) = base_from_model_dir(model_dir) else {
            return false;
        };
        let Ok((run_dir, sock_path)) = socket_paths(&base) else {
            return false;
        };
        let Some(sock_name) = sock_path.file_name().and_then(|s| s.to_str()) else {
            return false;
        };
        worker_lock_held(&run_dir, sock_name)
    }

    /// Fast path for readers/backfill: if a worker socket already exists for `model_dir`,
    /// connect and return a `Client`; otherwise return `None` without creating any socket.
    pub fn try_connect_for_model(model_dir: &Path) -> Option<Client> {
        let base = base_from_model_dir(model_dir)?;
        let (_, sock_path) = socket_paths(&base).ok()?;
        if fs::symlink_metadata(&sock_path).is_err() {
            return None;
        }
        Client::connect(sock_path).ok()
    }

    /// Connects to a live keyless `embed --worker` for `model_dir`, or starts one detached
    /// (isolated via `--home <base_dir>`) when the model and runtime files are installed and
    /// no worker socket answers yet.
    ///
    /// Returns `None` on any spawn, startup, permission, or timeout failure so callers fall
    /// back safely to in-process loading.
    pub fn connect_or_start_for_model(model_dir: &Path) -> Option<Client> {
        if let Some(client) = try_connect_for_model(model_dir) {
            return Some(client);
        }
        if !install::model_installed(model_dir) || !runtime_file_present(model_dir) {
            return None;
        }
        let exe = std::env::current_exe().ok()?;
        connect_or_start_with(model_dir, WORKER_START_TIMEOUT, |base_dir| {
            spawn_detached(worker_command(&exe, Some(base_dir)))
        })
    }

    pub(super) fn connect_or_start_with(
        model_dir: &Path,
        timeout: Duration,
        spawn: impl FnOnce(&Path) -> std::io::Result<Child>,
    ) -> Option<Client> {
        if let Some(client) = try_connect_for_model(model_dir) {
            return Some(client);
        }
        let base = base_from_model_dir(model_dir)?;
        let (run_dir, sock_path) = socket_paths(&base).ok()?;
        let sock_name = sock_path.file_name().and_then(|s| s.to_str())?;

        let mut child = if worker_lock_held(&run_dir, sock_name) {
            None
        } else {
            match spawn(&base) {
                Ok(child) => Some(child),
                Err(_) => return None,
            }
        };

        let deadline = Instant::now() + timeout;
        loop {
            if let Some(client) = try_connect_for_model(model_dir) {
                if let Some(child) = child.take() {
                    reap_detached(child);
                }
                return Some(client);
            }
            if let Some(c) = child.as_mut() {
                match c.try_wait() {
                    Ok(Some(status)) => {
                        child = None;
                        if !status.success() {
                            return None;
                        }
                    }
                    Ok(None) => {}
                    Err(_) => {
                        if let Some(child) = child.take() {
                            reap_detached(child);
                        }
                        return None;
                    }
                }
            } else if !worker_lock_held(&run_dir, sock_name) {
                return try_connect_for_model(model_dir);
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                if let Some(child) = child.take() {
                    reap_detached(child);
                }
                return None;
            };
            std::thread::sleep(remaining.min(WORKER_POLL_INTERVAL));
        }
    }

    /// Runs the CLI keyless worker for a fatfish `base_dir` (owning zero keys and zero DBs).
    pub fn run_worker(base_dir: &Path, idle_secs: u64) -> Result<(), String> {
        // Enforce owner-only umask before creating directories, lockfiles, or the Unix socket.
        // SAFETY: dedicated worker process; umask has no preconditions.
        unsafe { libc::umask(0o077) };
        let (run_dir, sock_path) = socket_paths(base_dir)?;
        ensure_private_dir(&run_dir)?;
        let sock_name = sock_path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("embed_ipc_socket_invalid")?;
        // Acquire exclusive worker lock BEFORE hashing 346 MB of model files or allocating ORT RSS.
        let lock = acquire_worker_lock(&run_dir, sock_name)?;
        let model_dir = base_dir.join("models").join("embeddinggemma-2");
        let gemma = super::super::hybrid::load_gemma(&model_dir)?;
        serve_with_lock(
            &sock_path,
            lock,
            Arc::new(gemma),
            Duration::from_secs(idle_secs),
            true,
        )
    }
}

#[cfg(all(feature = "embed-ort", test))]
mod tests {
    use super::ipc::*;
    use super::*;
    use crate::journal::hybrid::{Encoder, FakeEncoder};
    use std::fs;
    use std::io::{Read, Write};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn temp_dir(tag: &str) -> TempDir {
        let unique = format!(
            "ff-ipc-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let dir = PathBuf::from("/tmp").join(unique);
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    #[test]
    fn worker_serves_batched_requests_with_0600_socket_in_0700_dir_and_exits_idle() {
        let tmp = temp_dir("batch");
        let run_dir = tmp.0.join("run");
        let sock_path = run_dir.join("embed.sock");
        let srv_dir = run_dir.clone();
        let srv_sock = sock_path.clone();

        let handle = thread::spawn(move || {
            serve(
                &srv_dir,
                &srv_sock,
                Arc::new(FakeEncoder),
                Duration::from_millis(350),
                false,
            )
            .unwrap();
        });

        let deadline = Instant::now() + Duration::from_secs(5);
        let client = loop {
            if let Ok(c) = Client::connect(sock_path.clone()) {
                break c;
            }
            assert!(Instant::now() < deadline, "worker did not bind in time");
            thread::sleep(Duration::from_millis(10));
        };

        // Verify directory is 0700 and socket is 0600, owned by current euid.
        let dir_mode = fs::symlink_metadata(&run_dir).unwrap().mode() & 0o777;
        let sock_mode = fs::symlink_metadata(&sock_path).unwrap().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(sock_mode, 0o600);

        // Serve a full batch of B=16 documents + 1 query and verify exact vectors.
        let docs: Vec<String> = (0..16).map(|i| format!("synthetic doc {i}")).collect();
        let doc_refs: Vec<&str> = docs.iter().map(String::as_str).collect();
        let got = client.embed_documents(&doc_refs).unwrap();
        assert_eq!(got.len(), 16);
        for (text, vec) in doc_refs.iter().zip(got.iter()) {
            assert_eq!(*vec, FakeEncoder.embed_document(text).unwrap());
        }
        let q = client.embed_query("synthetic query").unwrap();
        assert_eq!(q, FakeEncoder.embed_query("synthetic query").unwrap());

        // Worker exits cleanly after idle TTL and unlinks its socket.
        handle.join().unwrap();
        assert!(!sock_path.exists());
    }

    #[test]
    fn worker_rejects_oversized_batch_and_bad_magic() {
        let tmp = temp_dir("bounds");
        let run_dir = tmp.0.join("run");
        let sock_path = run_dir.join("embed.sock");
        let srv_dir = run_dir.clone();
        let srv_sock = sock_path.clone();

        let handle = thread::spawn(move || {
            serve(
                &srv_dir,
                &srv_sock,
                Arc::new(FakeEncoder),
                Duration::from_millis(300),
                false,
            )
            .unwrap();
        });

        let deadline = Instant::now() + Duration::from_secs(5);
        while !sock_path.exists() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }

        let mut stream = UnixStream::connect(&sock_path).unwrap();
        stream.write_all(&[b'B', b'A', b'D', b'!', 0, 1]).unwrap();
        let mut resp = [0u8; 6];
        stream.read_exact(&mut resp).unwrap();
        assert_eq!(resp[4], STATUS_ERR);

        let mut stream = UnixStream::connect(&sock_path).unwrap();
        stream
            .write_all(&[MAGIC[0], MAGIC[1], MAGIC[2], MAGIC[3], KIND_DOCUMENT, 17])
            .unwrap();
        stream.read_exact(&mut resp).unwrap();
        assert_eq!(resp[4], STATUS_ERR);

        handle.join().unwrap();
    }

    #[test]
    fn idle_worker_subprocess_calls_hard_exit_zero() {
        if let Ok(base) = std::env::var("FATFISH_TEST_IPC_SUBPROCESS") {
            let base = PathBuf::from(base);
            let run_dir = base.join("run");
            let sock = run_dir.join("embed.sock");
            serve(
                &run_dir,
                &sock,
                Arc::new(FakeEncoder),
                Duration::from_millis(250),
                true,
            )
            .unwrap();
            unreachable!("hard_exit must terminate via _exit(0)");
        }

        let tmp = temp_dir("subproc");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "journal::embed_ipc::tests::idle_worker_subprocess_calls_hard_exit_zero",
                "--test-threads=1",
            ])
            .env("FATFISH_TEST_IPC_SUBPROCESS", &tmp.0)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();

        let sock = tmp.0.join("run").join("embed.sock");
        let deadline = Instant::now() + Duration::from_secs(5);
        let client = loop {
            if let Ok(c) = Client::connect(sock.clone()) {
                break c;
            }
            assert!(Instant::now() < deadline, "subprocess worker did not bind");
            thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(
            client.embed_query("ping-test").unwrap(),
            FakeEncoder.embed_query("ping-test").unwrap()
        );
        let status = child.wait().unwrap();
        assert_eq!(status.code(), Some(0));
        assert!(!sock.exists());
    }

    #[test]
    fn ensure_private_dir_rejects_planted_symlink_and_handles_64k_item() {
        let tmp = temp_dir("symlink");
        let victim = tmp.0.join("victim");
        fs::create_dir_all(&victim).unwrap();
        fs::set_permissions(&victim, fs::Permissions::from_mode(0o777)).unwrap();
        let link = tmp.0.join("run");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        assert!(ensure_private_dir(&link).is_err());

        let run_dir = tmp.0.join("real-run");
        let sock_path = run_dir.join("embed.sock");
        let srv_dir = run_dir.clone();
        let srv_sock = sock_path.clone();
        let handle = thread::spawn(move || {
            serve(
                &srv_dir,
                &srv_sock,
                Arc::new(FakeEncoder),
                Duration::from_millis(350),
                false,
            )
            .unwrap();
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        let client = loop {
            if let Ok(c) = Client::connect(sock_path.clone()) {
                break c;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        };
        let big = "a".repeat(64 * 1024);
        let vec = client.embed_document(&big).unwrap();
        assert_eq!(vec, FakeEncoder.embed_document(&big).unwrap());
        handle.join().unwrap();
    }

    #[test]
    fn auto_start_launches_worker_once_and_reuses_it_across_repeated_calls() {
        if let Ok(base) = std::env::var("FATFISH_TEST_AUTOSTART_WORKER") {
            let base = PathBuf::from(base);
            let (run_dir, sock) = socket_paths(&base).unwrap();
            serve(
                &run_dir,
                &sock,
                Arc::new(FakeEncoder),
                Duration::from_millis(600),
                true,
            )
            .unwrap();
            unreachable!("hard_exit must terminate via _exit(0)");
        }

        let tmp = temp_dir("autostart");
        let model_dir = tmp.0.join("models").join("embeddinggemma-2");
        fs::create_dir_all(&model_dir).unwrap();
        assert!(!embed_worker_ready(&model_dir));

        let spawns = std::sync::atomic::AtomicUsize::new(0);
        let spawn_worker = |base: &Path| {
            spawns.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            spawn_detached({
                let mut cmd = Command::new(std::env::current_exe().unwrap());
                cmd.args([
                    "--exact",
                    "journal::embed_ipc::tests::auto_start_launches_worker_once_and_reuses_it_across_repeated_calls",
                    "--test-threads=1",
                ])
                .env("FATFISH_TEST_AUTOSTART_WORKER", base);
                cmd
            })
        };

        // First call starts the detached worker and connects once it binds.
        let c1 = connect_or_start_with(&model_dir, Duration::from_secs(5), spawn_worker)
            .expect("first call must start and connect to worker");
        assert_eq!(spawns.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(embed_worker_ready(&model_dir));
        assert_eq!(
            c1.embed_query("first call").unwrap(),
            FakeEncoder.embed_query("first call").unwrap()
        );

        // Subsequent calls connect directly to the live worker without spawning again.
        for label in ["second call", "third call"] {
            let c = connect_or_start_with(&model_dir, Duration::from_secs(5), |_| {
                panic!("running worker must be reused without spawning again")
            })
            .expect("must connect to running worker");
            assert_eq!(
                c.embed_document(label).unwrap(),
                FakeEncoder.embed_document(label).unwrap()
            );
        }
        assert_eq!(spawns.load(std::sync::atomic::Ordering::SeqCst), 1);

        // Wait for idle exit so the subprocess cleans up its socket before TempDir drops.
        let (_, sock) = socket_paths(&tmp.0).unwrap();
        let wait_deadline = Instant::now() + Duration::from_secs(5);
        while sock.exists() && Instant::now() < wait_deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(!sock.exists());
    }

    #[test]
    fn auto_start_falls_back_cleanly_on_spawn_failure_or_immediate_exit() {
        let tmp = temp_dir("fallback");
        let model_dir = tmp.0.join("models").join("embeddinggemma-2");
        fs::create_dir_all(&model_dir).unwrap();

        // Spawn error returns None immediately.
        let started = Instant::now();
        let failed = connect_or_start_with(&model_dir, Duration::from_secs(5), |_| {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "missing binary",
            ))
        });
        assert!(failed.is_none());
        assert!(started.elapsed() < Duration::from_secs(1));

        // Child exiting non-zero stops waiting immediately instead of hanging until timeout.
        let started = Instant::now();
        let exited = connect_or_start_with(&model_dir, Duration::from_secs(5), |_| {
            spawn_detached(Command::new("/usr/bin/false"))
        });
        assert!(exited.is_none());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "failing worker took {:?} to fall back",
            started.elapsed()
        );
    }

    #[test]
    fn worker_command_sets_telemetry_off_and_passes_home() {
        for home in [None, Some(Path::new("/tmp/fatfish-synth-home"))] {
            let cmd = worker_command(Path::new("/bin/fatfish"), home);
            let envs: Vec<_> = cmd.get_envs().collect();
            assert!(
                envs.contains(&(
                    std::ffi::OsStr::new(RUNTIME_TELEMETRY_OFF.0),
                    Some(std::ffi::OsStr::new(RUNTIME_TELEMETRY_OFF.1))
                )),
                "{envs:?}"
            );
            let args: Vec<_> = cmd.get_args().collect();
            assert_eq!(&args[..2], ["embed", "--worker"]);
            if let Some(h) = home {
                assert_eq!(&args[2..], [std::ffi::OsStr::new("--home"), h.as_os_str()]);
            } else {
                assert_eq!(args.len(), 2);
            }
        }
    }

    #[test]
    fn classify_accept_error_breaks_on_fatal_and_backs_off_on_transient() {
        for errno in [libc::EBADF, libc::EINVAL, libc::ENOTSOCK, libc::EOPNOTSUPP] {
            assert_eq!(
                classify_accept_error(&std::io::Error::from_raw_os_error(errno)),
                AcceptAction::Break,
                "errno {errno}"
            );
        }
        for errno in [libc::EMFILE, libc::ENFILE, libc::ENOBUFS, libc::ENOMEM] {
            assert_eq!(
                classify_accept_error(&std::io::Error::from_raw_os_error(errno)),
                AcceptAction::Backoff,
                "errno {errno}"
            );
        }
        assert_eq!(
            classify_accept_error(&std::io::Error::from(std::io::ErrorKind::WouldBlock)),
            AcceptAction::Continue
        );
        assert_eq!(
            classify_accept_error(&std::io::Error::from(std::io::ErrorKind::Interrupted)),
            AcceptAction::Continue
        );
    }
}
