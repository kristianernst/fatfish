//! Embeddings beside bm25. `fatfish embed --backfill` encodes stored text;
//! capture never loads the model. Format 6 stores 256-d symmetric `int8`
//! vectors (`260 B`) in a `WITHOUT ROWID` table keyed by `(workspace_id,
//! payload_id)`. Hybrid search centers the corpus cone, calibrates query-local
//! robust z-scores against a size-aware extreme-value gate, and fuses bm25 and
//! dense ranks with smooth RRF plus a gentle recency tie-breaker.

use std::collections::{BTreeMap, HashSet};
#[cfg(feature = "embed-ort")]
use std::fs::{self, OpenOptions};
#[cfg(feature = "embed-ort")]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::rc::Rc;
use std::sync::Arc;

use zeroize::Zeroizing;

use super::compact::Columns;
#[cfg(feature = "embed-ort")]
pub(super) use super::install::load_gemma;
use super::install::{load_installed_encoder, load_query_encoder};
use super::*;

pub const MODEL_ID: &str = "embeddinggemma-2-int8-256";
pub const DIM: usize = 256;
/// Format 6 symmetric `int8` blob: 4-byte LE `f32` scale + 256 `i8` lanes.
pub const VEC_I8_BYTES: usize = 4 + DIM;
/// Smooth RRF smoothing parameter (no rank-0/1-2 cliff bonuses).
const RRF_K: f64 = 60.0;
/// Bounded exponential recency tie-breaker (`< rrf(0) - rrf(1)`, half-life 7 days, evergreen-safe).
const RECENCY_WEIGHT: f64 = 0.0002;
const RECENCY_HALF_LIFE_DAYS: f64 = 7.0;
/// Small-corpus raw cosine fallback threshold when `n_eff < CALIBRATION_MIN_N`
/// (high enough to sit well above Gemma 300M's ~0.72 anisotropic cone).
pub(super) const SMALL_CORPUS_MIN_COSINE: f32 = 0.85;
/// Minimum distinct workspace vectors before corpus-cone centering + EV gate activate.
pub(super) const CALIBRATION_MIN_N: usize = 8;
/// Extreme-value top-1 false-positive budget (`no-answer clean_rate >= 0.96`).
pub(super) const EV_ALPHA: f64 = 0.02;
/// Minimum centered cosine required even if MAD collapses.
pub(super) const CENTERED_MIN_COSINE: f32 = 0.15;
/// Floor for raw-cosine robust scale to guard against zero-MAD synthetic / duplicate corpora.
const ROBUST_SCALE_FLOOR: f32 = 0.025;
/// Minimum mean residual norm around the corpus centroid for centering to be active.
const CENTER_SPREAD_FLOOR: f32 = 0.05;
/// Backfill batch size (matches embed worker's `[1..=16]` batched inference).
const BATCH: i64 = 16;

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

    /// Auto-vectorizable 8-way unrolled `i8 x i8 -> i32` dot product, scaled once at the end.
    /// Max `|acc| = 256 * 127 * 127 = 4,129,024 << i32::MAX` (cannot overflow).
    #[inline]
    pub fn dot(&self, other: &Self) -> f32 {
        (dot_i8(&self.q, &other.q) as f32) * (self.scale * other.scale)
    }
}

/// 8-way unrolled `i8 x i8 -> i32` dot product over `DIM = 256` lanes using `as_chunks::<128>()`
/// (eight independent 16-lane accumulators). Breaks loop-carried `i32` dependencies and preserves
/// contiguous 16-byte SIMD groups so LLVM auto-vectorizes cleanly to straight-line ARM64 NEON
/// `sdot` (16 `sdot` across 8 independent vector accumulators) and x86_64 AVX2 while remaining
/// bit-for-bit identical to scalar summation.
#[inline]
pub(crate) fn dot_i8(a: &[i8; DIM], b: &[i8; DIM]) -> i32 {
    let (a_chunks, _) = a.as_chunks::<128>();
    let (b_chunks, _) = b.as_chunks::<128>();
    let mut s0: i32 = 0;
    let mut s1: i32 = 0;
    let mut s2: i32 = 0;
    let mut s3: i32 = 0;
    let mut s4: i32 = 0;
    let mut s5: i32 = 0;
    let mut s6: i32 = 0;
    let mut s7: i32 = 0;
    for (ac, bc) in a_chunks.iter().zip(b_chunks.iter()) {
        for i in 0..16 {
            s0 += i32::from(ac[i]) * i32::from(bc[i]);
        }
        for i in 16..32 {
            s1 += i32::from(ac[i]) * i32::from(bc[i]);
        }
        for i in 32..48 {
            s2 += i32::from(ac[i]) * i32::from(bc[i]);
        }
        for i in 48..64 {
            s3 += i32::from(ac[i]) * i32::from(bc[i]);
        }
        for i in 64..80 {
            s4 += i32::from(ac[i]) * i32::from(bc[i]);
        }
        for i in 80..96 {
            s5 += i32::from(ac[i]) * i32::from(bc[i]);
        }
        for i in 96..112 {
            s6 += i32::from(ac[i]) * i32::from(bc[i]);
        }
        for i in 112..128 {
            s7 += i32::from(ac[i]) * i32::from(bc[i]);
        }
    }
    ((s0 + s1) + (s2 + s3)) + ((s4 + s5) + (s6 + s7))
}

/// Deterministic unit vector. Tests do not need the model file.
#[cfg(test)]
pub(crate) struct FakeEncoder;

#[cfg(test)]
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

