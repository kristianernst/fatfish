//! Pinned EmbeddingGemma 2 model and ONNX Runtime SHA-256 verification, installation,
//! telemetry guard, and encoder loading.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use super::Journal;
use super::hybrid::Encoder;
use crate::storage::host::fill_random;

/// ONNX Runtime 1.31 has its own telemetry: at startup it writes a device id
/// and a ProcessInfo event (with this program's path) to
/// `~/.cache/Microsoft/DeveloperTools/.onnxruntime` and later tries to upload
/// them to Microsoft. `with_telemetry(false)` does not stop that; this
/// variable, set before the runtime starts, does. The `fatfish`
/// binary sets it first thing in `main`, and on the `embed --backfill` child.
pub const RUNTIME_TELEMETRY_OFF: (&str, &str) = ("ORT_DISABLE_TELEMETRY", "1");

/// Ok only when `value`, the current `ORT_DISABLE_TELEMETRY`, turns ONNX
/// Runtime telemetry off. The runtime is never loaded otherwise, so a caller
/// that forgot to set it gets bm25 only, not telemetry.
pub fn runtime_telemetry_off(value: Option<&std::ffi::OsStr>) -> Result<(), String> {
    let (name, off) = RUNTIME_TELEMETRY_OFF;
    if value.is_some_and(|value| value == off) {
        Ok(())
    } else {
        Err(format!(
            "onnx runtime telemetry is not off: set {name}={off} before fatfish starts"
        ))
    }
}

/// ONNX Runtime 1.31.0. 1.22 rejects EmbeddingGemma's GatherBlockQuantized.
/// Not stored in the repo.
pub const RUNTIME_PINS: &[(&str, &str)] = &[
    (
        "libonnxruntime.so",
        "469849977cb60744ea160927e1a3a0643fd4c55c0aff743251c6d293402e334e",
    ),
    (
        "libonnxruntime.dylib",
        "83973572676032b4ba9418afed0b51f45599d35bb4e4628ca8ae1954c8362e31",
    ),
];

pub const MODEL_FILES: &[(&str, &str)] = &[
    (
        "tokenizer.json",
        "4d777ef5bdc1aa36227abdfb77c3e49e7b9c892d16e1b6bda41c393504828be4",
    ),
    (
        "onnx/model_quantized.onnx",
        "d06edd601f851c633a2519304cbeb8dc6170d7ceb61b436625c17fb9b6e74953",
    ),
    (
        "onnx/model_quantized.onnx_data",
        "278a7ff1248c3618e4bd11a607fc54f7bdc7778854230f3956d3f86bd9db4f3b",
    ),
];

pub fn model_dir(key_file: &Path) -> PathBuf {
    key_file
        .parent()
        .unwrap_or(Path::new("."))
        .join("models")
        .join("embeddinggemma-2")
}

pub fn model_installed(dir: &Path) -> bool {
    MODEL_FILES.iter().all(|(name, _)| dir.join(name).is_file())
}

/// Verifies that `dir` is a real directory (not a symlink), owned by the
/// current effective UID or root, and not world-writable.
fn verify_dir_secure(dir: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(dir).map_err(|_| "pin_dir_missing".to_owned())?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("pin_dir_invalid".to_owned());
    }
    // SAFETY: geteuid has no preconditions and always succeeds.
    let uid = unsafe { libc::geteuid() };
    if meta.uid() != uid && meta.uid() != 0 {
        return Err("pin_dir_owner".to_owned());
    }
    if (meta.mode() & 0o002) != 0 {
        return Err("pin_dir_world_writable".to_owned());
    }
    Ok(())
}

/// Verifies SHA-256 of every pinned model file once at startup, rejecting
/// symlinks, non-regular files, unexpected owners, and world-writable paths.
pub fn verify_model_pins(dir: &Path) -> Result<(), String> {
    verify_dir_secure(dir)
        .map_err(|_| "model directory failed security verification".to_owned())?;
    for (name, pin) in MODEL_FILES {
        let path = dir.join(name);
        if let Some(parent) = path.parent()
            && parent != dir
        {
            verify_dir_secure(parent).map_err(|_| {
                format!("model file {name} parent directory failed security verification")
            })?;
        }
        if verify_file_pin(&path, pin).is_err() {
            return Err(format!(
                "model file {name} does not match the pinned sha256"
            ));
        }
    }
    Ok(())
}

