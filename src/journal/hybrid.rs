//! Embeddings beside bm25. `fatfish embed --backfill` encodes stored text;
//! capture never loads the model. Format 6 stores 256-d symmetric `int8`
//! vectors (`260 B`) in a `WITHOUT ROWID` table keyed by `(workspace_id,
//! payload_id)`. Hybrid search centers the corpus cone, calibrates query-local
//! robust z-scores against a size-aware extreme-value gate, and fuses bm25 and
//! dense ranks with smooth RRF plus a gentle recency tie-breaker.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::compact::Columns;
use super::*;

pub const MODEL_ID: &str = "embeddinggemma-2-int8-256";

/// ONNX Runtime 1.31 has its own telemetry: at startup it writes a device id
/// and a ProcessInfo event (with this program's path) to
/// `~/.cache/Microsoft/DeveloperTools/.onnxruntime` and later tries to upload
/// them to Microsoft. `with_telemetry(false)` does not stop that; this
/// variable, set before the runtime starts, does (FAT-5). The `fatfish`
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
pub const DIM: usize = 256;
/// Format 6 symmetric `int8` blob: 4-byte LE `f32` scale + 256 `i8` lanes.
pub const VEC_I8_BYTES: usize = 4 + DIM;
/// Format 5 legacy `f32` blob: 256 LE `f32` lanes.
const VEC_F32_BYTES: usize = DIM * 4;
/// Smooth RRF smoothing parameter (no rank-0/1-2 cliff bonuses).
const RRF_K: f64 = 60.0;
/// Bounded exponential recency tie-breaker (`< rrf(0) - rrf(1)`, half-life 7 days, evergreen-safe).
const RECENCY_WEIGHT: f64 = 0.0002;
const RECENCY_HALF_LIFE_DAYS: f64 = 7.0;
/// Small-corpus raw cosine fallback threshold when `n_eff < CALIBRATION_MIN_N`
/// (high enough to sit well above Gemma 300M's ~0.72 anisotropic cone).
const SMALL_CORPUS_MIN_COSINE: f32 = 0.85;
/// Minimum distinct workspace vectors before corpus-cone centering + EV gate activate.
const CALIBRATION_MIN_N: usize = 8;
/// Extreme-value top-1 false-positive budget (`no-answer clean_rate >= 0.96`).
const EV_ALPHA: f64 = 0.02;
/// Minimum centered cosine required even if MAD collapses.
const CENTERED_MIN_COSINE: f32 = 0.15;
/// Floor for raw-cosine robust scale to guard against zero-MAD synthetic / duplicate corpora.
const ROBUST_SCALE_FLOOR: f32 = 0.025;
/// Minimum mean residual norm around the corpus centroid for centering to be active.
const CENTER_SPREAD_FLOOR: f32 = 0.05;
/// Backfill batch size (matches embed worker's `[1..=16]` batched inference).
const BATCH: i64 = 16;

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

pub trait Encoder: Send + Sync {
    fn model_id(&self) -> &str;
    fn embed_document(&self, text: &str) -> Result<Vec<f32>, String>;
    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String>;
    fn embed_documents(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, String> {
        texts.iter().map(|t| self.embed_document(t)).collect()
    }
}

/// Symmetric per-vector `int8` quantization (`4 B` LE `f32` scale + `[i8; 256]`).
#[derive(Clone, Copy)]
pub struct QuantizedVec {
    pub scale: f32,
    pub q: [i8; DIM],
}

impl QuantizedVec {
    /// Quantize a 256-dim `f32` vector with symmetric max-abs scaling `s = max(|v_i|) / 127.0`.
    pub fn quantize(vec: &[f32]) -> Result<Self, String> {
        if vec.len() != DIM {
            return Err("embedding_dim".into());
        }
        let mut max_abs = 0.0f32;
        for &v in vec {
            if !v.is_finite() {
                return Err("embedding_non_finite".into());
            }
            let a = v.abs();
            if a > max_abs {
                max_abs = a;
            }
        }
        let mut q = [0i8; DIM];
        if max_abs == 0.0 {
            return Ok(Self { scale: 0.0, q });
        }
        let inv = 127.0_f64 / f64::from(max_abs);
        let mut norm_sq = 0.0f64;
        let mut q_norm_sq = 0i64;
        for (dst, &v) in q.iter_mut().zip(vec.iter()) {
            let vf = f64::from(v);
            norm_sq += vf * vf;
            let qi = (vf * inv).round().clamp(-127.0, 127.0) as i8;
            *dst = qi;
            q_norm_sq += i64::from(qi) * i64::from(qi);
        }
        // Norm-preserving scale: eliminates radial quantization drift so unit vectors
        // retain exact unit norm (self-dot = 1.000000) and cross-dots match true cosine.
        let scale = if q_norm_sq > 0 {
            (norm_sq.sqrt() / (q_norm_sq as f64).sqrt()) as f32
        } else {
            max_abs / 127.0
        };
        Ok(Self { scale, q })
    }

