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

/// Builds the detached keyless `fatfish embed --worker` command with a scrubbed
/// environment, `ORT_DISABLE_TELEMETRY=1`, `LC_ALL=C`, `current_dir("/")`, and
/// optional `--home` isolation.
pub fn worker_command(exe: &Path, home: Option<&Path>) -> Command {
    let mut child = Command::new(exe);
    child.args(["embed", "--worker"]);
    if let Some(home) = home {
        child.arg("--home").arg(home);
    }
    child.env_clear();
    child.env(RUNTIME_TELEMETRY_OFF.0, RUNTIME_TELEMETRY_OFF.1);
    child.env("LC_ALL", "C");
    if let Some(ort_lib) = std::env::var_os("FATFISH_ORT_LIB") {
        child.env("FATFISH_ORT_LIB", ort_lib);
    }
    if home.is_none() {
        for var in ["HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME"] {
            if let Some(val) = std::env::var_os(var) {
                child.env(var, val);
            }
        }
    }
    child.current_dir("/");
    child
}

#[cfg(feature = "embed-ort")]
pub use ipc::{
    WorkerConnect, circuit_is_open, connect_or_start_for_model, connect_or_start_for_query,
    embed_worker_ready, run_worker,
};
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
    use std::collections::{BTreeMap, VecDeque};
    use std::fs::{self, DirBuilder, File, OpenOptions};
    use std::io::{ErrorKind, Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use sha2::{Digest, Sha256};
    use zeroize::Zeroizing;

    use super::super::hybrid::{DIM, Encoder, MODEL_ID};
    use super::super::install;
    use super::worker_command;

    pub const MAX_BATCH: usize = 16;
    const MAX_ITEM_BYTES: usize = 512 * 1024;
    const MAX_BATCH_BYTES: usize = 4 * 1024 * 1024;
    const REQUEST_READ_DEADLINE: Duration = Duration::from_secs(2);
    const RESPONSE_WRITE_DEADLINE: Duration = Duration::from_secs(10);
    const MAX_PENDING_REQUESTS: usize = 32;
    pub(super) const QUERY_IO_TIMEOUT: Duration = Duration::from_millis(500);
    pub(super) const DOCUMENT_IO_TIMEOUT: Duration = Duration::from_secs(30);
    const BREAKER_FAILURE_THRESHOLD: u32 = 2;
    const BREAKER_COOLDOWN: Duration = Duration::from_secs(60);
    pub(super) const WORKER_START_TIMEOUT: Duration = Duration::from_secs(8);
    pub(super) const INTERACTIVE_WORKER_START_TIMEOUT: Duration = Duration::from_millis(200);
    const WORKER_POLL_INTERVAL: Duration = Duration::from_millis(20);
    #[cfg(target_os = "macos")]
    pub(super) const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";
    #[cfg(target_os = "macos")]
    const UNSANDBOXED_ENV: &str = "FATFISH_EMBED_UNSANDBOXED";
    pub(super) const MAGIC: [u8; 4] = *b"FFE1";
    pub(super) const KIND_DOCUMENT: u8 = 0;
    pub(super) const KIND_QUERY: u8 = 1;
    const KIND_PING: u8 = 2;
    pub(super) const STATUS_OK: u8 = 0;
    pub(super) const STATUS_ERR: u8 = 1;
    /// Conservative cap under macOS `sun_path` (104 bytes) and Linux (108 bytes).
    const MAX_SUN_PATH: usize = 100;

    #[derive(Clone, Copy, Debug)]
    struct BreakerEntry {
        consecutive_failures: u32,
        open_until: Option<Instant>,
    }

    pub(super) struct CircuitBreaker {
        threshold: u32,
        default_cooldown: Duration,
        entries: Mutex<BTreeMap<PathBuf, BreakerEntry>>,
    }

    impl CircuitBreaker {
        pub(super) fn new(threshold: u32, default_cooldown: Duration) -> Self {
            Self {
                threshold: threshold.max(1),
                default_cooldown,
                entries: Mutex::new(BTreeMap::new()),
            }
        }

        pub(super) fn is_open(&self, key: &Path, now: Instant) -> bool {
            let guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .get(key)
                .and_then(|entry| entry.open_until)
                .is_some_and(|until| now < until)
        }

        pub(super) fn record_success(&self, key: &Path) {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            guard.remove(key);
        }

        pub(super) fn record_failure_with_cooldown(
            &self,
            key: &Path,
            now: Instant,
            cooldown: Duration,
        ) {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            let entry = guard.entry(key.to_path_buf()).or_insert(BreakerEntry {
                consecutive_failures: 0,
                open_until: None,
            });
            let was_half_open = entry.open_until.is_some_and(|until| now >= until);
            entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
            if was_half_open || entry.consecutive_failures >= self.threshold {
                entry.open_until = Some(now + cooldown);
            }
        }

        pub(super) fn record_failure(&self, key: &Path, now: Instant) {
            self.record_failure_with_cooldown(key, now, self.default_cooldown);
        }
    }

    pub(super) fn global_breaker() -> &'static CircuitBreaker {
        static BREAKER: OnceLock<CircuitBreaker> = OnceLock::new();
        BREAKER.get_or_init(|| CircuitBreaker::new(BREAKER_FAILURE_THRESHOLD, BREAKER_COOLDOWN))
    }

    /// True when the in-process interactive circuit breaker for `model_dir`'s worker
    /// socket is open, so callers degrade immediately to BM25 instead of stalling or
    /// falling back to slow in-process ORT initialization.
    pub fn circuit_is_open(model_dir: &Path) -> bool {
        let Some(base) = base_from_model_dir(model_dir) else {
            return false;
        };
        let Ok((_, sock_path)) = socket_paths(&base) else {
            return false;
        };
        global_breaker().is_open(&sock_path, Instant::now())
    }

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
        crate::storage::host::verify_private_dir(dir)
            .map(|_| ())
            .map_err(|err| {
                match err {
                    crate::storage::host::PrivatePathError::Missing
                    | crate::storage::host::PrivatePathError::WrongType => "embed_ipc_dir_invalid",
                    crate::storage::host::PrivatePathError::WrongOwner
                    | crate::storage::host::PrivatePathError::PermissionsTooOpen => {
                        "embed_ipc_dir_permissions"
                    }
                }
                .into()
            })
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
        crate::storage::host::check_private_owner_and_mode(&meta)
            .map_err(|_| "embed_ipc_socket_permissions".into())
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
    pub(super) fn acquire_worker_lock(run_dir: &Path, sock_name: &str) -> Result<File, String> {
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

    struct PendingRequest {
        stream: UnixStream,
        kind: u8,
        texts: Vec<Zeroizing<String>>,
    }

    enum ParsedRequest {
        Ping(UnixStream),
        Work(PendingRequest),
    }

    fn drain_ready_connections(
        listener: &UnixListener,
        query_queue: &mut VecDeque<PendingRequest>,
        doc_queue: &mut VecDeque<PendingRequest>,
        last_active: &mut Instant,
        accept_backoff: &mut Duration,
    ) -> AcceptAction {
        while query_queue.len() + doc_queue.len() < MAX_PENDING_REQUESTS {
            match listener.accept() {
                Ok((stream, _)) => {
                    *accept_backoff = Duration::from_millis(10);
                    if !verify_peer_uid(&stream) {
                        continue;
                    }
                    match read_request(stream) {
                        Ok(ParsedRequest::Ping(mut s)) => {
                            let resp = [MAGIC[0], MAGIC[1], MAGIC[2], MAGIC[3], STATUS_OK, 0];
                            let _ = s.write_all(&resp);
                            *last_active = Instant::now();
                        }
                        Ok(ParsedRequest::Work(req)) => {
                            if req.kind == KIND_QUERY {
                                query_queue.push_back(req);
                            } else {
                                doc_queue.push_back(req);
                            }
                            *last_active = Instant::now();
                        }
                        Err(_) => {
                            *last_active = Instant::now();
                        }
                    }
                }
                Err(err) => match classify_accept_error(&err) {
                    AcceptAction::Continue if err.kind() == ErrorKind::Interrupted => continue,
                    AcceptAction::Continue => return AcceptAction::Continue,
                    AcceptAction::Break => return AcceptAction::Break,
                    AcceptAction::Backoff => return AcceptAction::Backoff,
                },
            }
        }
        AcceptAction::Continue
    }

    pub(super) fn serve_with_lock(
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
        let mut query_queue: VecDeque<PendingRequest> = VecDeque::new();
        let mut doc_queue: VecDeque<PendingRequest> = VecDeque::new();

        loop {
            if query_queue.is_empty() && doc_queue.is_empty() {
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
                    if err.kind() == ErrorKind::Interrupted {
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
            }

            // Always drain ready connections first so incoming PING/QUERY traffic
            // jumps ahead of queued backfill DOCUMENT batches.
            match drain_ready_connections(
                &listener,
                &mut query_queue,
                &mut doc_queue,
                &mut last_active,
                &mut accept_backoff,
            ) {
                AcceptAction::Continue => {}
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
            }

            if let Some(req) = query_queue.pop_front().or_else(|| doc_queue.pop_front()) {
                let _ = serve_request(req, encoder.as_ref());
                last_active = Instant::now();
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
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return Err("embed_ipc_read_failed".into()),
            }
        }
        Ok(())
    }

    fn read_request(mut stream: UnixStream) -> Result<ParsedRequest, String> {
        let deadline = Instant::now() + REQUEST_READ_DEADLINE;
        stream
            .set_nonblocking(false)
            .map_err(|_| "embed_ipc_nonblock_failed")?;
        stream
            .set_read_timeout(Some(REQUEST_READ_DEADLINE))
            .map_err(|_| "embed_ipc_timeout_failed")?;
        stream
            .set_write_timeout(Some(RESPONSE_WRITE_DEADLINE))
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
            return Ok(ParsedRequest::Ping(stream));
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
        Ok(ParsedRequest::Work(PendingRequest {
            stream,
            kind,
            texts,
        }))
    }

    fn serve_request(mut req: PendingRequest, encoder: &dyn Encoder) -> Result<(), String> {
        let count = req.texts.len();
        let refs: Vec<&str> = req.texts.iter().map(|s| s.as_str()).collect();
        let encoded = match req.kind {
            KIND_DOCUMENT => encoder.embed_documents(&refs),
            KIND_QUERY => refs
                .iter()
                .map(|q| encoder.embed_query(q))
                .collect::<Result<Vec<_>, _>>(),
            _ => Err("embed_ipc_bad_kind".into()),
        };
        let Ok(vecs) = encoded else {
            let _ = write_error(&mut req.stream);
            return Err("embed_ipc_encode_failed".into());
        };
        if vecs.len() != count || vecs.iter().any(|v| v.len() != DIM) {
            let _ = write_error(&mut req.stream);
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
        req.stream
            .write_all(&out)
            .map_err(|_| "embed_ipc_write_failed")?;
        Ok(())
    }

    fn write_error(stream: &mut UnixStream) -> std::io::Result<()> {
        stream.write_all(&[MAGIC[0], MAGIC[1], MAGIC[2], MAGIC[3], STATUS_ERR, 0])
    }

    fn map_io_err(err: std::io::Error, fallback: &'static str) -> String {
        if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) {
            "embed_ipc_timeout".into()
        } else {
            fallback.into()
        }
    }

    /// Client talking to a live keyless `embed --worker` over its `0600` Unix socket.
    pub struct Client {
        sock_path: PathBuf,
        model_id: String,
        query_timeout: Duration,
        document_timeout: Duration,
        breaker_cooldown: Duration,
    }

    impl Client {
        pub fn connect(sock_path: PathBuf) -> Result<Self, String> {
            Self::connect_with_timeouts(
                sock_path,
                QUERY_IO_TIMEOUT,
                DOCUMENT_IO_TIMEOUT,
                BREAKER_COOLDOWN,
            )
        }

        pub(super) fn connect_with_timeouts(
            sock_path: PathBuf,
            query_timeout: Duration,
            document_timeout: Duration,
            breaker_cooldown: Duration,
        ) -> Result<Self, String> {
            let parent = sock_path.parent().ok_or("embed_ipc_socket_invalid")?;
            check_private_dir(parent)?;
            verify_socket_file(&sock_path)?;
            let client = Self {
                sock_path,
                model_id: MODEL_ID.to_owned(),
                query_timeout,
                document_timeout,
                breaker_cooldown,
            };
            client.ping()?;
            Ok(client)
        }

        pub fn ping(&self) -> Result<(), String> {
            let mut stream = self.open_stream(self.query_timeout)?;
            let req = [MAGIC[0], MAGIC[1], MAGIC[2], MAGIC[3], KIND_PING, 0];
            stream
                .write_all(&req)
                .map_err(|err| map_io_err(err, "embed_ipc_write_failed"))?;
            let mut resp = [0u8; 6];
            stream
                .read_exact(&mut resp)
                .map_err(|err| map_io_err(err, "embed_ipc_read_failed"))?;
            if resp[..4] == MAGIC && resp[4] == STATUS_OK && resp[5] == 0 {
                Ok(())
            } else {
                Err("embed_ipc_ping_failed".into())
            }
        }

        fn open_stream(&self, timeout: Duration) -> Result<UnixStream, String> {
            let parent = self.sock_path.parent().ok_or("embed_ipc_socket_invalid")?;
            check_private_dir(parent)?;
            verify_socket_file(&self.sock_path)?;
            let stream =
                UnixStream::connect(&self.sock_path).map_err(|_| "embed_ipc_connect_failed")?;
            if !verify_peer_uid(&stream) {
                return Err("embed_ipc_peer_uid_mismatch".into());
            }
            let timeout = Some(timeout);
            stream
                .set_read_timeout(timeout)
                .map_err(|_| "embed_ipc_timeout_failed")?;
            stream
                .set_write_timeout(timeout)
                .map_err(|_| "embed_ipc_timeout_failed")?;
            Ok(stream)
        }

        fn request_batch(
            &self,
            kind: u8,
            texts: &[&str],
            timeout: Duration,
        ) -> Result<Vec<Vec<f32>>, String> {
            if texts.is_empty() {
                return Ok(Vec::new());
            }
            let mut results = Vec::with_capacity(texts.len());
            for chunk in texts.chunks(MAX_BATCH) {
                let mut stream = self.open_stream(timeout)?;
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
                    .map_err(|err| map_io_err(err, "embed_ipc_write_failed"))?;

                let mut hdr = [0u8; 6];
                stream
                    .read_exact(&mut hdr)
                    .map_err(|err| map_io_err(err, "embed_ipc_read_failed"))?;
                if hdr[..4] != MAGIC || hdr[4] != STATUS_OK || usize::from(hdr[5]) != chunk.len() {
                    return Err("embed_ipc_worker_error".into());
                }
                let mut payload = vec![0u8; chunk.len() * DIM * 4];
                stream
                    .read_exact(&mut payload)
                    .map_err(|err| map_io_err(err, "embed_ipc_read_failed"))?;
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
            let mut out = self.request_batch(KIND_DOCUMENT, &[text], self.document_timeout)?;
            out.pop().ok_or_else(|| "embed_ipc_empty".into())
        }

        fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
            let now = Instant::now();
            if global_breaker().is_open(&self.sock_path, now) {
                return Err("embed_ipc_circuit_open".into());
            }
            match self.request_batch(KIND_QUERY, &[text], self.query_timeout) {
                Ok(mut out) => {
                    global_breaker().record_success(&self.sock_path);
                    out.pop().ok_or_else(|| "embed_ipc_empty".into())
                }
                Err(err) => {
                    global_breaker().record_failure_with_cooldown(
                        &self.sock_path,
                        Instant::now(),
                        self.breaker_cooldown,
                    );
                    Err(err)
                }
            }
        }

        fn embed_documents(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, String> {
            self.request_batch(KIND_DOCUMENT, texts, self.document_timeout)
        }
    }

    #[cfg(target_os = "macos")]
    fn canonicalize_existing_or_parent(path: &Path) -> PathBuf {
        if let Ok(canon) = fs::canonicalize(path) {
            return canon;
        }
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
            return canonicalize_existing_or_parent(parent).join(name);
        }
        path.to_path_buf()
    }

    #[cfg(target_os = "macos")]
    fn sbpl_escape(path: &Path) -> Result<String, String> {
        let s = path.to_str().ok_or("embed_sandbox_non_utf8_path")?;
        if s.chars().any(char::is_control) {
            return Err("embed_sandbox_control_char_path".into());
        }
        let mut out = String::with_capacity(s.len());
        for ch in s.chars() {
            if ch == '\\' || ch == '"' {
                out.push('\\');
            }
            out.push(ch);
        }
        Ok(out)
    }

    /// Builds a tight macOS Seatbelt profile for the keyless `embed --worker`:
    /// denies default + all network*, allows strictly read/exec on the worker
    /// binary, runtime dir, model dir, and system libs, plus read/write and
    /// local Unix-socket IPC solely inside the private `0700` socket dir.
    #[cfg(target_os = "macos")]
    pub(super) fn macos_sandbox_profile(
        exe: &Path,
        model_dir: &Path,
        runtime_dir: &Path,
        extra_runtime_file: Option<&Path>,
        run_dir: &Path,
    ) -> Result<String, String> {
        let exe_p = sbpl_escape(&canonicalize_existing_or_parent(exe))?;
        let model_p = sbpl_escape(&canonicalize_existing_or_parent(model_dir))?;
        let runtime_p = sbpl_escape(&canonicalize_existing_or_parent(runtime_dir))?;
        let run_p = sbpl_escape(&canonicalize_existing_or_parent(run_dir))?;
        let extra_rt = match extra_runtime_file {
            Some(path) => format!(
                "\n    (literal \"{}\")",
                sbpl_escape(&canonicalize_existing_or_parent(path))?
            ),
            None => String::new(),
        };
        Ok(format!(
            "(version 1)\n\
             (deny default)\n\
             (deny network*)\n\
             (allow process-exec (literal \"{exe_p}\"))\n\
             (allow file-read-metadata)\n\
             (allow file-read* file-map-executable\n\
                 (literal \"/\")\n\
                 (literal \"{exe_p}\")\n\
                 (subpath \"/usr/lib\")\n\
                 (subpath \"/System/Library\")\n\
                 (subpath \"/System/Cryptexes\")\n\
                 (subpath \"/System/Volumes/Preboot/Cryptexes\")\n\
                 (subpath \"/Library/Apple\")\n\
                 (subpath \"{runtime_p}\"){extra_rt}\n\
             )\n\
             (allow file-read*\n\
                 (literal \"/dev/null\")\n\
                 (literal \"/dev/urandom\")\n\
                 (literal \"/dev/random\")\n\
                 (subpath \"{model_p}\")\n\
             )\n\
             (allow file-read* file-write*\n\
                 (subpath \"{run_p}\")\n\
             )\n\
             (allow network-bind network-inbound network-outbound\n\
                 (local unix-socket (subpath \"{run_p}\"))\n\
             )\n\
             (allow sysctl-read)\n"
        ))
    }

    pub(super) fn sandboxed_worker_command(
        exe: &Path,
        base_dir: &Path,
        model_dir: &Path,
    ) -> Command {
        #[cfg(target_os = "macos")]
        {
            let unsandboxed = std::env::var_os(UNSANDBOXED_ENV)
                .is_some_and(|val| val == std::ffi::OsStr::new("1"));
            if !unsandboxed
                && Path::new(SANDBOX_EXEC).is_file()
                && let Ok((run_dir, _)) = socket_paths(base_dir)
            {
                let runtime_dir = model_dir.parent().unwrap_or(base_dir).join("onnxruntime");
                let ort_lib_env = std::env::var_os("FATFISH_ORT_LIB").map(PathBuf::from);
                if let Ok(profile) = macos_sandbox_profile(
                    exe,
                    model_dir,
                    &runtime_dir,
                    ort_lib_env.as_deref(),
                    &run_dir,
                ) {
                    let mut child = Command::new(SANDBOX_EXEC);
                    child.arg("-p").arg(profile);
                    child.arg(exe);
                    child.args(["embed", "--worker", "--home"]).arg(base_dir);
                    child.env_clear();
                    child.env(
                        install::RUNTIME_TELEMETRY_OFF.0,
                        install::RUNTIME_TELEMETRY_OFF.1,
                    );
                    child.env("LC_ALL", "C");
                    if let Some(ort_lib) = ort_lib_env {
                        child.env("FATFISH_ORT_LIB", ort_lib);
                    }
                    child.current_dir("/");
                    return child;
                }
            }
        }
        let _ = model_dir;
        worker_command(exe, Some(base_dir))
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
        if global_breaker().is_open(&sock_path, Instant::now()) {
            return None;
        }
        if fs::symlink_metadata(&sock_path).is_err() {
            return None;
        }
        match Client::connect(sock_path.clone()) {
            Ok(client) => {
                global_breaker().record_success(&sock_path);
                Some(client)
            }
            Err(err) => {
                if err == "embed_ipc_timeout" {
                    global_breaker().record_failure(&sock_path, Instant::now());
                }
                None
            }
        }
    }

    /// Result of attempting to connect to or cold-start the keyless `embed --worker`.
    pub enum WorkerConnect {
        /// Connected to a live worker ready to serve requests.
        Ready(Client),
        /// A newly spawned (or already warming) worker did not bind within the caller's
        /// interactive startup cap; it continues warming in the background without tripping
        /// the 60s circuit breaker.
        Warming,
        /// Model/runtime missing, circuit open, spawn failed, or worker exited with an error.
        Unavailable,
    }

    /// Connects to a live keyless `embed --worker` for `model_dir`, or starts one detached
    /// (isolated via `--home <base_dir>` and confined with `sandbox-exec` on macOS) when
    /// the model and runtime files are installed and no worker socket answers yet.
    ///
    /// Uses the longer 8s startup timeout intended for background backfill.
    pub fn connect_or_start_for_model(model_dir: &Path) -> Option<Client> {
        match connect_or_start_for_model_with_timeout(model_dir, WORKER_START_TIMEOUT) {
            WorkerConnect::Ready(client) => Some(client),
            WorkerConnect::Warming | WorkerConnect::Unavailable => None,
        }
    }

    /// Interactive query startup path: caps cold-start wait at 200 ms so search falls back
    /// to BM25 immediately while the detached worker finishes warming in the background,
    /// without tripping the 60s circuit breaker on a normal cold start.
    pub fn connect_or_start_for_query(model_dir: &Path) -> WorkerConnect {
        connect_or_start_for_model_with_timeout(model_dir, INTERACTIVE_WORKER_START_TIMEOUT)
    }

    fn connect_or_start_for_model_with_timeout(
        model_dir: &Path,
        timeout: Duration,
    ) -> WorkerConnect {
        if circuit_is_open(model_dir) {
            return WorkerConnect::Unavailable;
        }
        if let Some(client) = try_connect_for_model(model_dir) {
            return WorkerConnect::Ready(client);
        }
        if circuit_is_open(model_dir) {
            return WorkerConnect::Unavailable;
        }
        if !install::model_installed(model_dir) || !runtime_file_present(model_dir) {
            return WorkerConnect::Unavailable;
        }
        let Ok(exe) = std::env::current_exe() else {
            return WorkerConnect::Unavailable;
        };
        connect_or_start_with_status(model_dir, timeout, |base_dir| {
            spawn_detached(sandboxed_worker_command(&exe, base_dir, model_dir))
        })
    }

    #[cfg(test)]
    pub(super) fn connect_or_start_with(
        model_dir: &Path,
        timeout: Duration,
        spawn: impl FnOnce(&Path) -> std::io::Result<Child>,
    ) -> Option<Client> {
        match connect_or_start_with_status(model_dir, timeout, spawn) {
            WorkerConnect::Ready(client) => Some(client),
            WorkerConnect::Warming | WorkerConnect::Unavailable => None,
        }
    }

    /// Maximum wall-clock age a warming worker may stay in `Warming` before we treat it as
    /// hung, trip the circuit breaker, and fail over instead of returning `Warming` forever.
    const WARMUP_MAX_AGE: Duration = Duration::from_secs(10);

    fn warmup_tracker() -> &'static Mutex<std::collections::HashMap<PathBuf, Instant>> {
        static TRACKER: OnceLock<Mutex<std::collections::HashMap<PathBuf, Instant>>> =
            OnceLock::new();
        TRACKER.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
    }

    fn clear_warmup(sock_path: &Path) {
        if let Ok(mut map) = warmup_tracker().lock() {
            map.remove(sock_path);
        }
    }

    fn check_warmup_age(sock_path: &Path, now: Instant) -> bool {
        let Ok(mut map) = warmup_tracker().lock() else {
            return true;
        };
        let started = *map.entry(sock_path.to_path_buf()).or_insert(now);
        if now.saturating_duration_since(started) >= WARMUP_MAX_AGE {
            map.remove(sock_path);
            false
        } else {
            true
        }
    }

    pub(super) fn connect_or_start_with_status(
        model_dir: &Path,
        timeout: Duration,
        spawn: impl FnOnce(&Path) -> std::io::Result<Child>,
    ) -> WorkerConnect {
        if circuit_is_open(model_dir) {
            return WorkerConnect::Unavailable;
        }
        if let Some(client) = try_connect_for_model(model_dir) {
            return WorkerConnect::Ready(client);
        }
        let Some(base) = base_from_model_dir(model_dir) else {
            return WorkerConnect::Unavailable;
        };
        let Ok((run_dir, sock_path)) = socket_paths(&base) else {
            return WorkerConnect::Unavailable;
        };
        let Some(sock_name) = sock_path.file_name().and_then(|s| s.to_str()) else {
            return WorkerConnect::Unavailable;
        };

        // If a live worker already bound its socket and failed ping with a timeout,
        // it is stalled behind heavy work rather than cold-starting; fail fast.
        if worker_lock_held(&run_dir, sock_name) && fs::symlink_metadata(&sock_path).is_ok() {
            match Client::connect(sock_path.clone()) {
                Ok(client) => {
                    clear_warmup(&sock_path);
                    global_breaker().record_success(&sock_path);
                    return WorkerConnect::Ready(client);
                }
                Err(err) if err == "embed_ipc_timeout" => {
                    global_breaker().record_failure(&sock_path, Instant::now());
                    return WorkerConnect::Unavailable;
                }
                Err(_) => {}
            }
        }

        let mut child = if worker_lock_held(&run_dir, sock_name) {
            None
        } else {
            match spawn(&base) {
                Ok(child) => Some(child),
                Err(_) => return WorkerConnect::Unavailable,
            }
        };

        let deadline = Instant::now() + timeout;
        loop {
            if let Some(client) = try_connect_for_model(model_dir) {
                clear_warmup(&sock_path);
                if let Some(child) = child.take() {
                    reap_detached(child);
                }
                return WorkerConnect::Ready(client);
            }
            if let Some(c) = child.as_mut() {
                match c.try_wait() {
                    Ok(Some(status)) => {
                        child = None;
                        if !status.success() {
                            return WorkerConnect::Unavailable;
                        }
                    }
                    Ok(None) => {}
                    Err(_) => {
                        if let Some(child) = child.take() {
                            reap_detached(child);
                        }
                        return WorkerConnect::Unavailable;
                    }
                }
            } else if !worker_lock_held(&run_dir, sock_name) {
                return match try_connect_for_model(model_dir) {
                    Some(client) => WorkerConnect::Ready(client),
                    None => WorkerConnect::Unavailable,
                };
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                let warming = child.is_some() || worker_lock_held(&run_dir, sock_name);
                if let Some(child) = child.take() {
                    reap_detached(child);
                }
                if warming {
                    let now = Instant::now();
                    if check_warmup_age(&sock_path, now) {
                        return WorkerConnect::Warming;
                    }
                    global_breaker().record_failure(&sock_path, now);
                }
                return WorkerConnect::Unavailable;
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

    fn connect_stream_retry(sock_path: &Path, deadline: Instant) -> UnixStream {
        loop {
            match UnixStream::connect(sock_path) {
                Ok(stream) => return stream,
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                    ) && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(err) => panic!(
                    "connect to {} failed before deadline: {err}",
                    sock_path.display()
                ),
            }
        }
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
        let mut stream = connect_stream_retry(&sock_path, deadline);
        stream.write_all(&[b'B', b'A', b'D', b'!', 0, 1]).unwrap();
        let mut resp = [0u8; 6];
        stream.read_exact(&mut resp).unwrap();
        assert_eq!(resp[4], STATUS_ERR);

        let mut stream = connect_stream_retry(&sock_path, deadline);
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

    #[test]
    fn circuit_breaker_opens_on_consecutive_failures_and_recovers_after_cooldown() {
        let breaker = CircuitBreaker::new(2, Duration::from_secs(60));
        let key = PathBuf::from("/tmp/ff-breaker-unit.sock");
        let t0 = Instant::now();

        assert!(!breaker.is_open(&key, t0));
        breaker.record_failure(&key, t0);
        assert!(
            !breaker.is_open(&key, t0),
            "single failure must stay below threshold"
        );
        breaker.record_failure(&key, t0 + Duration::from_millis(10));
        assert!(
            breaker.is_open(&key, t0 + Duration::from_secs(30)),
            "second consecutive failure must open circuit for 60s"
        );
        assert!(
            !breaker.is_open(&key, t0 + Duration::from_secs(61)),
            "after 60s cooldown circuit must enter half-open"
        );
        // Failing the half-open probe immediately re-opens for another 60s.
        breaker.record_failure(&key, t0 + Duration::from_secs(61));
        assert!(breaker.is_open(&key, t0 + Duration::from_secs(90)));
        // Succeeding resets the circuit completely.
        breaker.record_success(&key);
        assert!(!breaker.is_open(&key, t0 + Duration::from_secs(90)));
    }

    #[test]
    fn split_timeouts_and_circuit_breaker_protect_interactive_queries() {
        use std::sync::atomic::{AtomicBool, Ordering};

        struct SlowEncoder {
            slow_queries: Arc<AtomicBool>,
        }
        impl Encoder for SlowEncoder {
            fn model_id(&self) -> &str {
                crate::journal::hybrid::MODEL_ID
            }
            fn embed_document(&self, text: &str) -> Result<Vec<f32>, String> {
                thread::sleep(Duration::from_millis(120));
                FakeEncoder.embed_document(text)
            }
            fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
                if self.slow_queries.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(250));
                }
                FakeEncoder.embed_query(text)
            }
        }

        let tmp = temp_dir("breaker");
        let model_dir = tmp.0.join("models").join("embeddinggemma-2");
        fs::create_dir_all(&model_dir).unwrap();
        let (run_dir, sock_path) = socket_paths(&tmp.0).unwrap();
        let slow_queries = Arc::new(AtomicBool::new(true));
        let srv_dir = run_dir.clone();
        let srv_sock = sock_path.clone();
        let enc = Arc::new(SlowEncoder {
            slow_queries: Arc::clone(&slow_queries),
        });

        let handle = thread::spawn(move || {
            serve(&srv_dir, &srv_sock, enc, Duration::from_millis(700), false).unwrap();
        });

        let deadline = Instant::now() + Duration::from_secs(5);
        let client = loop {
            if let Ok(c) = Client::connect_with_timeouts(
                sock_path.clone(),
                Duration::from_millis(60),
                Duration::from_secs(5),
                Duration::from_secs(60),
            ) {
                break c;
            }
            assert!(Instant::now() < deadline, "worker did not bind");
            thread::sleep(Duration::from_millis(10));
        };

        // Backfill documents (120 ms > 60 ms query timeout) still succeed under document timeout.
        let doc_vec = client.embed_documents(&["backfill doc"]).unwrap();
        assert_eq!(doc_vec.len(), 1);
        assert_eq!(
            doc_vec[0],
            FakeEncoder.embed_document("backfill doc").unwrap()
        );

        // Two consecutive interactive query timeouts trip the 60s circuit breaker.
        assert_eq!(
            client.embed_query("slow q1").unwrap_err(),
            "embed_ipc_timeout"
        );
        assert!(!circuit_is_open(&model_dir));
        assert_eq!(
            client.embed_query("slow q2").unwrap_err(),
            "embed_ipc_timeout"
        );
        assert!(circuit_is_open(&model_dir));

        // Subsequent interactive query and load_installed_encoder fail fast (0.0 ms)
        // without touching the socket or falling back to in-process ORT init.
        let t0 = Instant::now();
        assert_eq!(
            client.embed_query("fast fail").unwrap_err(),
            "embed_ipc_circuit_open"
        );
        assert_eq!(
            crate::journal::install::load_installed_encoder(&model_dir)
                .err()
                .as_deref(),
            Some("embed_ipc_circuit_open")
        );
        assert!(
            t0.elapsed() < Duration::from_millis(50),
            "circuit-open path stalled for {:?}",
            t0.elapsed()
        );

        global_breaker().record_success(&sock_path);
        slow_queries.store(false, Ordering::SeqCst);
        handle.join().unwrap();
    }

    #[test]
    fn worker_prioritizes_interactive_queries_ahead_of_queued_backfill_documents() {
        use std::sync::{Condvar, Mutex};

        struct GatedEncoder {
            gate: Arc<(Mutex<(bool, bool)>, Condvar)>,
            order: Arc<Mutex<Vec<&'static str>>>,
        }
        impl Encoder for GatedEncoder {
            fn model_id(&self) -> &str {
                crate::journal::hybrid::MODEL_ID
            }
            fn embed_document(&self, text: &str) -> Result<Vec<f32>, String> {
                if text == "doc-hold" {
                    let (lock, cvar) = &*self.gate;
                    let mut state = lock.lock().unwrap();
                    state.0 = true; // entered first doc batch
                    cvar.notify_all();
                    while !state.1 {
                        state = cvar.wait(state).unwrap();
                    }
                    self.order.lock().unwrap().push("doc-hold");
                } else {
                    self.order.lock().unwrap().push("doc-queued");
                }
                FakeEncoder.embed_document(text)
            }
            fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
                self.order.lock().unwrap().push("query-queued");
                FakeEncoder.embed_query(text)
            }
        }

        let tmp = temp_dir("priority");
        let run_dir = tmp.0.join("run");
        let sock_path = run_dir.join("embed.sock");
        let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
        let order = Arc::new(Mutex::new(Vec::new()));

        let srv_dir = run_dir.clone();
        let srv_sock = sock_path.clone();
        let enc = Arc::new(GatedEncoder {
            gate: Arc::clone(&gate),
            order: Arc::clone(&order),
        });
        let handle = thread::spawn(move || {
            serve(&srv_dir, &srv_sock, enc, Duration::from_millis(500), false).unwrap();
        });

        let deadline = Instant::now() + Duration::from_secs(5);
        while Client::connect(sock_path.clone()).is_err() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }

        // Start a first document batch that holds the worker inside embed_documents.
        let sock1 = sock_path.clone();
        let t_hold = thread::spawn(move || {
            let c = Client::connect(sock1).unwrap();
            c.embed_document("doc-hold").unwrap()
        });
        {
            let (lock, cvar) = &*gate;
            let mut state = lock.lock().unwrap();
            while !state.0 {
                state = cvar.wait(state).unwrap();
            }
        }

        // Queue a backfill document first, then an interactive query while worker is busy.
        let sock2 = sock_path.clone();
        let sock3 = sock_path.clone();
        let send_raw = |sock: PathBuf, kind: u8, text: &'static str| {
            let mut stream = UnixStream::connect(&sock).unwrap();
            let mut buf = Vec::new();
            buf.extend_from_slice(&MAGIC);
            buf.push(kind);
            buf.push(1);
            buf.extend_from_slice(&(text.len() as u32).to_le_bytes());
            buf.extend_from_slice(text.as_bytes());
            stream.write_all(&buf).unwrap();
            stream
        };
        let mut doc_stream = send_raw(sock2, KIND_DOCUMENT, "doc-queued");
        thread::sleep(Duration::from_millis(15));
        let mut query_stream = send_raw(sock3, KIND_QUERY, "query-queued");
        thread::sleep(Duration::from_millis(15));

        // Release the held first batch: worker drains both connections and runs query first!
        {
            let (lock, cvar) = &*gate;
            let mut state = lock.lock().unwrap();
            state.1 = true;
            cvar.notify_all();
        }

        let mut hdr = [0u8; 6];
        query_stream.read_exact(&mut hdr).unwrap();
        assert_eq!(hdr[4], STATUS_OK);
        doc_stream.read_exact(&mut hdr).unwrap();
        assert_eq!(hdr[4], STATUS_OK);
        t_hold.join().unwrap();
        handle.join().unwrap();

        assert_eq!(
            *order.lock().unwrap(),
            vec!["doc-hold", "query-queued", "doc-queued"]
        );
    }

    #[test]
    fn worker_command_scrubs_env_and_sets_root_cwd() {
        let cmd = worker_command(Path::new("/bin/fatfish"), Some(Path::new("/tmp/ff-h")));
        assert_eq!(cmd.get_current_dir(), Some(Path::new("/")));
        let envs: Vec<_> = cmd.get_envs().collect();
        assert!(envs.contains(&(
            std::ffi::OsStr::new(RUNTIME_TELEMETRY_OFF.0),
            Some(std::ffi::OsStr::new(RUNTIME_TELEMETRY_OFF.1))
        )));
        assert!(envs.contains(&(
            std::ffi::OsStr::new("LC_ALL"),
            Some(std::ffi::OsStr::new("C"))
        )));
        assert_eq!(QUERY_IO_TIMEOUT, Duration::from_millis(500));
        assert_eq!(DOCUMENT_IO_TIMEOUT, Duration::from_secs(30));
        assert_eq!(INTERACTIVE_WORKER_START_TIMEOUT, Duration::from_millis(200));
        assert_eq!(WORKER_START_TIMEOUT, Duration::from_secs(8));
    }

    #[test]
    fn interactive_cold_start_caps_wait_at_200ms_without_tripping_breaker() {
        if let Ok(base) = std::env::var("FATFISH_TEST_SLOW_COLD_WORKER") {
            let base = PathBuf::from(base);
            let (run_dir, sock) = socket_paths(&base).unwrap();
            ensure_private_dir(&run_dir).unwrap();
            let sock_name = sock.file_name().and_then(|s| s.to_str()).unwrap();
            // Mirror `run_worker`: hold the exclusive worker lock while loading the model.
            let lock = acquire_worker_lock(&run_dir, sock_name).unwrap();
            thread::sleep(Duration::from_millis(450));
            serve_with_lock(
                &sock,
                lock,
                Arc::new(FakeEncoder),
                Duration::from_millis(600),
                true,
            )
            .unwrap();
            unreachable!("hard_exit must terminate via _exit(0)");
        }

        let tmp = temp_dir("cold-200ms");
        let model_dir = tmp.0.join("models").join("embeddinggemma-2");
        fs::create_dir_all(&model_dir).unwrap();
        let spawns = std::sync::atomic::AtomicUsize::new(0);
        let spawn_slow = |base: &Path| {
            spawns.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            spawn_detached({
                let mut cmd = Command::new(std::env::current_exe().unwrap());
                cmd.args([
                    "--exact",
                    "journal::embed_ipc::tests::interactive_cold_start_caps_wait_at_200ms_without_tripping_breaker",
                    "--test-threads=1",
                ])
                .env("FATFISH_TEST_SLOW_COLD_WORKER", base);
                cmd
            })
        };

        // First interactive call waits ~200 ms and degrades cleanly to Warming (BM25 fallback),
        // leaving the spawned worker running in the background and the 60s breaker CLOSED.
        let t0 = Instant::now();
        let first =
            connect_or_start_with_status(&model_dir, INTERACTIVE_WORKER_START_TIMEOUT, spawn_slow);
        let elapsed = t0.elapsed();
        assert!(matches!(first, WorkerConnect::Warming));
        assert!(
            elapsed < Duration::from_millis(420),
            "interactive cold start stalled for {elapsed:?}"
        );
        assert!(
            !circuit_is_open(&model_dir),
            "normal cold-start warmup must never trip the 60s circuit breaker"
        );
        assert_eq!(spawns.load(std::sync::atomic::Ordering::SeqCst), 1);

        // Once the background worker finishes binding, the next interactive call connects
        // immediately without spawning a second worker.
        let deadline = Instant::now() + Duration::from_secs(5);
        let client = loop {
            if let WorkerConnect::Ready(client) =
                connect_or_start_with_status(&model_dir, Duration::from_millis(50), |_| {
                    panic!("warming worker must not be spawned twice")
                })
            {
                break client;
            }
            assert!(Instant::now() < deadline, "warming worker did not bind");
            thread::sleep(Duration::from_millis(25));
        };
        assert_eq!(
            client.embed_query("post-warmup").unwrap(),
            FakeEncoder.embed_query("post-warmup").unwrap()
        );
        assert_eq!(spawns.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(!circuit_is_open(&model_dir));

        let (_, sock) = socket_paths(&tmp.0).unwrap();
        let wait_deadline = Instant::now() + Duration::from_secs(5);
        while sock.exists() && Instant::now() < wait_deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(!sock.exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_sandbox_exec_confines_worker_while_serving_unix_socket() {
        if let Ok(base) = std::env::var("FATFISH_TEST_SANDBOX_WORKER") {
            let base = PathBuf::from(base);
            let model_file = base
                .join("models")
                .join("embeddinggemma-2")
                .join("tokenizer.json");
            assert_eq!(
                fs::read_to_string(&model_file).unwrap(),
                "{\"synthetic\":true}"
            );
            // Sibling key file outside model_dir/run_dir MUST be blocked by Seatbelt.
            let secret = base.join("agents.key");
            let err = fs::read(&secret).unwrap_err();
            assert_eq!(
                err.kind(),
                std::io::ErrorKind::PermissionDenied,
                "sandboxed worker must not read agents.key: {err:?}"
            );
            let (run_dir, sock) = socket_paths(&base).unwrap();
            serve(
                &run_dir,
                &sock,
                Arc::new(FakeEncoder),
                Duration::from_millis(300),
                true,
            )
            .unwrap();
            unreachable!("hard_exit must terminate via _exit(0)");
        }

        if !Path::new(SANDBOX_EXEC).is_file() {
            return;
        }
        let tmp = temp_dir("sandbox");
        let model_dir = tmp.0.join("models").join("embeddinggemma-2");
        let runtime_dir = tmp.0.join("models").join("onnxruntime");
        fs::create_dir_all(&model_dir).unwrap();
        fs::create_dir_all(&runtime_dir).unwrap();
        fs::write(model_dir.join("tokenizer.json"), "{\"synthetic\":true}").unwrap();
        fs::write(tmp.0.join("agents.key"), "SYNTHETIC_SECRET_KEY").unwrap();

        let (run_dir, sock) = socket_paths(&tmp.0).unwrap();
        let exe = std::env::current_exe().unwrap();
        let profile =
            macos_sandbox_profile(&exe, &model_dir, &runtime_dir, None, &run_dir).unwrap();
        assert!(profile.contains("(version 1)"));
        assert!(profile.contains("(deny default)"));
        assert!(profile.contains("(deny network*)"));

        // Verify sandboxed_worker_command builds the sandbox-exec invocation with clean env.
        let prod_cmd = sandboxed_worker_command(&exe, &tmp.0, &model_dir);
        assert_eq!(prod_cmd.get_program(), std::ffi::OsStr::new(SANDBOX_EXEC));
        assert_eq!(prod_cmd.get_current_dir(), Some(Path::new("/")));

        // Live end-to-end execution of our Rust test binary inside Seatbelt.
        let mut child = Command::new(SANDBOX_EXEC);
        child
            .arg("-p")
            .arg(&profile)
            .arg(&exe)
            .args([
                "--exact",
                "journal::embed_ipc::tests::macos_sandbox_exec_confines_worker_while_serving_unix_socket",
                "--test-threads=1",
            ])
            .env_clear()
            .env(RUNTIME_TELEMETRY_OFF.0, RUNTIME_TELEMETRY_OFF.1)
            .env("LC_ALL", "C")
            .env("FATFISH_TEST_SANDBOX_WORKER", &tmp.0)
            .current_dir("/")
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = child.spawn().unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let client = loop {
            if let Ok(c) = Client::connect(sock.clone()) {
                break c;
            }
            if let Ok(Some(status)) = child.try_wait() {
                let mut err = String::new();
                if let Some(mut stderr) = child.stderr.take() {
                    let _ = stderr.read_to_string(&mut err);
                }
                panic!("sandboxed worker exited early with {status:?}: {err}");
            }
            assert!(Instant::now() < deadline, "sandboxed worker did not bind");
            thread::sleep(Duration::from_millis(15));
        };

        assert_eq!(
            client.embed_query("sandboxed-query").unwrap(),
            FakeEncoder.embed_query("sandboxed-query").unwrap()
        );
        let status = child.wait().unwrap();
        assert_eq!(status.code(), Some(0));
        assert!(!sock.exists());
    }
}