/// Verifies the ONNX Runtime shared library at `path` against its pinned SHA-256
/// using `O_NOFOLLOW`, regular-file `fstat`, owner, and non-world-writable checks.
pub fn verify_runtime_pin(path: &Path) -> Result<(), String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "runtime path is invalid".to_owned())?;
    let pin = runtime_pin(name).ok_or_else(|| format!("runtime file {name} has no pin"))?;
    verify_file_pin(path, pin)
        .map_err(|_| format!("runtime file {name} does not match the pinned sha256"))
}

pub fn runtime_file() -> &'static str {
    if cfg!(target_os = "macos") {
        "libonnxruntime.dylib"
    } else {
        "libonnxruntime.so"
    }
}

pub fn runtime_dir(key_file: &Path) -> PathBuf {
    key_file
        .parent()
        .unwrap_or(Path::new("."))
        .join("models")
        .join("onnxruntime")
}

/// `model_dir` is the embeddinggemma directory. The library is the sibling
/// `onnxruntime` directory, or `FATFISH_ORT_LIB` when that file matches a pin.
pub fn runtime_library(model_dir: &Path) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("FATFISH_ORT_LIB") {
        let path = PathBuf::from(path);
        return verify_runtime_pin(&path).is_ok().then_some(path);
    }
    let name = runtime_file();
    let rt_dir = model_dir
        .parent()
        .unwrap_or(Path::new("."))
        .join("onnxruntime");
    verify_dir_secure(&rt_dir).ok()?;
    let installed = rt_dir.join(name);
    verify_runtime_pin(&installed).is_ok().then_some(installed)
}

pub fn embedding_runtime(model_dir: &Path) -> bool {
    runtime_library(model_dir).is_some()
}

/// 64 KiB streaming copy buffer so installing the ~346 MiB model never buffers whole files in RAM.
const STREAM_CHUNK_BYTES: usize = 64 * 1024;

pub fn install_runtime(dest_dir: &Path, source: &Path) -> Result<(), String> {
    let name = source
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if name != runtime_file() {
        return Err(format!("runtime file must be named {}", runtime_file()));
    }
    let pin = runtime_pin(name).ok_or_else(|| format!("runtime file {name} has no pin"))?;
    let mut src = File::open(source).map_err(|_| format!("runtime file {name} is missing"))?;
    let created_root = shallowest_missing(dest_dir);
    private_dirs(dest_dir).map_err(|_| "runtime_install_failed".to_owned())?;
    let to = dest_dir.join(name);
    let result = (|| -> Result<(), String> {
        let tmp = stream_stage_verified(
            &mut src,
            dest_dir,
            &to,
            0o755,
            pin,
            "runtime",
            name,
            "runtime_install_failed",
        )?;
        publish_staged(&tmp, &to, "runtime_install_failed")
    })();
    if result.is_err()
        && let Some(root) = created_root
    {
        let _ = fs::remove_dir_all(root);
    }
    result
}

pub fn install_model(dest: &Path, source: &Path) -> Result<(), String> {
    install_pinned(dest, source, MODEL_FILES)
}

pub(crate) fn install_pinned(
    dest: &Path,
    source: &Path,
    files: &[(&str, &str)],
) -> Result<(), String> {
    // Open every source file before touching `dest` so a missing file never creates dirs or temps.
    let mut sources = Vec::with_capacity(files.len());
    for &(name, pin) in files {
        let file =
            File::open(source.join(name)).map_err(|_| format!("model file {name} is missing"))?;
        sources.push((name, pin, file));
    }
    let created_root = shallowest_missing(dest);
    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(sources.len());
    let result = (|| -> Result<(), String> {
        for (name, pin, mut src) in sources {
            let to = dest.join(name);
            let parent = to
                .parent()
                .ok_or_else(|| "model_install_failed".to_owned())?;
            private_dirs(parent).map_err(|_| "model_install_failed".to_owned())?;
            let tmp = stream_stage_verified(
                &mut src,
                parent,
                &to,
                0o600,
                pin,
                "model",
                name,
                "model_install_failed",
            )?;
            staged.push((tmp, to));
        }
        for (tmp, to) in &staged {
            publish_staged(tmp, to, "model_install_failed")?;
        }
        Ok(())
    })();
    if result.is_err() {
        for (tmp, _) in staged {
            let _ = fs::remove_file(tmp);
        }
        if let Some(root) = created_root {
            let _ = fs::remove_dir_all(root);
        }
    }
    result
}