    pub fn to_bytes(&self) -> [u8; VEC_I8_BYTES] {
        let mut out = [0u8; VEC_I8_BYTES];
        out[..4].copy_from_slice(&self.scale.to_le_bytes());
        for (dst, &lane) in out[4..].iter_mut().zip(self.q.iter()) {
            *dst = lane as u8;
        }
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != VEC_I8_BYTES {
            return None;
        }
        let scale = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if !scale.is_finite() || scale < 0.0 {
            return None;
        }
        let mut q = [0i8; DIM];
        for (dst, &b) in q.iter_mut().zip(bytes[4..].iter()) {
            *dst = b as i8;
        }
        Some(Self { scale, q })
    }

    pub fn dequantize(&self) -> [f32; DIM] {
        let mut out = [0.0f32; DIM];
        for (dst, &lane) in out.iter_mut().zip(self.q.iter()) {
            *dst = f32::from(lane) * self.scale;
        }
        out
    }

    /// Auto-vectorizable `i8 x i8 -> i32` dot product, scaled once at the end.
    /// Max `|acc| = 256 * 127 * 127 = 4,129,024 << i32::MAX` (cannot overflow).
    #[inline]
    pub fn dot(&self, other: &Self) -> f32 {
        let mut acc: i32 = 0;
        for i in 0..DIM {
            acc += i32::from(self.q[i]) * i32::from(other.q[i]);
        }
        (acc as f32) * (self.scale * other.scale)
    }
}

/// Deterministic unit vector. Tests do not need the model file.
pub struct FakeEncoder;

impl Encoder for FakeEncoder {
    fn model_id(&self) -> &str {
        MODEL_ID
    }
    fn embed_document(&self, text: &str) -> Result<Vec<f32>, String> {
        Ok(fake_vec(text))
    }
    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
        Ok(fake_vec(text))
    }
}

pub struct FnEncoder<F> {
    model_id: String,
    embed: F,
}

impl<F> FnEncoder<F>
where
    F: Fn(&str) -> Result<Vec<f32>, String> + Send + Sync,
{
    pub fn new(model_id: impl Into<String>, embed: F) -> Self {
        Self {
            model_id: model_id.into(),
            embed,
        }
    }
}

impl<F> Encoder for FnEncoder<F>
where
    F: Fn(&str) -> Result<Vec<f32>, String> + Send + Sync,
{
    fn model_id(&self) -> &str {
        &self.model_id
    }
    fn embed_document(&self, text: &str) -> Result<Vec<f32>, String> {
        (self.embed)(text)
    }
    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
        (self.embed)(text)
    }
}

pub fn fake_vec(text: &str) -> Vec<f32> {
    let mut vec = vec![0.0f32; DIM];
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    vec[(hash as usize) % DIM] = 1.0;
    vec
}

/// Smooth Reciprocal Rank Fusion without step cliffs.
fn rrf(rank: usize) -> f64 {
    1.0 / (RRF_K + rank as f64 + 1.0)
}

/// Smooth bounded recency tie-breaker (`RECENCY_WEIGHT * 2^(-age_days / 7)`).
fn recency_bonus(now_ns: i128, wall_utc: &str) -> f64 {
    let Ok(item_ns) = schema::wall_ns(wall_utc) else {
        return 0.0;
    };
    let age_ns = now_ns.saturating_sub(item_ns).max(0) as f64;
    let age_days = age_ns / 86_400_000_000_000.0;
    RECENCY_WEIGHT * 2.0f64.powf(-age_days / RECENCY_HALF_LIFE_DAYS)
}

/// Size-aware extreme-value top-1 z-score threshold for false-positive rate `alpha`:
/// `sqrt(2 ln(N_eff / alpha) - ln(4 pi ln(N_eff / alpha)))`.
pub fn extreme_value_z_top(n_eff: usize, alpha: f64) -> f64 {
    let n = n_eff.max(CALIBRATION_MIN_N) as f64;
    let a = if alpha.is_finite() {
        alpha.clamp(1e-12, 0.5)
    } else {
        EV_ALPHA
    };
    let l = (n / a).ln();
    let inner = (2.0 * l - (4.0 * std::f64::consts::PI * l).ln()).max(1.0);
    inner.sqrt()
}

/// Relative top-gap z-score cutoff once top-1 clears `z_top`.
pub fn relative_z_cut(z_top: f64, z_max: f64) -> f64 {
    let floor = (0.72 * z_top).max(2.0);
    (0.65 * z_max).max(floor).min(z_max)
}

struct EmbedJob {
    payload_id: String,
    text: Zeroizing<String>,
}

struct EmbedDone {
    payload_id: String,
    vec: Vec<f32>,
}

struct VecRow {
    id: String,
    payload_id: String,
    sequence: i64,
    wall: String,
    feeder: String,
    raw: QuantizedVec,
    centered: QuantizedVec,
}

struct Cache {
    generation: u64,
    workspace: String,
    model_id: String,
    mean: [f32; DIM],
    centered_active: bool,
    n_eff: usize,
    rows: Vec<VecRow>,
}

#[derive(Default)]
pub(super) struct Embed {
    encoder: Option<Arc<dyn Encoder>>,
    tx: Option<Sender<EmbedJob>>,
    rx: Option<Receiver<EmbedDone>>,
    inflight: BTreeSet<String>,
    generation: u64,
    cache: Option<Cache>,
    /// Installed model, loaded on the first query that has vectors to rank.
    model_dir: Option<PathBuf>,
}

