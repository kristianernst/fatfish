//! Pinned EmbeddingGemma 2 model and ONNX Runtime SHA-256 verification, installation,
//! telemetry guard, and encoder loading.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use super::Journal;
use super::hybrid::Encoder;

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

/// Verifies SHA-256 of every pinned model file once at startup.
pub fn verify_model_pins(dir: &Path) -> Result<(), String> {
    for (name, pin) in MODEL_FILES {
        let path = dir.join(name);
        if !file_matches_pin(&path, pin) {
            return Err(format!(
                "model file {name} does not match the pinned sha256"
            ));
        }
    }
    Ok(())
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
        let name = path.file_name().and_then(|name| name.to_str())?;
        let pin = runtime_pin(name)?;
        return file_matches_pin(&path, pin).then_some(path);
    }
    let name = runtime_file();
    let pin = runtime_pin(name)?;
    let installed = model_dir
        .parent()
        .unwrap_or(Path::new("."))
        .join("onnxruntime")
        .join(name);
    file_matches_pin(&installed, pin).then_some(installed)
}

pub fn embedding_runtime(model_dir: &Path) -> bool {
    runtime_library(model_dir).is_some()
}

pub fn install_runtime(dest_dir: &Path, source: &Path) -> Result<(), String> {
    let name = source
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if name != runtime_file() {
        return Err(format!("runtime file must be named {}", runtime_file()));
    }
    let pin = runtime_pin(name).ok_or_else(|| format!("runtime file {name} has no pin"))?;
    let bytes = fs::read(source).map_err(|_| format!("runtime file {name} is missing"))?;
    if hex(&Sha256::digest(&bytes)) != pin {
        return Err(format!(
            "runtime file {name} does not match the pinned sha256"
        ));
    }
    private_dirs(dest_dir).map_err(|_| "runtime_install_failed".to_owned())?;
    let to = dest_dir.join(name);
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o755)
        .open(&to)
        .map_err(|_| "runtime_install_failed".to_owned())?;
    file.write_all(&bytes)
        .and_then(|()| file.sync_all())
        .map_err(|_| "runtime_install_failed".to_owned())?;
    Ok(())
}

pub fn install_model(dest: &Path, source: &Path) -> Result<(), String> {
    install_pinned(dest, source, MODEL_FILES)
}

pub(crate) fn install_pinned(
    dest: &Path,
    source: &Path,
    files: &[(&str, &str)],
) -> Result<(), String> {
    for (name, pin) in files {
        let bytes =
            fs::read(source.join(name)).map_err(|_| format!("model file {name} is missing"))?;
        if hex(&Sha256::digest(&bytes)) != *pin {
            return Err(format!(
                "model file {name} does not match the pinned sha256"
            ));
        }
        let to = dest.join(name);
        if let Some(parent) = to.parent() {
            private_dirs(parent).map_err(|_| "model_install_failed".to_owned())?;
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&to)
            .map_err(|_| "model_install_failed".to_owned())?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|_| "model_install_failed".to_owned())?;
    }
    Ok(())
}

/// Search and context load the installed model only when there are vectors
/// to rank. Nothing is loaded here.
pub fn attach_installed_model(journal: &Journal, key_file: &Path) {
    journal.embed.borrow_mut().model_dir = Some(model_dir(key_file));
}

#[cfg(feature = "embed-ort")]
pub fn load_installed_encoder(dir: &Path) -> Result<Arc<dyn Encoder>, String> {
    load_installed_result(dir)
}

#[cfg(not(feature = "embed-ort"))]
pub fn load_installed_encoder(_dir: &Path) -> Result<Arc<dyn Encoder>, String> {
    Err("embeddings unavailable on this build".into())
}

#[cfg(feature = "embed-ort")]
pub(super) fn load_installed_result(dir: &Path) -> Result<Arc<dyn Encoder>, String> {
    if let Some(client) = super::embed_ipc::try_connect_for_model(dir) {
        return Ok(Arc::new(client));
    }
    load_gemma(dir).map(|encoder| Arc::new(encoder) as Arc<dyn Encoder>)
}

pub(super) fn load_installed(dir: &Path) -> Option<Arc<dyn Encoder>> {
    #[cfg(feature = "embed-ort")]
    {
        if let Some(client) = super::embed_ipc::try_connect_for_model(dir) {
            return Some(Arc::new(client));
        }
        if !model_installed(dir) || runtime_library(dir).is_none() {
            return None;
        }
        load_gemma(dir)
            .ok()
            .map(|encoder| Arc::new(encoder) as Arc<dyn Encoder>)
    }
    #[cfg(not(feature = "embed-ort"))]
    {
        let _ = dir;
        None
    }
}

#[cfg(feature = "embed-ort")]
pub(super) fn load_gemma(dir: &Path) -> Result<super::gemma::Gemma, String> {
    super::gemma::load(dir)
}

fn runtime_pin(name: &str) -> Option<&'static str> {
    RUNTIME_PINS
        .iter()
        .find(|(file, _)| *file == name)
        .map(|(_, pin)| *pin)
}

fn file_matches_pin(path: &Path, pin: &str) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    hex(&Sha256::digest(&bytes)) == pin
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
