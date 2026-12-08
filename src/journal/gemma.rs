//! EmbeddingGemma 2, text only, 256 dimensions.
//! Image, video and audio inputs are empty `[0, 512]` tensors.
//! The ONNX Runtime library and model files are pinned local files verified
//! once at startup. Nothing is downloaded.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Mutex;

use ort::memory::Allocator;
use ort::session::Session;
use ort::value::Tensor;
use tokenizers::{Tokenizer, TruncationParams};

use super::hybrid::{Encoder, MODEL_ID};
use super::install::{RUNTIME_TELEMETRY_OFF, runtime_telemetry_off, verify_model_pins};

const DIM: usize = 256;
const WIDE: usize = 768;
const FEATURES: usize = 512;
const MAX_TOKENS: usize = 512;
const MAX_BATCH: usize = 16;

pub struct Gemma {
    tokenizer: Tokenizer,
    session: Mutex<Session>,
}

/// Loads EmbeddingGemma 2 from `dir` using an already pin-verified ONNX Runtime library `lib`.
pub fn load(dir: &Path, lib: &Path) -> Result<Gemma, String> {
    verify_model_pins(dir)?;
    init_runtime(lib)?;
    let mut tokenizer =
        Tokenizer::from_file(dir.join("tokenizer.json")).map_err(|err| err.to_string())?;
    let truncation = TruncationParams {
        max_length: MAX_TOKENS,
        ..TruncationParams::default()
    };
    tokenizer
        .with_truncation(Some(truncation))
        .map_err(|err| err.to_string())?;
    let session = Session::builder()
        .map_err(|err| err.to_string())?
        .with_intra_threads(1)
        .map_err(|err| err.to_string())?
        .commit_from_file(dir.join("onnx/model_quantized.onnx"))
        .map_err(|err| err.to_string())?;
    Ok(Gemma {
        tokenizer,
        session: Mutex::new(session),
    })
}

/// Refuses before the library is opened unless `ORT_DISABLE_TELEMETRY=1`
/// is already in the environment. `with_telemetry(false)` stays: it
/// is ONNX Runtime's API switch (`DisableTelemetryEvents`), but on 1.31 it
/// does not stop the runtime's own telemetry, which reads the variable.
///
/// Only successful initialization is cached so transient load failures (e.g.
/// runtime installed or repaired later in a long-lived `fatfish rpc` process)
/// are retried rather than permanently wedging semantic search.
pub(super) fn init_runtime(lib: &Path) -> Result<(), String> {
    runtime_telemetry_off(std::env::var_os(RUNTIME_TELEMETRY_OFF.0).as_deref())?;
    static READY: Mutex<bool> = Mutex::new(false);
    init_once_ok(&READY, || {
        let path = lib.display().to_string();
        match catch_unwind(AssertUnwindSafe(|| {
            ort::init_from(path)
                .map(|builder| {
                    builder.with_telemetry(false).commit();
                })
                .map_err(|err| err.to_string())
        })) {
            Ok(result) => result,
            Err(_) => Err("onnx runtime failed to load".into()),
        }
    })
}

fn init_once_ok(
    ready: &Mutex<bool>,
    init: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let mut guard = ready.lock().unwrap_or_else(|e| e.into_inner());
    if *guard {
        return Ok(());
    }
    init()?;
    *guard = true;
    Ok(())
}

impl Encoder for Gemma {
    fn model_id(&self) -> &str {
        MODEL_ID
    }

    fn embed_document(&self, text: &str) -> Result<Vec<f32>, String> {
        let mut out = self.embed_batch(&[format!("title: none | text: {text}")])?;
        out.pop().ok_or_else(|| "embedding output is empty".into())
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
        let mut out = self.embed_batch(&[format!("task: search result | query: {text}")])?;
        out.pop().ok_or_else(|| "embedding output is empty".into())
    }