const MISSING_SQL: &str = "SELECT p.payload_id, p.data FROM payloads p WHERE p.modality='text' AND NOT EXISTS (SELECT 1 FROM embedding e WHERE e.workspace_id=p.workspace_id AND e.payload_id=p.payload_id AND e.model_id=?1) AND EXISTS (SELECT 1 FROM observation_payloads r JOIN observations o ON o.observation_id=r.observation_id AND o.workspace_id=r.workspace_id WHERE r.payload_id=p.payload_id AND r.workspace_id=p.workspace_id AND r.modality='text' AND r.expires_at_utc>?2 AND o.expires_at_utc>?2) LIMIT ?3";

const INSERT_SQL: &str = "INSERT INTO embedding (workspace_id, payload_id, model_id, vec_i8, created_at) SELECT p.workspace_id, p.payload_id, ?2, ?3, ?4 FROM payloads p WHERE p.payload_id=?1 AND EXISTS (SELECT 1 FROM observation_payloads r JOIN observations o ON o.observation_id=r.observation_id AND o.workspace_id=r.workspace_id WHERE r.payload_id=p.payload_id AND r.workspace_id=p.workspace_id AND r.modality='text' AND r.expires_at_utc>?5 AND o.expires_at_utc>?5) ON CONFLICT(workspace_id, payload_id) DO UPDATE SET model_id=excluded.model_id, vec_i8=excluded.vec_i8, created_at=excluded.created_at WHERE embedding.model_id<>excluded.model_id RETURNING payload_id";

/// Format 6 vector load: sequential PK scan of `WITHOUT ROWID` `embedding(workspace_id, payload_id)`,
/// covering lookup on `observation_payloads`, PK lookup on `observations`, zero `json_extract`,
/// zero `observation_expiry` join. Plan pinned by `journal::tests::plans`.
pub(super) const LOAD_SQL: &str = "SELECT e.payload_id, r.observation_id, o.device_sequence, o.wall_start_utc, coalesce(o.feeder,''), e.vec_i8 FROM embedding e CROSS JOIN observation_payloads r ON r.payload_id=e.payload_id AND r.workspace_id=e.workspace_id AND r.modality='text' CROSS JOIN observations o ON o.observation_id=r.observation_id AND o.workspace_id=r.workspace_id WHERE e.workspace_id=?1 AND e.model_id=?2 AND e.payload_id>=?3 AND (e.payload_id>?3 OR r.observation_id>?4) AND r.expires_at_utc>?5 AND o.expires_at_utc>?5 ORDER BY e.payload_id, r.observation_id LIMIT 500";

/// Format 5 read-only compatibility load (1024 B `f32` vectors).
const LOAD_V5_SQL: &str = "SELECT e.payload_id, r.observation_id, o.device_sequence, o.wall_start_utc, coalesce(json_extract(o.envelope_json,'$.source.agent.feeder'),''), e.vec FROM embedding e JOIN observation_payloads r ON r.payload_id=e.payload_id AND r.modality='text' AND r.expires_at_utc>?1 JOIN observation_expiry x ON x.observation_id=r.observation_id AND x.expires_at_utc>?1 JOIN observations o ON o.observation_id=r.observation_id WHERE o.workspace_id=?2 AND e.model_id=?3 AND r.observation_id>?4 ORDER BY r.observation_id LIMIT 500";

/// Migrates every format-5 `f32` vector in `embedding` into `embedding_v6` (`WITHOUT ROWID` `vec_i8`).
pub(super) fn migrate_embeddings_to_i8(db: &Connection) -> Result<(), String> {
    let mut after = String::new();
    loop {
        let rows = db.query(
            "SELECT p.workspace_id, e.payload_id, e.model_id, e.vec, e.created_at FROM embedding e JOIN payloads p ON p.payload_id=e.payload_id WHERE e.payload_id>?1 ORDER BY e.payload_id LIMIT 500",
            &[Param::Text(&after)],
        )?;
        if rows.is_empty() {
            return Ok(());
        }
        for row in &rows {
            let workspace = text(&row[0])?;
            let payload_id = text(&row[1])?;
            let model_id = text(&row[2])?;
            let Cell::Blob(vec_bytes) = &row[3] else {
                return Err("journal_column_type".into());
            };
            let created_at = text(&row[4])?;
            let f32s =
                unpack_f32(vec_bytes).ok_or_else(|| "journal_embedding_invalid".to_owned())?;
            let quantized = QuantizedVec::quantize(&f32s)?;
            let packed = quantized.to_bytes();
            db.execute(
                "INSERT INTO embedding_v6(workspace_id, payload_id, model_id, vec_i8, created_at) VALUES(?1,?2,?3,?4,?5)",
                &[
                    Param::Text(workspace),
                    Param::Text(payload_id),
                    Param::Text(model_id),
                    Param::Blob(&packed),
                    Param::Text(created_at),
                ],
            )?;
            after.clear();
            after.push_str(payload_id);
        }
        if rows.len() < 500 {
            return Ok(());
        }
    }
}

impl Journal {
    pub fn set_encoder(&self, encoder: Arc<dyn Encoder>) {
        let mut embed = self.embed.borrow_mut();
        embed.tx = None;
        embed.rx = None;
        embed.inflight.clear();
        embed.encoder = Some(encoder);
        embed.generation = embed.generation.wrapping_add(1);
        embed.cache = None;
    }

