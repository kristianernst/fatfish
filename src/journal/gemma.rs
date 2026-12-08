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

fn intra_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, 4))
        .unwrap_or(2)
}

/// Formats an EmbeddingGemma document prompt (`title: {title} | text: {text}`),
/// sanitizing control characters, whitespace, and delimiter pipes from `title`
/// and falling back to `title: none | text: {text}` when absent or empty.
pub fn format_document_prompt(title: Option<&str>, text: &str) -> String {
    match title.and_then(sanitize_title) {
        Some(clean) => format!("title: {clean} | text: {text}"),
        None => format!("title: none | text: {text}"),
    }
}

fn sanitize_title(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_control() || ch.is_whitespace() || ch == '|' {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
    }
    (!out.is_empty()).then_some(out)
}

/// Sorts indices by input length before chunking by `max_batch` so short notes
/// are not padded to the length of long documents, then scatters results back
/// into the original caller order.
fn batch_sorted_by_length<T, F>(
    texts: &[&str],
    max_batch: usize,
    mut run_chunk: F,
) -> Result<Vec<T>, String>
where
    F: FnMut(&[&str]) -> Result<Vec<T>, String>,
{
    if texts.is_empty() {
        return Ok(Vec::new());
    }
    if texts.len() <= max_batch {
        return run_chunk(texts);
    }
    let mut order: Vec<usize> = (0..texts.len()).collect();
    order.sort_by_key(|&idx| texts[idx].len());
    let mut out: Vec<Option<T>> = (0..texts.len()).map(|_| None).collect();
    let mut chunk_texts: Vec<&str> = Vec::with_capacity(max_batch);
    for chunk_indices in order.chunks(max_batch) {
        chunk_texts.clear();
        for &idx in chunk_indices {
            chunk_texts.push(texts[idx]);
        }
        let vecs = run_chunk(&chunk_texts)?;
        if vecs.len() != chunk_indices.len() {
            return Err("embedding output length mismatch".into());
        }
        for (&idx, vec) in chunk_indices.iter().zip(vecs.into_iter()) {
            out[idx] = Some(vec);
        }
    }
    out.into_iter()
        .map(|slot| slot.ok_or_else(|| "embedding output is empty".into()))
        .collect()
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
        .with_intra_threads(intra_threads())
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
        self.embed_document_titled(None, text)
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
        let mut out = self.embed_batch(&[format!("task: search result | query: {text}")])?;
        out.pop().ok_or_else(|| "embedding output is empty".into())
    }

    fn embed_documents(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, String> {
        batch_sorted_by_length(texts, MAX_BATCH, |chunk| {
            let formatted: Vec<String> = chunk
                .iter()
                .map(|t| format_document_prompt(None, t))
                .collect();
            self.embed_batch(&formatted)
        })
    }
}

impl Gemma {
    /// Encodes a single document with an optional sanitized title prompt.
    pub fn embed_document_titled(
        &self,
        title: Option<&str>,
        text: &str,
    ) -> Result<Vec<f32>, String> {
        let mut out = self.embed_batch(&[format_document_prompt(title, text)])?;
        out.pop().ok_or_else(|| "embedding output is empty".into())
    }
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

    #[test]
    fn intra_threads_is_clamped_between_one_and_four() {
        let threads = intra_threads();
        assert!((1..=4).contains(&threads), "threads={threads}");
    }

    #[test]
    fn format_document_prompt_sanitizes_title_and_falls_back_to_none() {
        assert_eq!(
            format_document_prompt(None, "rotate token"),
            "title: none | text: rotate token"
        );
        assert_eq!(
            format_document_prompt(Some(""), "rotate token"),
            "title: none | text: rotate token"
        );
        assert_eq!(
            format_document_prompt(Some("  \t\n | \r "), "rotate token"),
            "title: none | text: rotate token"
        );
        assert_eq!(
            format_document_prompt(Some("  OAuth\nRefresh | Notes\t"), "rotate token"),
            "title: OAuth Refresh Notes | text: rotate token"
        );
    }

    #[test]
    fn batch_sorted_by_length_groups_similar_lengths_and_scatters_in_original_order() {
        let long_a = "x".repeat(400);
        let long_b = "y".repeat(380);
        let med = "m".repeat(80);
        let inputs: Vec<&str> = vec![
            long_a.as_str(),
            "a1",
            med.as_str(),
            "a2",
            long_b.as_str(),
            "a3",
            "a4",
        ];
        let mut seen_batches: Vec<Vec<usize>> = Vec::new();
        let out = batch_sorted_by_length(&inputs, 3, |chunk| {
            seen_batches.push(chunk.iter().map(|s| s.len()).collect());
            Ok(chunk.iter().map(|s| (*s).to_owned()).collect())
        })
        .unwrap();

        // Output order matches input order verbatim.
        assert_eq!(
            out,
            inputs.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>()
        );
        // Chunks are grouped in ascending length order (short notes never padded to long_a).
        assert_eq!(
            seen_batches,
            vec![vec![2, 2, 2], vec![2, 80, 380], vec![400]]
        );
        assert!(
            batch_sorted_by_length::<String, _>(&[], 16, |_| Ok(vec![]))
                .unwrap()
                .is_empty()
        );
    }
}