#[cfg(test)]
pub(crate) struct FnEncoder<F> {
    model_id: String,
    embed: F,
}

#[cfg(test)]
impl<F> FnEncoder<F>
where
    F: Fn(&str) -> Result<Vec<f32>, String> + Send + Sync,
{
    pub(crate) fn new(model_id: impl Into<String>, embed: F) -> Self {
        Self {
            model_id: model_id.into(),
            embed,
        }
    }
}

#[cfg(test)]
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

#[cfg(test)]
pub(crate) fn fake_vec(text: &str) -> Vec<f32> {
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

type MissingBatch = Vec<(String, Zeroizing<String>)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CacheShape {
    Lean,
    Full,
}

const WALL_NS_UNPARSED: i64 = i64::MIN;

#[inline]
fn feeder_bit(feeder: Feeder) -> u8 {
    match feeder {
        Feeder::Git => 1 << 0,
        Feeder::Note => 1 << 1,
        Feeder::Window => 1 << 2,
        Feeder::Shell => 1 << 3,
        Feeder::Transcript => 1 << 4,
        Feeder::Codex => 1 << 5,
        Feeder::Cursor => 1 << 6,
    }
}

fn feeder_tag(name: &str) -> u8 {
    Feeder::parse(name).map_or(0, feeder_bit)
}

fn parse_wall_ns_compact(wall: &str) -> i64 {
    schema::wall_ns(wall)
        .ok()
        .and_then(|ns| i64::try_from(ns).ok())
        .filter(|&ns| ns != WALL_NS_UNPARSED)
        .unwrap_or(WALL_NS_UNPARSED)
}

/// Partial top-K selection: partitions the top `cap` items in O(N) via introselect
/// (`select_nth_unstable_by`) and sorts only those `<= cap` winners.
pub(super) fn partial_top_k<T>(
    items: &mut Vec<T>,
    cap: usize,
    mut cmp: impl FnMut(&T, &T) -> std::cmp::Ordering,
) {
    if cap == 0 {
        items.clear();
        return;
    }
    if items.len() > cap {
        items.select_nth_unstable_by(cap - 1, &mut cmp);
        items.truncate(cap);
    }
    items.sort_by(cmp);
}

/// Cold per-row metadata touched only for winning candidates (never during full-corpus scans).
pub(super) struct VecMeta {
    pub(super) id: String,
    pub(super) sequence: i64,
    pub(super) wall: String,
}

/// Struct-of-Arrays vector cache: contiguous 256-byte `raw_q` / `centered_q` arrays, compact
/// scale and filter side arrays, and cold `VecMeta` kept out of the hot dot-product loop.
pub(super) struct SoaVectors {
    pub(super) raw_q: Vec<i8>,
    pub(super) raw_scales: Vec<f32>,
    pub(super) centered_q: Vec<i8>,
    pub(super) centered_scales: Vec<f32>,
    /// `1` when row `i` starts a new distinct `payload_id`, `0` for duplicate refs.
    pub(super) is_new_payload: Vec<u8>,
    /// Compact `Feeder` bitmask tag per row (populated for `CacheShape::Full`).
    pub(super) feeder_tags: Vec<u8>,
    /// Compact UTC nanoseconds per row (populated for `CacheShape::Full`; `WALL_NS_UNPARSED`
    /// falls back to string comparison on `meta[i].wall`).
    pub(super) wall_ns: Vec<i64>,
    pub(super) meta: Vec<VecMeta>,
}

impl SoaVectors {
    #[inline]
    pub(super) fn len(&self) -> usize {
        self.raw_scales.len()
    }

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.raw_scales.is_empty()
    }

    /// Scans `self` against `query` using the exact corpus-cone centering + query-local MAD
    /// extreme-value gate and returns winning `(row_index, score)` pairs.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn score_candidates(
        &self,
        mean: &[f32; DIM],
        centered_active: bool,
        n_eff: usize,
        query: &[f32],
        filter: &Filter,
        since: &str,
    ) -> Vec<(usize, f32)> {
        self.score_candidates_filtered(mean, centered_active, n_eff, query, filter, since, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn score_candidates_filtered(
        &self,
        mean: &[f32; DIM],
        centered_active: bool,
        n_eff: usize,
        query: &[f32],
        filter: &Filter,
        since: &str,
        live_images: Option<&HashSet<String>>,
    ) -> Vec<(usize, f32)> {
        let n = self.len();
        if n == 0 {
            return Vec::new();
        }
        let Ok(q_raw) = QuantizedVec::quantize(query) else {
            return Vec::new();
        };
        let has_since = !since.is_empty();
        let since_ns = if has_since {
            parse_wall_ns_compact(since)
        } else {
            WALL_NS_UNPARSED
        };
        let has_feeders = !filter.feeders.is_empty();
        let feeder_mask = filter.feeders.iter().fold(0u8, |m, &f| m | feeder_bit(f));
        let unfiltered = !has_since && !has_feeders && live_images.is_none();

        let matches_filter = |i: usize| -> bool {
            if let Some(allowed) = live_images
                && !allowed.contains(self.meta[i].id.as_str())
            {
                return false;
            }
            if has_feeders {
                let tag = self.feeder_tags.get(i).copied().unwrap_or(0);
                if (tag & feeder_mask) == 0 {
                    return false;
                }
            }
            if has_since {
                let row_ns = self.wall_ns.get(i).copied().unwrap_or(WALL_NS_UNPARSED);
                if since_ns != WALL_NS_UNPARSED && row_ns != WALL_NS_UNPARSED {
                    if row_ns < since_ns {
                        return false;
                    }
                } else if self.meta[i].wall.as_str() < since {
                    return false;
                }
            }
            true
        };

        let (raw_chunks, _) = self.raw_q.as_chunks::<DIM>();
        let q_scale = q_raw.scale;
        let mut admitted: Vec<(usize, f32)> = Vec::new();

        if !centered_active || n_eff < CALIBRATION_MIN_N {
            for (i, (chunk, &scale)) in raw_chunks.iter().zip(&self.raw_scales).enumerate() {
                if !unfiltered && !matches_filter(i) {
                    continue;
                }
                let score = (dot_i8(chunk, &q_raw.q) as f32) * (scale * q_scale);
                if score >= SMALL_CORPUS_MIN_COSINE {
                    admitted.push((i, score));
                }
            }
            return admitted;
        }

        let mut all_raw = vec![0.0f32; n];
        let mut max_raw = f32::NEG_INFINITY;
        if unfiltered {
            for ((dst, chunk), &scale) in all_raw
                .iter_mut()
                .zip(raw_chunks.iter())
                .zip(&self.raw_scales)
            {
                let raw = (dot_i8(chunk, &q_raw.q) as f32) * (scale * q_scale);
                *dst = raw;
                if raw > max_raw {
                    max_raw = raw;
                }
            }
        } else {
            for (i, ((dst, chunk), &scale)) in all_raw
                .iter_mut()
                .zip(raw_chunks.iter())
                .zip(&self.raw_scales)
                .enumerate()
            {
                let raw = (dot_i8(chunk, &q_raw.q) as f32) * (scale * q_scale);
                *dst = raw;
                if raw > max_raw && matches_filter(i) {
                    max_raw = raw;
                }
            }
        }

        let mut dist_raw = if n == n_eff {
            all_raw.clone()
        } else {
            let mut dist = Vec::with_capacity(n_eff);
            for (&raw, &is_new) in all_raw.iter().zip(&self.is_new_payload) {
                if is_new != 0 {
                    dist.push(raw);
                }
            }
            dist
        };
        if !max_raw.is_finite() || dist_raw.is_empty() {
            return Vec::new();
        }

        // Gate admission on query-local raw cosine z-scores: invariant to any
        // anisotropic cone offset without creating spurious `-mean` alignment
        // between unrelated out-of-cluster queries and notes on clustered corpora.
        let (raw_med, raw_scale) = robust_location_scale(&mut dist_raw);
        let z_top = extreme_value_z_top(n_eff, EV_ALPHA);
        let z_max = f64::from(max_raw - raw_med) / f64::from(raw_scale);
        if !z_max.is_finite() || z_max < z_top {
            return Vec::new();
        }
        let z_cut = relative_z_cut(z_top, z_max);
        let raw_cut = raw_med + (z_cut as f32) * raw_scale;
        let q_ctr = center_and_quantize(query, mean);
        let (ctr_chunks, _) = self.centered_q.as_chunks::<DIM>();

        for (i, &raw) in all_raw.iter().enumerate() {
            if raw >= raw_cut && (unfiltered || matches_filter(i)) {
                // Rank admitted candidates by centered cosine to suppress hub distractors.
                let rank_score = match q_ctr.as_ref() {
                    Some(qc) => {
                        let ctr = (dot_i8(&ctr_chunks[i], &qc.q) as f32)
                            * (self.centered_scales[i] * qc.scale);
                        if ctr < CENTERED_MIN_COSINE {
                            continue;
                        }
                        ctr
                    }
                    None => raw,
                };
                admitted.push((i, rank_score));
            }
        }
        admitted
    }
}

struct Cache {
    generation: u64,
    workspace: String,
    model_id: String,
    shape: CacheShape,
    mean: [f32; DIM],
    centered_active: bool,
    n_eff: usize,
    vectors: SoaVectors,
}

#[derive(Default)]
pub(super) struct Embed {
    pub(super) encoder: Option<Arc<dyn Encoder>>,
    generation: u64,
    cache: Option<Cache>,
    /// Installed model, loaded on the first query that has vectors to rank.
    pub(super) model_dir: Option<PathBuf>,
    /// When true (persistent `fatfish rpc` readers), cap cold embed worker startup wait at
    /// 200 ms so interactive UI searches fall back to BM25 while the detached worker warms.
    /// One-shot CLI searches leave this false so sparse CLI queries still wait for vectors.
    pub(super) interactive_cold_cap: bool,
}

pub(super) const MISSING_SQL: &str = "SELECT p.rowid, p.payload_id, p.data FROM payloads p WHERE p.rowid>?4 AND p.modality='text' AND NOT EXISTS (SELECT 1 FROM embedding e WHERE e.workspace_id=p.workspace_id AND e.payload_id=p.payload_id AND e.model_id=?1) AND EXISTS (SELECT 1 FROM observation_payloads r JOIN observations o ON o.observation_id=r.observation_id AND o.workspace_id=r.workspace_id WHERE r.payload_id=p.payload_id AND r.workspace_id=p.workspace_id AND r.modality='text' AND r.expires_at_utc>?2 AND o.expires_at_utc>?2) ORDER BY p.rowid ASC LIMIT ?3";

const INSERT_SQL: &str = "INSERT INTO embedding (workspace_id, payload_id, model_id, vec_i8, created_at) SELECT p.workspace_id, p.payload_id, ?2, ?3, ?4 FROM payloads p WHERE p.payload_id=?1 AND EXISTS (SELECT 1 FROM observation_payloads r JOIN observations o ON o.observation_id=r.observation_id AND o.workspace_id=r.workspace_id WHERE r.payload_id=p.payload_id AND r.workspace_id=p.workspace_id AND r.modality='text' AND r.expires_at_utc>?5 AND o.expires_at_utc>?5) ON CONFLICT(workspace_id, payload_id) DO UPDATE SET model_id=excluded.model_id, vec_i8=excluded.vec_i8, created_at=excluded.created_at WHERE embedding.model_id<>excluded.model_id RETURNING payload_id";

/// Format 6 vector load (filtered path): sequential PK scan of `WITHOUT ROWID`
/// `embedding(workspace_id, payload_id)`, covering lookup on `observation_payloads`,
/// PK lookup on `observations`, zero `json_extract`. Plan pinned by `journal::tests::plans`.
pub(super) const LOAD_SQL: &str = "SELECT e.payload_id, r.observation_id, o.device_sequence, o.wall_start_utc, coalesce(o.feeder,''), e.vec_i8 FROM embedding e CROSS JOIN observation_payloads r ON r.payload_id=e.payload_id AND r.workspace_id=e.workspace_id AND r.modality='text' CROSS JOIN observations o ON o.observation_id=r.observation_id AND o.workspace_id=r.workspace_id WHERE e.workspace_id=?1 AND e.model_id=?2 AND e.payload_id>=?3 AND (e.payload_id>?3 OR r.observation_id>?4) AND r.expires_at_utc>?5 AND o.expires_at_utc>?5 ORDER BY e.payload_id, r.observation_id LIMIT 500";

/// Lean Format 6 vector load (empty filter): walks `WITHOUT ROWID` `embedding(workspace_id, payload_id)`
/// joined only to the `observation_payloads` covering index (no `observations` table lookups).
pub(super) const LOAD_LEAN_SQL: &str = "SELECT e.payload_id, r.observation_id, e.vec_i8 FROM embedding e CROSS JOIN observation_payloads r ON r.payload_id=e.payload_id AND r.workspace_id=e.workspace_id AND r.modality='text' WHERE e.workspace_id=?1 AND e.model_id=?2 AND e.payload_id>=?3 AND (e.payload_id>?3 OR r.observation_id>?4) AND r.expires_at_utc>?5 ORDER BY e.payload_id, r.observation_id LIMIT 500";

/// Tie-break metadata lookup for admitted lean-load candidates only.
pub(super) const CANDIDATE_META_SQL: &str = "SELECT o.observation_id, o.device_sequence, o.wall_start_utc FROM json_each(?2) j CROSS JOIN observations o ON o.observation_id=j.value AND o.workspace_id=?1 WHERE o.expires_at_utc>?3";

/// Keyset-paged live retained image observation IDs for `filter.images_only` on the hybrid path.
const LIVE_IMAGE_IDS_SQL: &str = "SELECT observation_id FROM observation_payloads WHERE workspace_id=?1 AND modality='image' AND expires_at_utc>?2 AND observation_id>?3 ORDER BY observation_id LIMIT 1000";

const META_CHUNK: usize = 500;

#[cfg(test)]
thread_local! {
    static EMBED_PROBE_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn take_embed_probe_runs() -> usize {
    EMBED_PROBE_RUNS.with(|c| c.replace(0))
}

impl Journal {
    pub fn set_encoder(&self, encoder: Arc<dyn Encoder>) {
        let mut embed = self.embed.borrow_mut();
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
        let (dir, cap_cold) = {
            let embed = self.embed.borrow();
            (embed.model_dir.clone()?, embed.interactive_cold_cap)
        };
        let loaded = if cap_cold {
            load_query_encoder(&dir)
        } else {
            load_installed_encoder(&dir)
        };
        match loaded {
            Ok(encoder) => {
                self.embed.borrow_mut().model_dir = None;
                self.set_encoder(Arc::clone(&encoder));
                Some(encoder)
            }
            Err(err) if err == "embed_ipc_warming" || err == "embed_ipc_circuit_open" => {
                // Keep `model_dir` so a subsequent query on a warm persistent reader
                // picks up the worker once cold warmup or circuit cooldown finishes.
                None
            }
            Err(_) => {
                self.embed.borrow_mut().model_dir = None;
                None
            }
        }
    }

    /// Encodes all missing payloads in batches using `encoder` on this open journal
    /// (preserving this handle's clock, e.g. for deterministic eval harnesses).
    pub fn backfill_with_encoder(&self, encoder: &dyn Encoder) -> Result<u64, String> {
        let mut stored = 0u64;
        let mut after_rowid = 0i64;
        loop {
            let (batch, next_rowid) = self.missing_batch_after(encoder.model_id(), after_rowid)?;
            if batch.is_empty() {
                return Ok(stored);
            }
            after_rowid = next_rowid;
            let refs: Vec<&str> = batch.iter().map(|(_, t)| t.as_str()).collect();
            let vecs = encoder.embed_documents(&refs)?;
            if vecs.len() != batch.len() {
                return Err("embedding_batch_mismatch".into());
            }
            stored += self.store_embeddings_batch(&batch, encoder.model_id(), &vecs)?;
        }
    }

    #[cfg(test)]
    pub(super) fn cache_shape(&self) -> Option<CacheShape> {
        self.embed.borrow().cache.as_ref().map(|c| c.shape)
    }

    pub(super) fn invalidate_vectors(&self) {
        let mut embed = self.embed.borrow_mut();
        embed.generation = embed.generation.wrapping_add(1);
        embed.cache = None;
    }

    #[cfg(test)]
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

    fn store_embeddings_batch(
        &self,
        batch: &[(String, Zeroizing<String>)],
        model_id: &str,
        vecs: &[Vec<f32>],
    ) -> Result<u64, String> {
        let now = canonical(&self.now())?;
        let mut prepared = Vec::with_capacity(batch.len());
        for ((id, _), vec) in batch.iter().zip(vecs.iter()) {
            prepared.push((id.as_str(), QuantizedVec::quantize(vec)?.to_bytes()));
        }
        let inserted = transaction(&self.db, || {
            let mut count = 0u64;
            for (id, blob) in &prepared {
                let rows = self.db.query(
                    INSERT_SQL,
                    &[
                        Param::Text(id),
                        Param::Text(model_id),
                        Param::Blob(blob),
                        Param::Text(&now),
                        Param::Text(&now),
                    ],
                )?;
                if !rows.is_empty() {
                    count += 1;
                }
            }
            Ok(count)
        })?;
        if inserted > 0 {
            self.invalidate_vectors();
        }
        Ok(inserted)
    }

    fn missing_batch_after(
        &self,
        model_id: &str,
        after_rowid: i64,
    ) -> Result<(MissingBatch, i64), String> {
        let now = canonical(&self.now())?;
        let rows = self.db.query(
            MISSING_SQL,
            &[
                Param::Text(model_id),
                Param::Text(&now),
                Param::Integer(BATCH),
                Param::Integer(after_rowid),
            ],
        )?;
        let mut last_rowid = after_rowid;
        let mut batch: Vec<(String, Zeroizing<String>)> = Vec::with_capacity(rows.len());
        for row in rows {
            last_rowid = integer(row[0].clone())?;
            let Cell::Blob(data) = &row[2] else {
                continue;
            };
            batch.push((
                text(&row[1])?.to_owned(),
                Zeroizing::new(schema::text_body_trusted(data)?.to_string()),
            ));
        }
        Ok((batch, last_rowid))
    }

    /// `None` keeps the caller's bm25 query. `Some` is fused order, at most `cap`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn try_fuse(
        &self,
        workspace: &WorkspaceId,
        fts: &str,
        raw_query: &str,
        joiner: &str,
        filter: &Filter,
        now: &str,
        cap: usize,
    ) -> Result<Option<Vec<String>>, String> {
        let (since, feeders) = super::read::filter_params(filter)?;
        let (model, cache_warm_nonempty) = {
            let embed = self.embed.borrow();
            let model = embed
                .encoder
                .as_ref()
                .map_or(MODEL_ID.to_owned(), |encoder| encoder.model_id().to_owned());
            let warm = embed.cache.as_ref().is_some_and(|cache| {
                cache.generation == embed.generation
                    && cache.workspace == workspace.as_str()
                    && cache.model_id == model
                    && !cache.vectors.is_empty()
            });
            (model, warm)
        };
        if !cache_warm_nonempty {
            #[cfg(test)]
            EMBED_PROBE_RUNS.with(|c| c.set(c.get() + 1));
            let has_vec = self.db.scalar(
                "SELECT 1 FROM embedding WHERE workspace_id=?1 AND model_id=?2 LIMIT 1",
                &[Param::Text(workspace.as_str()), Param::Text(&model)],
            )?;
            if has_vec == Cell::Null {
                return Ok(None);
            }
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
        let vectors = self.rank_vectors(
            &model,
            &query,
            workspace.as_str(),
            filter,
            &since,
            now,
            pool,
        )?;
        if vectors.is_empty() {
            return Ok(None);
        }
        let mut bm25 = self.bm25_ranks(
            fts,
            workspace,
            now,
            &since,
            &feeders,
            filter.images_only,
            pool,
        )?;
        if bm25.is_empty()
            && let Some(expanded) = super::read::typo::expand_fts_query(
                &self.db,
                workspace.as_str(),
                raw_query,
                joiner,
            )?
        {
            bm25 = self.bm25_ranks(
                &expanded,
                workspace,
                now,
                &since,
                &feeders,
                filter.images_only,
                pool,
            )?;
        }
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
        partial_top_k(&mut ranked, cap, |a, b| {
            b.1.score
                .total_cmp(&a.1.score)
                .then_with(|| b.1.wall.cmp(&a.1.wall))
                .then_with(|| b.1.sequence.cmp(&a.1.sequence))
                .then_with(|| a.0.cmp(&b.0))
        });
        Ok(Some(ranked.into_iter().map(|(id, _)| id).collect()))
    }

    #[allow(clippy::too_many_arguments)]
    fn bm25_ranks(
        &self,
        fts: &str,
        workspace: &WorkspaceId,
        now: &str,
        since: &str,
        feeders: &str,
        images_only: bool,
        pool: usize,
    ) -> Result<Vec<(String, String, i64)>, String> {
        let limit = pool.min(i64::MAX as usize) as i64;
        let sql = if images_only {
            super::read::SEARCH_IMAGES_SQL
        } else {
            super::read::SEARCH_SQL
        };
        let rows = self.ranked(
            sql,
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

    #[allow(clippy::too_many_arguments)]
    fn rank_vectors(
        &self,
        model: &str,
        query: &[f32],
        workspace: &str,
        filter: &Filter,
        since: &str,
        now: &str,
        cap: usize,
    ) -> Result<Vec<(String, String, i64, f32)>, String> {
        let shape = if since.is_empty() && filter.feeders.is_empty() {
            CacheShape::Lean
        } else {
            CacheShape::Full
        };
        self.rank_vectors_with_shape(model, query, workspace, filter, since, now, cap, shape)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn rank_vectors_with_shape(
        &self,
        model: &str,
        query: &[f32],
        workspace: &str,
        filter: &Filter,
        since: &str,
        now: &str,
        cap: usize,
        shape: CacheShape,
    ) -> Result<Vec<(String, String, i64, f32)>, String> {
        let live_images = if filter.images_only {
            let ids = self.live_image_ids(workspace, now)?;
            if ids.is_empty() {
                return Ok(Vec::new());
            }
            Some(ids)
        } else {
            None
        };
        self.ensure_cache(workspace, model, shape)?;
        let embed = self.embed.borrow();
        let cache = embed.cache.as_ref().ok_or("embedding_cache")?;
        if cache.vectors.is_empty() || cap == 0 {
            return Ok(Vec::new());
        }

        let has_meta = cache.shape == CacheShape::Full;
        let mut admitted = cache.vectors.score_candidates_filtered(
            &cache.mean,
            cache.centered_active,
            cache.n_eff,
            query,
            filter,
            since,
            live_images.as_ref(),
        );
        if admitted.is_empty() {
            return Ok(Vec::new());
        }

        if has_meta {
            let meta = &cache.vectors.meta;
            partial_top_k(&mut admitted, cap, |a, b| {
                let ma = &meta[a.0];
                let mb = &meta[b.0];
                b.1.total_cmp(&a.1)
                    .then_with(|| mb.wall.cmp(&ma.wall))
                    .then_with(|| mb.sequence.cmp(&ma.sequence))
                    .then_with(|| ma.id.cmp(&mb.id))
            });
            return Ok(admitted
                .into_iter()
                .map(|(i, score)| {
                    let m = &meta[i];
                    (m.id.clone(), m.wall.clone(), m.sequence, score)
                })
                .collect());
        }

        let scored_lean: Vec<(String, f32)> = admitted
            .into_iter()
            .map(|(i, score)| (cache.vectors.meta[i].id.clone(), score))
            .collect();
        drop(embed);

        let mut scored = self.attach_candidate_meta(workspace, now, scored_lean)?;
        partial_top_k(&mut scored, cap, |a, b| {
            b.3.total_cmp(&a.3)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| a.0.cmp(&b.0))
        });
        Ok(scored)
    }

    fn live_image_ids(&self, workspace: &str, now: &str) -> Result<HashSet<String>, String> {
        let mut ids = HashSet::new();
        let mut after = String::new();
        loop {
            let rows = self.db.query(
                LIVE_IMAGE_IDS_SQL,
                &[
                    Param::Text(workspace),
                    Param::Text(now),
                    Param::Text(&after),
                ],
            )?;
            let count = rows.len();
            ids.reserve(count);
            for row in rows {
                let id = text(&row[0])?.to_owned();
                after.clone_from(&id);
                ids.insert(id);
            }
            if count < 1000 {
                break;
            }
        }
        Ok(ids)
    }

    fn attach_candidate_meta(
        &self,
        workspace: &str,
        now: &str,
        candidates: Vec<(String, f32)>,
    ) -> Result<Vec<(String, String, i64, f32)>, String> {
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        let mut meta: BTreeMap<String, (i64, String)> = BTreeMap::new();
        for chunk in candidates.chunks(META_CHUNK) {
            let ids: Vec<&str> = chunk.iter().map(|(id, _)| id.as_str()).collect();
            let ids_json = serde_json::to_string(&ids).map_err(|_| "journal_read_failed")?;
            let rows = self.db.query(
                CANDIDATE_META_SQL,
                &[
                    Param::Text(workspace),
                    Param::Text(&ids_json),
                    Param::Text(now),
                ],
            )?;
            for row in rows {
                let id = text(&row[0])?.to_owned();
                let seq = integer(row[1].clone())?;
                let wall = text(&row[2])?.to_owned();
                meta.insert(id, (seq, wall));
            }
        }
        let mut out = Vec::with_capacity(candidates.len());
        for (id, score) in candidates {
            if let Some((seq, wall)) = meta.remove(&id) {
                out.push((id, wall, seq, score));
            }
        }
        Ok(out)
    }

    fn ensure_cache(&self, workspace: &str, model: &str, shape: CacheShape) -> Result<(), String> {
        loop {
            let generation = {
                let embed = self.embed.borrow();
                if embed.cache.as_ref().is_some_and(|cache| {
                    cache.generation == embed.generation
                        && cache.workspace == workspace
                        && cache.model_id == model
                        && (cache.shape == CacheShape::Full || shape == CacheShape::Lean)
                }) {
                    return Ok(());
                }
                embed.generation
            };
            let cache = self.load_vectors(generation, workspace, model, shape)?;
            let mut embed = self.embed.borrow_mut();
            if embed.generation == generation {
                embed.cache = Some(cache);
                return Ok(());
            }
        }
    }

    fn load_vectors(
        &self,
        generation: u64,
        workspace: &str,
        model: &str,
        shape: CacheShape,
    ) -> Result<Cache, String> {
        let now = canonical(&self.now())?;
        let mut raw_q: Vec<i8> = Vec::new();
        let mut raw_scales: Vec<f32> = Vec::new();
        let mut is_new_payload: Vec<u8> = Vec::new();
        let mut feeder_tags: Vec<u8> = Vec::new();
        let mut wall_ns: Vec<i64> = Vec::new();
        let mut meta: Vec<VecMeta> = Vec::new();
        let mut sum = [0.0f64; DIM];
        let mut n_eff = 0usize;
        let mut prev_payload: Option<String> = None;

        let mut after_payload = String::new();
        let mut after_obs = String::new();
        let sql = match shape {
            CacheShape::Lean => LOAD_LEAN_SQL,
            CacheShape::Full => LOAD_SQL,
        };
        loop {
            let batch = self.db.query(
                sql,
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
                let (sequence, wall, feeder, raw) = match shape {
                    CacheShape::Lean => {
                        let Cell::Blob(bytes) = &row[2] else {
                            continue;
                        };
                        let Some(raw) = QuantizedVec::from_bytes(bytes) else {
                            continue;
                        };
                        (0, String::new(), None, raw)
                    }
                    CacheShape::Full => {
                        let Cell::Blob(bytes) = &row[5] else {
                            continue;
                        };
                        let Some(raw) = QuantizedVec::from_bytes(bytes) else {
                            continue;
                        };
                        (
                            integer(row[2].clone())?,
                            text(&row[3])?.to_owned(),
                            Some(text(&row[4])?),
                            raw,
                        )
                    }
                };
                let is_new = prev_payload.as_deref() != Some(payload_id.as_str());
                if is_new {
                    let deq = raw.dequantize();
                    for (acc, &v) in sum.iter_mut().zip(deq.iter()) {
                        *acc += f64::from(v);
                    }
                    n_eff += 1;
                    prev_payload = Some(payload_id);
                }
                raw_q.extend_from_slice(&raw.q);
                raw_scales.push(raw.scale);
                is_new_payload.push(u8::from(is_new));
                if let Some(feeder) = feeder {
                    feeder_tags.push(feeder_tag(feeder));
                    wall_ns.push(parse_wall_ns_compact(&wall));
                }
                meta.push(VecMeta {
                    id: obs_id,
                    sequence,
                    wall,
                });
            }
            if batch.len() < 500 {
                break;
            }
        }

        // Compute per-workspace centroid over unique payload vectors.
        let mut mean = [0.0f32; DIM];
        if n_eff > 0 {
            let inv = 1.0 / (n_eff as f64);
            for (dst, &s) in mean.iter_mut().zip(sum.iter()) {
                *dst = (s * inv) as f32;
            }
        }

        let mut spread_sum = 0.0f64;
        let mut spread_count = 0usize;
        let mut centered_q = Vec::with_capacity(raw_q.len());
        let mut centered_scales = Vec::with_capacity(raw_scales.len());
        let (raw_chunks, _) = raw_q.as_chunks::<DIM>();
        for ((chunk, &scale), &is_new) in raw_chunks.iter().zip(&raw_scales).zip(&is_new_payload) {
            let mut diff = [0.0f32; DIM];
            let mut norm_sq = 0.0f32;
            for i in 0..DIM {
                let d = f32::from(chunk[i]) * scale - mean[i];
                diff[i] = d;
                norm_sq += d * d;
            }
            let norm = norm_sq.sqrt();
            if is_new != 0 {
                spread_sum += f64::from(norm);
                spread_count += 1;
            }
            let centered = if norm > 1e-5 {
                let inv = 1.0 / norm;
                for d in &mut diff {
                    *d *= inv;
                }
                QuantizedVec::quantize(&diff).unwrap_or(QuantizedVec { scale, q: *chunk })
            } else {
                QuantizedVec {
                    scale: 0.0,
                    q: [0i8; DIM],
                }
            };
            centered_q.extend_from_slice(&centered.q);
            centered_scales.push(centered.scale);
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
            shape,
            mean,
            centered_active,
            n_eff,
            vectors: SoaVectors {
                raw_q,
                raw_scales,
                centered_q,
                centered_scales,
                is_new_payload,
                feeder_tags,
                wall_ns,
                meta,
            },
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

pub(super) fn center_and_quantize(query: &[f32], mean: &[f32; DIM]) -> Option<QuantizedVec> {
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
pub(super) fn robust_location_scale(scores: &mut [f32]) -> (f32, f32) {
    let n = scores.len();
    let mid = n / 2;
    let (_, med_ref, _) = scores.select_nth_unstable_by(mid, f32::total_cmp);
    let median = *med_ref;

    for s in scores.iter_mut() {
        *s = (*s - median).abs();
    }
    let (_, mad_ref, _) = scores.select_nth_unstable_by(mid, f32::total_cmp);
    let sigma_mad = 1.4826 * *mad_ref;
    let scale = sigma_mad.max(ROBUST_SCALE_FLOOR);
    (median, scale)
}

#[cfg(test)]
pub(crate) fn backfill_installed(
    directory: &Path,
    key: &[u8],
    model: &Path,
) -> Result<u64, String> {
    backfill_installed_clocked(directory, key, model, None)
}

#[cfg(any(feature = "embed-ort", test))]
pub(super) trait EncoderHandle {
    fn as_encoder(&self) -> &dyn Encoder;
}

#[cfg(test)]
impl EncoderHandle for &dyn Encoder {
    fn as_encoder(&self) -> &dyn Encoder {
        *self
    }
}

#[cfg(feature = "embed-ort")]
impl EncoderHandle for Arc<dyn Encoder> {
    fn as_encoder(&self) -> &dyn Encoder {
        self.as_ref()
    }
}

/// Encodes missing text payloads using a caller-supplied journal opener (preserving
/// lock-wait backoff and workspace checks without a redundant open/drop round trip).
pub(crate) fn backfill_installed_with<Err: From<String>>(
    model: &Path,
    wait: std::time::Duration,
    open: impl FnMut() -> Result<Journal, Err>,
) -> Result<u64, Err> {
    #[cfg(feature = "embed-ort")]
    {
        let _running = match embed_lock(model) {
            EmbedLock::Acquired(file) => Some(file),
            EmbedLock::Busy => return Ok(0),
            EmbedLock::Unavailable => None,
        };
        backfill_batches(MODEL_ID, wait, open, || load_installed_encoder(model))
    }
    #[cfg(not(feature = "embed-ort"))]
    {
        let _ = (model, wait);
        let mut open = open;
        drop(open()?);
        Ok(0)
    }
}

#[cfg(test)]
fn backfill_installed_clocked(
    directory: &Path,
    key: &[u8],
    model: &Path,
    clock: Option<&Rc<dyn WallClock>>,
) -> Result<u64, String> {
    #[cfg(feature = "embed-ort")]
    {
        let cipher = VerifiedCipher::linked()?;
        backfill_installed_with(model, std::time::Duration::ZERO, || {
            let open_clock = clock.map(|c| Box::new(c.clone()) as Box<dyn WallClock>);
            Journal::open_clocked(&cipher, directory, key, false, open_clock, None)
        })
    }
    #[cfg(not(feature = "embed-ort"))]
    {
        let _ = (directory, key, model, clock);
        Ok(0)
    }
}

#[cfg(feature = "embed-ort")]
enum EmbedLock {
    Acquired(fs::File),
    Busy,
    Unavailable,
}

/// One backfill at a time: the flock on `models/embed.lock` is released
/// when the returned file closes, or the process exits.
#[cfg(feature = "embed-ort")]
fn embed_lock(model: &Path) -> EmbedLock {
    let Some(parent) = model.parent() else {
        return EmbedLock::Unavailable;
    };
    let Ok(lock) = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(parent.join("embed.lock"))
    else {
        return EmbedLock::Unavailable;
    };
    // SAFETY: a valid open fd; the lock lives as long as the file.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        EmbedLock::Acquired(lock)
    } else if std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock {
        EmbedLock::Busy
    } else {
        EmbedLock::Unavailable
    }
}

#[cfg(test)]
pub(crate) fn backfill(directory: &Path, key: &[u8], encoder: &dyn Encoder) -> Result<u64, String> {
    let cipher = VerifiedCipher::linked()?;
    backfill_with(&cipher, directory, key, encoder, None)
}

/// Like [`backfill`], using `clock` for expiry and timestamp checks instead of system time.
#[cfg(test)]
pub(crate) fn backfill_at(
    directory: &Path,
    key: &[u8],
    encoder: &dyn Encoder,
    clock: Rc<dyn WallClock>,
) -> Result<u64, String> {
    let cipher = VerifiedCipher::linked()?;
    backfill_with(&cipher, directory, key, encoder, Some(&clock))
}

#[cfg(test)]
pub(crate) fn backfill_with(
    cipher: &VerifiedCipher,
    directory: &Path,
    key: &[u8],
    encoder: &dyn Encoder,
    clock: Option<&Rc<dyn WallClock>>,
) -> Result<u64, String> {
    backfill_batches(
        encoder.model_id(),
        std::time::Duration::ZERO,
        || {
            let open_clock = clock.map(|c| Box::new(c.clone()) as Box<dyn WallClock>);
            Journal::open_clocked(cipher, directory, key, false, open_clock, None)
        },
        || Ok(encoder),
    )
}

#[cfg(any(feature = "embed-ort", test))]
pub(super) fn backfill_batches<E: EncoderHandle, Err: From<String>>(
    model_id: &str,
    wait: std::time::Duration,
    mut open: impl FnMut() -> Result<Journal, Err>,
    load_encoder: impl FnOnce() -> Result<E, String>,
) -> Result<u64, Err> {
    let mut journal = open()?;
    let (mut dev, mut ino, mut dv, mut sv) = journal.db_state_stamp().map_err(Err::from)?;
    let (mut batch, mut after_rowid) = journal
        .missing_batch_after(model_id, 0)
        .map_err(Err::from)?;
    if batch.is_empty() {
        return Ok(0);
    }
    // Keep SQLCipher open across batches while releasing writer.lock whenever the encoder runs,
    // so concurrent writers never stall behind inference and per-batch write locks stay short.
    journal.release_writer_lock();
    let encoder = load_encoder().map_err(Err::from)?;
    let encoder = encoder.as_encoder();
    let enc_model_id = encoder.model_id();
    let mut stored = 0u64;
    while !batch.is_empty() {
        let refs: Vec<&str> = batch.iter().map(|(_, t)| t.as_str()).collect();
        let vecs = encoder.embed_documents(&refs).map_err(Err::from)?;
        if vecs.len() != batch.len() {
            return Err(Err::from("embedding_batch_mismatch".into()));
        }
        journal
            .acquire_writer_lock_waiting(wait)
            .map_err(Err::from)?;
        let same_db = journal
            .sync_writer_after_unlock(dev, ino, &mut dv, &mut sv)
            .map_err(Err::from)?;
        if !same_db {
            drop(journal);
            journal = open()?;
            (dev, ino, dv, sv) = journal.db_state_stamp().map_err(Err::from)?;
        }
        stored += journal
            .store_embeddings_batch(&batch, enc_model_id, &vecs)
            .map_err(Err::from)?;
        let (next_batch, next_rowid) = journal
            .missing_batch_after(enc_model_id, after_rowid)
            .map_err(Err::from)?;
        journal.release_writer_lock();
        batch = next_batch;
        after_rowid = next_rowid;
    }
    Ok(stored)
}