    /// The attached encoder, or the installed model loaded once on first use
    /// (preferring a live keyless `embed --worker` socket when available).
    fn query_encoder(&self) -> Option<Arc<dyn Encoder>> {
        if let Some(encoder) = self.embed.borrow().encoder.clone() {
            return Some(encoder);
        }
        let dir = self.embed.borrow_mut().model_dir.take()?;
        let encoder = load_installed(&dir)?;
        self.set_encoder(Arc::clone(&encoder));
        Some(encoder)
    }

    /// Encodes all missing payloads in batches using `encoder` on this open journal
    /// (preserving this handle's clock, e.g. for deterministic eval harnesses).
    pub fn backfill_with_encoder(&self, encoder: &dyn Encoder) -> Result<u64, String> {
        let mut stored = 0u64;
        loop {
            let batch = self.missing_batch(encoder.model_id())?;
            if batch.is_empty() {
                return Ok(stored);
            }
            let refs: Vec<&str> = batch.iter().map(|(_, t)| t.as_str()).collect();
            let vecs = encoder.embed_documents(&refs)?;
            if vecs.len() != batch.len() {
                return Err("embedding_batch_mismatch".into());
            }
            for ((id, _), vec) in batch.iter().zip(vecs.iter()) {
                if self.insert_if_live(id, encoder.model_id(), vec)? {
                    stored += 1;
                }
            }
        }
    }

    pub fn has_encoder(&self) -> bool {
        self.embed.borrow().encoder.is_some()
    }

    /// Encode finished jobs. Commit does not wait on this.
    pub fn poll_embeddings(&self) {
        self.drain_embeddings();
        self.enqueue_missing();
    }

    pub(super) fn invalidate_vectors(&self) {
        let mut embed = self.embed.borrow_mut();
        embed.generation = embed.generation.wrapping_add(1);
        embed.cache = None;
    }

    pub(super) fn enqueue_missing(&self) {
        let encoder = self.embed.borrow().encoder.clone();
        let Some(encoder) = encoder else {
            return;
        };
        let Ok(now) = canonical(&self.now()) else {
            return;
        };
        let Ok(rows) = self.db.query(
            MISSING_SQL,
            &[
                Param::Text(encoder.model_id()),
                Param::Text(&now),
                Param::Integer(BATCH),
            ],
        ) else {
            return;
        };
        for row in rows {
            let Ok(id) = text(&row[0]).map(str::to_owned) else {
                continue;
            };
            let Cell::Blob(data) = &row[1] else {
                continue;
            };
            let Ok(body) = schema::text_body_trusted(data) else {
                continue;
            };
            if self.embed.borrow().inflight.contains(&id) {
                continue;
            }
            self.ensure_worker(&encoder);
            let mut embed = self.embed.borrow_mut();
            let Some(tx) = embed.tx.as_ref() else {
                return;
            };
            if tx
                .send(EmbedJob {
                    payload_id: id.clone(),
                    text: body,
                })
                .is_err()
            {
                return;
            }
            embed.inflight.insert(id);
        }
    }