/// Streams `src` in 64 KiB chunks into a fresh `O_NOFOLLOW | O_EXCL` temp file in `parent`
/// while computing SHA-256 over the exact bytes written, syncs it, and checks `pin`.
/// Cleans up the temp file on any error.
#[allow(clippy::too_many_arguments)]
fn stream_stage_verified(
    src: &mut File,
    parent: &Path,
    dest: &Path,
    mode: u32,
    pin: &str,
    kind: &str,
    name: &str,
    io_err: &str,
) -> Result<PathBuf, String> {
    if let Ok(meta) = fs::symlink_metadata(dest)
        && meta.file_type().is_symlink()
    {
        return Err(io_err.to_owned());
    }
    let mut nonce = [0u8; 8];
    fill_random(&mut nonce).map_err(|_| io_err.to_owned())?;
    let tmp = parent.join(format!(
        ".fatfish-install.{}.{:016x}",
        std::process::id(),
        u64::from_ne_bytes(nonce)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)
        .map_err(|_| io_err.to_owned())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
    let outcome = (|| -> Result<(), String> {
        loop {
            let n = match src.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return Err(io_err.to_owned()),
            };
            hasher.update(&buf[..n]);
            file.write_all(&buf[..n]).map_err(|_| io_err.to_owned())?;
        }
        file.sync_all().map_err(|_| io_err.to_owned())?;
        if hex(&hasher.finalize()) != pin {
            return Err(format!(
                "{kind} file {name} does not match the pinned sha256"
            ));
        }
        Ok(())
    })();
    if let Err(err) = outcome {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(tmp)
}

/// Atomically publishes `tmp` over `dest` via `rename(2)` (replacing the directory entry
/// without truncating any mapped existing inode, avoiding `SIGBUS` on `libonnxruntime`) and
/// fsyncs the parent directory.
fn publish_staged(tmp: &Path, dest: &Path, io_err: &str) -> Result<(), String> {
    if let Ok(meta) = fs::symlink_metadata(dest)
        && meta.file_type().is_symlink()
    {
        let _ = fs::remove_file(tmp);
        return Err(io_err.to_owned());
    }
    if fs::rename(tmp, dest).is_err() {
        let _ = fs::remove_file(tmp);
        return Err(io_err.to_owned());
    }
    if let Some(parent) = dest.parent() {
        let _ = File::open(parent).and_then(|d| d.sync_all());
    }
    Ok(())
}

fn shallowest_missing(dir: &Path) -> Option<PathBuf> {
    let mut missing = None;
    let mut cur = dir;
    while fs::symlink_metadata(cur).is_err() {
        missing = Some(cur.to_path_buf());
        match cur.parent() {
            Some(p) if !p.as_os_str().is_empty() => cur = p,
            _ => break,
        }
    }
    missing
}

/// Search and context load the installed model only when there are vectors
/// to rank. Nothing is loaded here.
pub fn attach_installed_model(journal: &Journal, key_file: &Path) {
    journal.embed.borrow_mut().model_dir = Some(model_dir(key_file));
}

#[cfg(feature = "embed-ort")]
pub fn load_installed_encoder(dir: &Path) -> Result<Arc<dyn Encoder>, String> {
    if super::embed_ipc::circuit_is_open(dir) {
        return Err("embed_ipc_circuit_open".into());
    }
    if let Some(client) = super::embed_ipc::connect_or_start_for_model(dir) {
        return Ok(Arc::new(client));
    }
    if super::embed_ipc::circuit_is_open(dir) {
        return Err("embed_ipc_circuit_open".into());
    }
    load_gemma(dir).map(|encoder| Arc::new(encoder) as Arc<dyn Encoder>)
}

/// Interactive query encoder loader: waits at most 200 ms for a cold embed worker
/// before returning `embed_ipc_warming` so search falls back to BM25 immediately
/// while the detached worker warms in the background (without loading ORT in-process
/// or tripping the 60s circuit breaker).
#[cfg(feature = "embed-ort")]
pub(super) fn load_query_encoder(dir: &Path) -> Result<Arc<dyn Encoder>, String> {
    if super::embed_ipc::circuit_is_open(dir) {
        return Err("embed_ipc_circuit_open".into());
    }
    match super::embed_ipc::connect_or_start_for_query(dir) {
        super::embed_ipc::WorkerConnect::Ready(client) => Ok(Arc::new(client)),
        super::embed_ipc::WorkerConnect::Warming => Err("embed_ipc_warming".into()),
        super::embed_ipc::WorkerConnect::Unavailable => {
            if super::embed_ipc::circuit_is_open(dir) {
                return Err("embed_ipc_circuit_open".into());
            }
            load_gemma(dir).map(|encoder| Arc::new(encoder) as Arc<dyn Encoder>)
        }
    }
}

#[cfg(not(feature = "embed-ort"))]
pub fn load_installed_encoder(_dir: &Path) -> Result<Arc<dyn Encoder>, String> {
    Err("embeddings unavailable on this build".into())
}

#[cfg(not(feature = "embed-ort"))]
pub(super) fn load_query_encoder(_dir: &Path) -> Result<Arc<dyn Encoder>, String> {
    Err("embeddings unavailable on this build".into())
}

#[cfg(feature = "embed-ort")]
pub(super) fn load_gemma(dir: &Path) -> Result<super::gemma::Gemma, String> {
    if !model_installed(dir) {
        return Err("embedding model is not installed".into());
    }
    let lib = runtime_library(dir).ok_or_else(|| "onnx runtime is not installed".to_owned())?;
    super::gemma::load(dir, &lib)
}

fn runtime_pin(name: &str) -> Option<&'static str> {
    RUNTIME_PINS
        .iter()
        .find(|(file, _)| *file == name)
        .map(|(_, pin)| *pin)
}

