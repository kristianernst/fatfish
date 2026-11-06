//! EmbeddingGemma 2, text only, 256 dimensions.
//! Image, video and audio inputs are empty `[0, 512]` tensors.
//! The ONNX Runtime library is a pinned local file. Nothing is downloaded.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use ort::memory::Allocator;
use ort::session::Session;
use ort::value::Tensor;
use tokenizers::{Tokenizer, TruncationParams};

use super::hybrid::{
    Encoder, MODEL_ID, RUNTIME_TELEMETRY_OFF, runtime_library, runtime_telemetry_off,
};

const DIM: usize = 256;
const WIDE: usize = 768;
const FEATURES: usize = 512;
const MAX_TOKENS: usize = 512;

pub struct Gemma {
    tokenizer: Tokenizer,
    session: Mutex<Session>,
}

pub fn load(dir: &Path) -> Result<Gemma, String> {
    let lib = runtime_library(dir).ok_or_else(|| "onnx runtime is not installed".to_owned())?;
    init_runtime(&lib)?;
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
/// is already in the environment (FAT-5). `with_telemetry(false)` stays: it
/// is ONNX Runtime's API switch (`DisableTelemetryEvents`), but on 1.31 it
/// does not stop the runtime's own telemetry, which reads the variable.
pub(super) fn init_runtime(lib: &Path) -> Result<(), String> {
    runtime_telemetry_off(std::env::var_os(RUNTIME_TELEMETRY_OFF.0).as_deref())?;
    static READY: OnceLock<Result<(), String>> = OnceLock::new();
    READY
        .get_or_init(|| {
            let path = lib.display().to_string();
            match catch_unwind(AssertUnwindSafe(|| {
                ort::init_from(path)
                    .map(|builder| {
                        builder.with_telemetry(false).commit();
                    })
                    .map_err(|err| err.to_string())
            })) {
                Ok(result) => result.map(|_| ()),
                Err(_) => Err("onnx runtime failed to load".into()),
            }
        })
        .clone()
}

impl Encoder for Gemma {
    fn model_id(&self) -> &str {
        MODEL_ID
    }

    fn embed_document(&self, text: &str) -> Result<Vec<f32>, String> {
        self.embed(&format!("title: none | text: {text}"))
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
        self.embed(&format!("task: search result | query: {text}"))
    }
}

impl Gemma {
    fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        let encoding = self
            .tokenizer
            .encode(text, true)
            .map_err(|err| err.to_string())?;
        let ids: Vec<i64> = encoding.get_ids().iter().map(|id| i64::from(*id)).collect();
        let mask: Vec<i64> = encoding
            .get_attention_mask()
            .iter()
            .map(|value| i64::from(*value))
            .collect();
        let seq = i64::try_from(ids.len()).map_err(|_| "embedding input is too long")?;
        if seq == 0 {
            return Err("embedding input is empty".into());
        }
        let mut session = self.session.lock().map_err(|_| "embedding lock")?;
        let outputs = session
            .run(ort::inputs![
                "input_ids" => tensor_i64(seq, ids)?,
                "attention_mask" => tensor_i64(seq, mask)?,
                "image_features" => empty_features()?,
                "video_features" => empty_features()?,
                "audio_features" => empty_features()?,
            ])
            .map_err(|err| err.to_string())?;
        let (_, data) = outputs["sentence_embedding"]
            .try_extract_tensor::<f32>()
            .map_err(|err| err.to_string())?;
        if data.len() < WIDE {
            return Err("embedding output is short".into());
        }
        Ok(unit(&data[..DIM]))
    }
}

fn tensor_i64(seq: i64, data: Vec<i64>) -> Result<Tensor<i64>, String> {
    Tensor::from_array((vec![1, seq], data)).map_err(|err| err.to_string())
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