    fn embed_documents(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, String> {
        let mut out = Vec::with_capacity(texts.len());
        for chunk in texts.chunks(MAX_BATCH) {
            let formatted: Vec<String> = chunk
                .iter()
                .map(|t| format!("title: none | text: {t}"))
                .collect();
            out.extend(self.embed_batch(&formatted)?);
        }
        Ok(out)
    }
}

impl Gemma {
    /// Batched `[B, seq]` (`B = 1..=16`) ONNX inference with right-padding and attention mask.
    pub fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        let batch = texts.len();
        if batch == 0 || batch > MAX_BATCH {
            return Err("embedding batch size out of range".into());
        }
        let mut encoded = Vec::with_capacity(batch);
        let mut max_seq = 0usize;
        for text in texts {
            let enc = self
                .tokenizer
                .encode(text.as_str(), true)
                .map_err(|err| err.to_string())?;
            let len = enc.get_ids().len();
            if len == 0 {
                return Err("embedding input is empty".into());
            }
            if len > max_seq {
                max_seq = len;
            }
            encoded.push(enc);
        }
        let seq = i64::try_from(max_seq).map_err(|_| "embedding input is too long")?;
        let mut ids = vec![0i64; batch * max_seq];
        let mut mask = vec![0i64; batch * max_seq];
        for (row, enc) in encoded.iter().enumerate() {
            let base = row * max_seq;
            for (col, (&id, &m)) in enc
                .get_ids()
                .iter()
                .zip(enc.get_attention_mask().iter())
                .enumerate()
            {
                ids[base + col] = i64::from(id);
                mask[base + col] = i64::from(m);
            }
        }
        let mut session = self.session.lock().map_err(|_| "embedding lock")?;
        let outputs = session
            .run(ort::inputs![
                "input_ids" => tensor_i64(batch as i64, seq, ids)?,
                "attention_mask" => tensor_i64(batch as i64, seq, mask)?,
                "image_features" => empty_features()?,
                "video_features" => empty_features()?,
                "audio_features" => empty_features()?,
            ])
            .map_err(|err| err.to_string())?;
        let (_, data) = outputs["sentence_embedding"]
            .try_extract_tensor::<f32>()
            .map_err(|err| err.to_string())?;
        if data.len() < batch * WIDE {
            return Err("embedding output is short".into());
        }
        let mut result = Vec::with_capacity(batch);
        for row in 0..batch {
            let start = row * WIDE;
            result.push(unit(&data[start..start + DIM]));
        }
        Ok(result)
    }
}

fn tensor_i64(batch: i64, seq: i64, data: Vec<i64>) -> Result<Tensor<i64>, String> {
    Tensor::from_array((vec![batch, seq], data)).map_err(|err| err.to_string())
}

fn empty_features() -> Result<Tensor<f32>, String> {
    // `from_array` rejects a 0-length axis. The text-only graph still wants
    // `[0, 512]`, which `CreateTensorAsOrtValue` accepts.
    Tensor::<f32>::new(&Allocator::default(), [0usize, FEATURES]).map_err(|err| err.to_string())
}

fn unit(wide: &[f32]) -> Vec<f32> {
    let mut values = wide.to_vec();
    let mut norm = values.iter().map(|value| value * value).sum::<f32>().sqrt();
    if norm == 0.0 {
        norm = 1.0;
    }
    for value in &mut values {
        *value /= norm;
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_once_ok_retries_after_transient_error_and_caches_success() {
        let flag = Mutex::new(false);
        let mut calls = 0usize;

        let first = init_once_ok(&flag, || {
            calls += 1;
            Err("transient load failure".into())
        });
        assert_eq!(first, Err("transient load failure".into()));
        assert_eq!(calls, 1);

        let second = init_once_ok(&flag, || {
            calls += 1;
            Ok(())
        });
        assert_eq!(second, Ok(()));
        assert_eq!(calls, 2);

        let third = init_once_ok(&flag, || {
            calls += 1;
            Err("must not run after success is cached".into())
        });
        assert_eq!(third, Ok(()));
        assert_eq!(calls, 2);
    }
}