/// 1 MiB streaming buffer so verifying the ~346 MiB model does not allocate its full size.
const HASH_CHUNK_BYTES: usize = 1024 * 1024;

/// Opens `path` without following symlinks (`O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC`),
/// `fstat`s the exact open file descriptor to confirm it is a regular file owned by
/// the current effective UID or root and not world-writable, then streams SHA-256
/// directly from that same descriptor (TOCTOU-free).
fn verify_file_pin(path: &Path, pin: &str) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "pin_open_failed".to_owned())?;
    let meta = file.metadata().map_err(|_| "pin_stat_failed".to_owned())?;
    if !meta.is_file() {
        return Err("pin_not_regular_file".to_owned());
    }
    // SAFETY: geteuid has no preconditions and always succeeds.
    let uid = unsafe { libc::geteuid() };
    if meta.uid() != uid && meta.uid() != 0 {
        return Err("pin_owner_mismatch".to_owned());
    }
    if (meta.mode() & 0o002) != 0 {
        return Err("pin_world_writable".to_owned());
    }
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; HASH_CHUNK_BYTES];
    loop {
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return Err("pin_read_failed".to_owned()),
        };
        hasher.update(&buf[..n]);
    }
    if hex(&hasher.finalize()) == pin {
        Ok(())
    } else {
        Err("pin_hash_mismatch".to_owned())
    }
}

#[cfg(test)]
pub(super) fn file_matches_pin(path: &Path, pin: &str) -> bool {
    verify_file_pin(path, pin).is_ok()
}

/// Missing dirs are made 0700: these live under the key's folder, and an install before
/// `fatfish init` must not leave that folder open to others.
fn private_dirs(dir: &Path) -> std::io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