    fn ensure_worker(&self, encoder: &Arc<dyn Encoder>) {
        if self.embed.borrow().tx.is_some() {
            return;
        }
        let (job_tx, job_rx) = mpsc::channel::<EmbedJob>();
        let (done_tx, done_rx) = mpsc::channel();
        let encoder = Arc::clone(encoder);
        let spawned = thread::Builder::new()
            .name("fatfish-embed".into())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    let Ok(vec) = encoder.embed_document(&job.text) else {
                        continue;
                    };
                    if done_tx
                        .send(EmbedDone {
                            payload_id: job.payload_id,
                            vec,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .is_ok();
        if !spawned {
            return;
        }
        let mut embed = self.embed.borrow_mut();
        embed.tx = Some(job_tx);
        embed.rx = Some(done_rx);
    }

    pub(super) fn drain_embeddings(&self) {
        let dones = {
            let embed = self.embed.borrow();
            let Some(rx) = embed.rx.as_ref() else {
                return;
            };
            let mut dones = Vec::new();
            while let Ok(done) = rx.try_recv() {
                dones.push(done);
            }
            dones
        };
        for done in dones {
            self.embed.borrow_mut().inflight.remove(&done.payload_id);
            let model = self
                .embed
                .borrow()
                .encoder
                .as_ref()
                .map(|encoder| encoder.model_id().to_owned());
            if let Some(model) = model {
                let _ = self.insert_if_live(&done.payload_id, &model, &done.vec);
            }
        }
    }

    pub(super) fn insert_if_live(
        &self,
        payload_id: &str,
        model_id: &str,
        vec: &[f32],
    ) -> Result<bool, String> {
        let quantized = QuantizedVec::quantize(vec)?;
        let blob = quantized.to_bytes();
        let now = canonical(&self.now())?;
        let rows = self.db.query(
            INSERT_SQL,
            &[
                Param::Text(payload_id),
                Param::Text(model_id),
                Param::Blob(&blob),
                Param::Text(&now),
                Param::Text(&now),
            ],
        )?;
        if !rows.is_empty() {
            self.invalidate_vectors();
        }
        Ok(!rows.is_empty())
    }

    fn missing_batch(&self, model_id: &str) -> Result<Vec<(String, Zeroizing<String>)>, String> {
        let now = canonical(&self.now())?;
        let rows = self.db.query(
            MISSING_SQL,
            &[
                Param::Text(model_id),
                Param::Text(&now),
                Param::Integer(BATCH),
            ],
        )?;
        let mut batch: Vec<(String, Zeroizing<String>)> = Vec::new();
        for row in rows {
            let Cell::Blob(data) = &row[1] else {
                continue;
            };
            batch.push((
                text(&row[0])?.to_owned(),
                Zeroizing::new(schema::text_body_trusted(data)?.to_string()),
            ));
        }
        Ok(batch)
    }

    /// `None` keeps the caller's bm25 query. `Some` is fused order, at most `cap`.
    pub(super) fn try_fuse(
        &self,
        workspace: &WorkspaceId,
        fts: &str,
        raw_query: &str,
        filter: &Filter,
        now: &str,
        cap: usize,
    ) -> Result<Option<Vec<String>>, String> {
        let version = self.format_version()?;
        if version < 5 {
            return Ok(None);
        }
        let (since, feeders) = super::read::filter_params(filter)?;
        let model = self
            .embed
            .borrow()
            .encoder
            .as_ref()
            .map_or(MODEL_ID.to_owned(), |encoder| encoder.model_id().to_owned());
        let has_vec = if version >= 6 {
            self.db.scalar(
                "SELECT 1 FROM embedding WHERE workspace_id=?1 AND model_id=?2 LIMIT 1",
                &[Param::Text(workspace.as_str()), Param::Text(&model)],
            )?
        } else {
            self.db.scalar(
                "SELECT 1 FROM embedding WHERE model_id=?1 LIMIT 1",
                &[Param::Text(&model)],
            )?
        };
        if has_vec == Cell::Null {
            return Ok(None);
        }
        let Some(encoder) = self.query_encoder() else {
            return Ok(None);
        };
        let Ok(query) = encoder.embed_query(raw_query) else {
            return Ok(None);
        };
        if query.len() != DIM {
            return Ok(None);
        }
        let pool = cap.max(101);
        let vectors =
            self.rank_vectors(&model, &query, workspace.as_str(), filter, &since, pool)?;
        if vectors.is_empty() {
            return Ok(None);
        }
        let bm25 = self.bm25_ranks(fts, workspace, now, &since, &feeders, pool)?;
        let now_ns = schema::wall_ns(now).unwrap_or(0);

        struct Fused {
            score: f64,
            wall: String,
            sequence: i64,
        }

        let mut scores: BTreeMap<String, Fused> = BTreeMap::new();
        for (rank, (id, wall, sequence)) in bm25.into_iter().enumerate() {
            let bonus = recency_bonus(now_ns, &wall);
            scores.insert(
                id,
                Fused {
                    score: rrf(rank) + bonus,
                    wall,
                    sequence,
                },
            );
        }
        for (rank, (id, wall, sequence, _)) in vectors.into_iter().enumerate() {
            let entry = scores.entry(id).or_insert_with(|| Fused {
                score: recency_bonus(now_ns, &wall),
                wall,
                sequence,
            });
            entry.score += rrf(rank);
        }
        let mut ranked: Vec<(String, Fused)> = scores.into_iter().collect();
        // Smooth score primary; ties break by wall_start_utc DESC, then device_sequence DESC, then id ASC.
        ranked.sort_by(|a, b| {
            b.1.score
                .total_cmp(&a.1.score)
                .then_with(|| b.1.wall.cmp(&a.1.wall))
                .then_with(|| b.1.sequence.cmp(&a.1.sequence))
                .then_with(|| a.0.cmp(&b.0))
        });
        ranked.truncate(cap);
        Ok(Some(ranked.into_iter().map(|(id, _)| id).collect()))
    }

    fn bm25_ranks(
        &self,
        fts: &str,
        workspace: &WorkspaceId,
        now: &str,
        since: &str,
        feeders: &str,
        pool: usize,
    ) -> Result<Vec<(String, String, i64)>, String> {
        let limit = pool.min(i64::MAX as usize) as i64;
        let rows = self.ranked(
            self.search_sql()?,
            &[
                Param::Text(fts),
                Param::Text(workspace.as_str()),
                Param::Text(now),
                Param::Text(since),
                Param::Text(feeders),
                Param::Integer(limit),
            ],
            limit,
        )?;
        let mut ranks = Vec::with_capacity(rows.len());
        for row in rows.iter() {
            let columns = Columns::from_row(&row[1..16])?;
            ranks.push((
                columns.observation_id.to_owned(),
                columns.wall_start_utc.to_owned(),
                columns.device_sequence,
            ));
        }
        Ok(ranks)
    }

    fn rank_vectors(
        &self,
        model: &str,
        query: &[f32],
        workspace: &str,
        filter: &Filter,
        since: &str,
        cap: usize,
    ) -> Result<Vec<(String, String, i64, f32)>, String> {
        self.ensure_cache(workspace, model)?;
        let embed = self.embed.borrow();
        let cache = embed.cache.as_ref().ok_or("embedding_cache")?;
        if cache.rows.is_empty() {
            return Ok(Vec::new());
        }

        let matches_filter = |row: &VecRow| -> bool {
            if !since.is_empty() && row.wall.as_str() < since {
                return false;
            }
            if !filter.feeders.is_empty()
                && !filter
                    .feeders
                    .iter()
                    .any(|feeder| feeder.id() == row.feeder)
            {
                return false;
            }
            true
        };

        let mut scored: Vec<(String, String, i64, f32)> = Vec::new();
        if !cache.centered_active || cache.n_eff < CALIBRATION_MIN_N {
            let Ok(q_raw) = QuantizedVec::quantize(query) else {
                return Ok(Vec::new());
            };
            for row in &cache.rows {
                if !matches_filter(row) {
                    continue;
                }
                let score = row.raw.dot(&q_raw);
                if score >= SMALL_CORPUS_MIN_COSINE {
                    scored.push((row.id.clone(), row.wall.clone(), row.sequence, score));
                }
            }
        } else {
            let Ok(q_raw) = QuantizedVec::quantize(query) else {
                return Ok(Vec::new());
            };
            let mut all_raw = Vec::with_capacity(cache.rows.len());
            let mut dist_raw = Vec::with_capacity(cache.n_eff);
            let mut max_raw = f32::NEG_INFINITY;
            let mut prev_payload: Option<&str> = None;

            for row in &cache.rows {
                let raw = row.raw.dot(&q_raw);
                all_raw.push(raw);
                if matches_filter(row) && raw > max_raw {
                    max_raw = raw;
                }
                if prev_payload != Some(row.payload_id.as_str()) {
                    dist_raw.push(raw);
                    prev_payload = Some(row.payload_id.as_str());
                }
            }
            if !max_raw.is_finite() || dist_raw.is_empty() {
                return Ok(Vec::new());
            }

            // Gate admission on query-local raw cosine z-scores: invariant to any
            // anisotropic cone offset without creating spurious `-mean` alignment
            // between unrelated out-of-cluster queries and notes on clustered corpora.
            let (raw_med, raw_scale) = robust_location_scale(&mut dist_raw);
            let z_top = extreme_value_z_top(cache.n_eff, EV_ALPHA);
            let z_max = f64::from(max_raw - raw_med) / f64::from(raw_scale);
            if !z_max.is_finite() || z_max < z_top {
                return Ok(Vec::new());
            }
            let z_cut = relative_z_cut(z_top, z_max);
            let raw_cut = raw_med + (z_cut as f32) * raw_scale;
            let q_ctr = center_and_quantize(query, &cache.mean);

            for (row, raw) in cache.rows.iter().zip(all_raw.into_iter()) {
                if raw >= raw_cut && matches_filter(row) {
                    // Rank admitted candidates by centered cosine to suppress hub distractors.
                    let rank_score = match q_ctr.as_ref() {
                        Some(qc) => {
                            let ctr = row.centered.dot(qc);
                            if ctr < CENTERED_MIN_COSINE {
                                continue;
                            }
                            ctr
                        }
                        None => raw,
                    };
                    scored.push((row.id.clone(), row.wall.clone(), row.sequence, rank_score));
                }
            }
        }
        drop(embed);
        scored.sort_by(|a, b| {
            b.3.total_cmp(&a.3)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| a.0.cmp(&b.0))
        });
        scored.truncate(cap);
        Ok(scored)
    }

    fn ensure_cache(&self, workspace: &str, model: &str) -> Result<(), String> {
        loop {
            let generation = {
                let embed = self.embed.borrow();
                if embed.cache.as_ref().is_some_and(|cache| {
                    cache.generation == embed.generation
                        && cache.workspace == workspace
                        && cache.model_id == model
                }) {
                    return Ok(());
                }
                embed.generation
            };
            let cache = self.load_vectors(generation, workspace, model)?;
            let mut embed = self.embed.borrow_mut();
            if embed.generation == generation {
                embed.cache = Some(cache);
                return Ok(());
            }
        }
    }

    fn load_vectors(&self, generation: u64, workspace: &str, model: &str) -> Result<Cache, String> {
        let now = canonical(&self.now())?;
        let v6 = self.format_version()? >= 6;
        let mut raw_rows: Vec<(String, String, i64, String, String, QuantizedVec)> = Vec::new();
        if v6 {
            let mut after_payload = String::new();
            let mut after_obs = String::new();
            loop {
                let batch = self.db.query(
                    LOAD_SQL,
                    &[
                        Param::Text(workspace),
                        Param::Text(model),
                        Param::Text(&after_payload),
                        Param::Text(&after_obs),
                        Param::Text(&now),
                    ],
                )?;
                if batch.is_empty() {
                    break;
                }
                for row in &batch {
                    let payload_id = text(&row[0])?.to_owned();
                    let obs_id = text(&row[1])?.to_owned();
                    after_payload.clone_from(&payload_id);
                    after_obs.clone_from(&obs_id);
                    let Cell::Blob(bytes) = &row[5] else {
                        continue;
                    };
                    let Some(raw) = QuantizedVec::from_bytes(bytes) else {
                        continue;
                    };
                    raw_rows.push((
                        obs_id,
                        payload_id,
                        integer(row[2].clone())?,
                        text(&row[3])?.to_owned(),
                        text(&row[4])?.to_owned(),
                        raw,
                    ));
                }
                if batch.len() < 500 {
                    break;
                }
            }
        } else {
            let mut after = String::new();
            loop {
                let batch = self.db.query(
                    LOAD_V5_SQL,
                    &[
                        Param::Text(&now),
                        Param::Text(workspace),
                        Param::Text(model),
                        Param::Text(&after),
                    ],
                )?;
                if batch.is_empty() {
                    break;
                }
                for row in &batch {
                    let payload_id = text(&row[0])?.to_owned();
                    let obs_id = text(&row[1])?.to_owned();
                    after.clone_from(&obs_id);
                    let Cell::Blob(bytes) = &row[5] else {
                        continue;
                    };
                    let Some(vec) = unpack_f32(bytes) else {
                        continue;
                    };
                    let Ok(raw) = QuantizedVec::quantize(&vec) else {
                        continue;
                    };
                    raw_rows.push((
                        obs_id,
                        payload_id,
                        integer(row[2].clone())?,
                        text(&row[3])?.to_owned(),
                        text(&row[4])?.to_owned(),
                        raw,
                    ));
                }
                if batch.len() < 500 {
                    break;
                }
            }
            raw_rows.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        }

        // Compute per-workspace centroid over unique payload vectors.
        let mut sum = [0.0f64; DIM];
        let mut n_eff = 0usize;
        let mut prev_payload: Option<&str> = None;
        for row in &raw_rows {
            if prev_payload != Some(row.1.as_str()) {
                let deq = row.5.dequantize();
                for (acc, &v) in sum.iter_mut().zip(deq.iter()) {
                    *acc += f64::from(v);
                }
                n_eff += 1;
                prev_payload = Some(row.1.as_str());
            }
        }
        let mut mean = [0.0f32; DIM];
        if n_eff > 0 {
            let inv = 1.0 / (n_eff as f64);
            for (dst, &s) in mean.iter_mut().zip(sum.iter()) {
                *dst = (s * inv) as f32;
            }
        }

        let mut spread_sum = 0.0f64;
        let mut spread_count = 0usize;
        let mut prev_payload: Option<String> = None;
        let mut rows = Vec::with_capacity(raw_rows.len());
        for (id, payload_id, sequence, wall, feeder, raw) in raw_rows {
            let deq = raw.dequantize();
            let mut diff = [0.0f32; DIM];
            let mut norm_sq = 0.0f32;
            for i in 0..DIM {
                let d = deq[i] - mean[i];
                diff[i] = d;
                norm_sq += d * d;
            }
            let norm = norm_sq.sqrt();
            if prev_payload.as_deref() != Some(payload_id.as_str()) {
                spread_sum += f64::from(norm);
                spread_count += 1;
                prev_payload = Some(payload_id.clone());
            }
            let centered = if norm > 1e-5 {
                let inv = 1.0 / norm;
                for d in &mut diff {
                    *d *= inv;
                }
                QuantizedVec::quantize(&diff).unwrap_or(raw)
            } else {
                QuantizedVec {
                    scale: 0.0,
                    q: [0i8; DIM],
                }
            };
            rows.push(VecRow {
                id,
                payload_id,
                sequence,
                wall,
                feeder,
                raw,
                centered,
            });
        }
        let mean_spread = if spread_count > 0 {
            (spread_sum / spread_count as f64) as f32
        } else {
            0.0
        };
        let centered_active = n_eff >= CALIBRATION_MIN_N && mean_spread >= CENTER_SPREAD_FLOOR;

        Ok(Cache {
            generation,
            workspace: workspace.to_owned(),
            model_id: model.to_owned(),
            mean,
            centered_active,
            n_eff,
            rows,
        })
    }

    pub(super) fn records_for(
        &self,
        workspace: &WorkspaceId,
        ids: &[String],
    ) -> Result<Vec<Record>, String> {
        let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        self.items(workspace, &refs)
    }
}

fn center_and_quantize(query: &[f32], mean: &[f32; DIM]) -> Option<QuantizedVec> {
    if query.len() != DIM {
        return None;
    }
    let mut centered = [0.0f32; DIM];
    let mut norm_sq = 0.0f32;
    for i in 0..DIM {
        let d = query[i] - mean[i];
        centered[i] = d;
        norm_sq += d * d;
    }
    let norm = norm_sq.sqrt();
    if !norm.is_finite() || norm <= 1e-5 {
        return None;
    }
    let inv = 1.0 / norm;
    for d in &mut centered {
        *d *= inv;
    }
    QuantizedVec::quantize(&centered).ok()
}

/// Computes `(median, robust_sigma)` in O(N) via introselect (`select_nth_unstable_by`)
/// using Gaussian-consistent MAD (`1.4826 * MAD`, 50% breakdown point so topic clusters
/// occupying up to a quarter of a small corpus cannot inflate scale like an upper quartile).
fn robust_location_scale(scores: &mut [f32]) -> (f32, f32) {
    let n = scores.len();
    let mid = n / 2;
    let (_, med_ref, _) = scores.select_nth_unstable_by(mid, f32::total_cmp);
    let median = *med_ref;

    let mut devs: Vec<f32> = scores.iter().map(|&s| (s - median).abs()).collect();
    let (_, mad_ref, _) = devs.select_nth_unstable_by(mid, f32::total_cmp);
    let sigma_mad = 1.4826 * *mad_ref;
    let scale = sigma_mad.max(ROBUST_SCALE_FLOOR);
    (median, scale)
}

pub fn backfill_installed(directory: &Path, key: &[u8], model: &Path) -> Result<u64, String> {
    backfill_installed_clocked(directory, key, model, None)
}

/// Like [`backfill_installed`], using `clock` for expiry and timestamp checks instead of system time.
pub fn backfill_installed_at(
    directory: &Path,
    key: &[u8],
    model: &Path,
    clock: Rc<dyn WallClock>,
) -> Result<u64, String> {
    backfill_installed_clocked(directory, key, model, Some(&clock))
}

fn backfill_installed_clocked(
    directory: &Path,
    key: &[u8],
    model: &Path,
    clock: Option<&Rc<dyn WallClock>>,
) -> Result<u64, String> {
    #[cfg(feature = "embed-ort")]
    {
        let Some(_running) = embed_lock(model) else {
            return Ok(0);
        };
        let cipher = VerifiedCipher::linked()?;
        let open_clock = clock.map(|c| Box::new(c.clone()) as Box<dyn WallClock>);
        let missing = Journal::open_clocked(&cipher, directory, key, false, open_clock, None)?
            .missing_batch(MODEL_ID)?;
        if missing.is_empty() {
            return Ok(0);
        }
        let encoder = load_installed_result(model)?;
        backfill_with(&cipher, directory, key, encoder.as_ref(), clock)
    }
    #[cfg(not(feature = "embed-ort"))]
    {
        let _ = (directory, key, model, clock);
        Ok(0)
    }
}

/// One backfill at a time: the flock on `models/embed.lock` is released
/// when the returned file closes, or the process exits.
#[cfg(feature = "embed-ort")]
fn embed_lock(model: &Path) -> Option<fs::File> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(model.parent()?.join("embed.lock"))
        .ok()?;
    // SAFETY: a valid open fd; the lock lives as long as the file.
    (unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0).then_some(lock)
}