fn hex(bytes: &[u8]) -> String {
    const NIBBLE: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(NIBBLE[(byte >> 4) as usize] as char);
        out.push(NIBBLE[(byte & 0xf) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn install_pinned_streams_multi_chunk_replaces_inode_atomically_and_refuses_symlinks() {
        let root = std::env::temp_dir().join(format!(
            "fatfish-install-atomic-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let src = root.join("src");
        let dest = root.join("dest");
        fs::create_dir_all(src.join("onnx")).unwrap();

        // Span multiple 64 KiB chunks.
        let payload_a: Vec<u8> = (0..(STREAM_CHUNK_BYTES * 3 + 137))
            .map(|i| (i % 251) as u8)
            .collect();
        let payload_b = b"second-file-content".to_vec();
        let pin_a = hex(&Sha256::digest(&payload_a));
        let pin_b = hex(&Sha256::digest(&payload_b));
        fs::write(src.join("onnx/weights.bin"), &payload_a).unwrap();
        fs::write(src.join("tok.json"), &payload_b).unwrap();

        let files = [
            ("onnx/weights.bin", pin_a.as_str()),
            ("tok.json", pin_b.as_str()),
        ];
        install_pinned(&dest, &src, &files).unwrap();
        let target = dest.join("onnx/weights.bin");
        assert_eq!(fs::read(&target).unwrap(), payload_a);
        assert_eq!(fs::symlink_metadata(&target).unwrap().mode() & 0o777, 0o600);
        let ino_first = fs::symlink_metadata(&target).unwrap().ino();

        // Re-install replaces via atomic rename (new inode, never in-place truncate).
        install_pinned(&dest, &src, &files).unwrap();
        let ino_second = fs::symlink_metadata(&target).unwrap().ino();
        assert_ne!(
            ino_first, ino_second,
            "atomic rename must allocate new inode"
        );

        // Second file hash mismatch must leave existing installed files untouched and no temp files.
        let bad_files = [
            ("onnx/weights.bin", pin_a.as_str()),
            (
                "tok.json",
                "0000000000000000000000000000000000000000000000000000000000000000",
            ),
        ];
        let err = install_pinned(&dest, &src, &bad_files).unwrap_err();
        assert!(err.contains("sha256"), "{err}");
        assert_eq!(
            fs::symlink_metadata(&target).unwrap().ino(),
            ino_second,
            "failed multi-file install must not publish partial replacements"
        );
        for dir in [&dest, &dest.join("onnx")] {
            for entry in fs::read_dir(dir).unwrap() {
                let name = entry.unwrap().file_name();
                assert!(
                    !name.to_string_lossy().starts_with(".fatfish-install."),
                    "stale install temp left behind: {name:?}"
                );
            }
        }

        // Symlink at destination is refused without clobbering its target.
        let victim = root.join("victim");
        fs::write(&victim, b"preserve-me").unwrap();
        fs::remove_file(dest.join("tok.json")).unwrap();
        std::os::unix::fs::symlink(&victim, dest.join("tok.json")).unwrap();
        assert!(install_pinned(&dest, &src, &files).is_err());
        assert_eq!(fs::read(&victim).unwrap(), b"preserve-me");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn pin_verification_rejects_symlinks_world_writable_and_non_regular_files() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!(
            "fatfish-pin-hardening-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let secure_dir = root.join("model");
        fs::create_dir_all(&secure_dir).unwrap();
        fs::set_permissions(&secure_dir, fs::Permissions::from_mode(0o700)).unwrap();

        let payload = b"pinned-artifact-bytes";
        let pin = hex(&Sha256::digest(payload));
        let real_file = secure_dir.join("artifact.bin");
        fs::write(&real_file, payload).unwrap();
        fs::set_permissions(&real_file, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(verify_file_pin(&real_file, &pin).is_ok());

        // Symlink to a matching file is refused via O_NOFOLLOW.
        let link = secure_dir.join("link.bin");
        std::os::unix::fs::symlink(&real_file, &link).unwrap();
        assert!(verify_file_pin(&link, &pin).is_err());

        // World-writable file is refused even when SHA-256 matches.
        let ww = secure_dir.join("world-writable.bin");
        fs::write(&ww, payload).unwrap();
        fs::set_permissions(&ww, fs::Permissions::from_mode(0o666)).unwrap();
        assert_eq!(verify_file_pin(&ww, &pin), Err("pin_world_writable".into()));

        // Non-regular file (directory and FIFO) is refused without hanging.
        assert_eq!(
            verify_file_pin(&secure_dir, &pin),
            Err("pin_not_regular_file".into())
        );
        let fifo = secure_dir.join("pipe.bin");
        let fifo_c = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: valid NUL-terminated path for mkfifo inside our test temp dir.
        assert_eq!(unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) }, 0);
        assert_eq!(
            verify_file_pin(&fifo, &pin),
            Err("pin_not_regular_file".into())
        );

        // World-writable or symlinked model/runtime directory is refused.
        let ww_dir = root.join("ww-dir");
        fs::create_dir_all(&ww_dir).unwrap();
        fs::set_permissions(&ww_dir, fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(
            verify_dir_secure(&ww_dir),
            Err("pin_dir_world_writable".into())
        );
        assert!(verify_model_pins(&ww_dir).is_err());

        let link_dir = root.join("link-dir");
        std::os::unix::fs::symlink(&secure_dir, &link_dir).unwrap();
        assert_eq!(verify_dir_secure(&link_dir), Err("pin_dir_invalid".into()));
        assert!(verify_model_pins(&link_dir).is_err());

        // verify_runtime_pin rejects unknown filename, symlink, and bad hash.
        assert!(verify_runtime_pin(&real_file).is_err());
        let rt_path = secure_dir.join(runtime_file());
        fs::write(&rt_path, b"not-the-pinned-ort").unwrap();
        fs::set_permissions(&rt_path, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(verify_runtime_pin(&rt_path).is_err());
        let rt_link = root.join(runtime_file());
        std::os::unix::fs::symlink(&rt_path, &rt_link).unwrap();
        assert!(verify_runtime_pin(&rt_link).is_err());

        let _ = fs::remove_dir_all(&root);
    }
}