pub fn backfill(directory: &Path, key: &[u8], encoder: &dyn Encoder) -> Result<u64, String> {
    let cipher = VerifiedCipher::linked()?;
    backfill_with(&cipher, directory, key, encoder, None)
}

/// Like [`backfill`], using `clock` for expiry and timestamp checks instead of system time.
pub fn backfill_at(
    directory: &Path,
    key: &[u8],
    encoder: &dyn Encoder,
    clock: Rc<dyn WallClock>,
) -> Result<u64, String> {
    let cipher = VerifiedCipher::linked()?;
    backfill_with(&cipher, directory, key, encoder, Some(&clock))
}

pub(crate) fn backfill_with(
    cipher: &VerifiedCipher,
    directory: &Path,
    key: &[u8],
    encoder: &dyn Encoder,
    clock: Option<&Rc<dyn WallClock>>,
) -> Result<u64, String> {
    let mut stored = 0u64;
    loop {
        let open_clock = clock.map(|c| Box::new(c.clone()) as Box<dyn WallClock>);
        let journal = Journal::open_clocked(cipher, directory, key, false, open_clock, None)?;
        let batch = journal.missing_batch(encoder.model_id())?;
        drop(journal);
        if batch.is_empty() {
            return Ok(stored);
        }
        let refs: Vec<&str> = batch.iter().map(|(_, t)| t.as_str()).collect();
        let vecs = encoder.embed_documents(&refs)?;
        if vecs.len() != batch.len() {
            return Err("embedding_batch_mismatch".into());
        }
        let open_clock = clock.map(|c| Box::new(c.clone()) as Box<dyn WallClock>);
        let journal = Journal::open_clocked(cipher, directory, key, false, open_clock, None)?;
        for ((id, _), vec) in batch.iter().zip(vecs.iter()) {
            if journal.insert_if_live(id, encoder.model_id(), vec)? {
                stored += 1;
            }
        }
    }
}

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
/// `fatfish init` must not leave that folder open to others (FAT-1).
fn private_dirs(dir: &Path) -> std::io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)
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
fn load_installed_result(dir: &Path) -> Result<Arc<dyn Encoder>, String> {
    if let Some(client) = super::embed_ipc::try_connect_for_model(dir) {
        return Ok(Arc::new(client));
    }
    load_gemma(dir).map(|encoder| Arc::new(encoder) as Arc<dyn Encoder>)
}

fn load_installed(dir: &Path) -> Option<Arc<dyn Encoder>> {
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

fn unpack_f32(bytes: &[u8]) -> Option<Vec<f32>> {
    if bytes.len() != VEC_F32_BYTES {
        return None;
    }
    Some(
        bytes
            .chunks_exact(4)
            .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            .collect(),
    )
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

#[cfg(feature = "embed-ort")]
pub(super) fn load_gemma(dir: &Path) -> Result<super::gemma::Gemma, String> {
    super::gemma::load(dir)
}

/// What the format-4 build opened. Format 5 and 6 are not in that list, so that
/// build refuses them (`journal_schema_version_blocked`, exit 2).
#[cfg(test)]
pub fn format_4_build_opens(stored: &str) -> bool {
    matches!(stored, "2" | "3" | "4")
}
