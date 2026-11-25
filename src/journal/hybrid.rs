//! Embeddings beside bm25. `fatfish embed --backfill` encodes stored text;
//! capture never loads the model. Search fuses the two lists only when a
//! vector exists. No model, or no vectors: the bm25 query is unchanged.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::read::SEARCH_SQL;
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
        "2a50a63e7f41f8d4d551d3ee47248df3864f6540109fce8ad520ca3b51af4b70",
    ),
];
const DIM: usize = 256;
const VEC_BYTES: usize = DIM * 4;
/// k=60, plus +0.05 for rank 0 and +0.02 for ranks 1 and 2 (QMD).
const RRF_K: f64 = 60.0;
/// A vector-only row below this cosine is not a hit.
const MIN_COSINE: f32 = 0.3;
/// Vectors fuse only when the best one reaches this cosine, so an unrelated
/// query falls back to bm25 and still misses. EmbeddingGemma scores every
/// row at 0.6 or more; on search-eval v1 no-answer queries peak at 0.716 and
/// answerable ones start at 0.727 (FAT-13).
const MIN_TOP_COSINE: f32 = 0.72;
const BATCH: i64 = 8;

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

fn rrf(rank: usize) -> f64 {
    let bonus = match rank {
        0 => 0.05,
        1 | 2 => 0.02,
        _ => 0.0,
    };
    1.0 / (RRF_K + rank as f64 + 1.0) + bonus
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
    sequence: i64,
    wall: String,
    workspace: String,
    feeder: String,
    vec: Vec<f32>,
}

struct Cache {
    generation: u64,
    model_id: String,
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

const MISSING_SQL: &str = "SELECT p.payload_id, p.data FROM payloads p WHERE p.modality='text' AND NOT EXISTS (SELECT 1 FROM embedding e WHERE e.payload_id=p.payload_id AND e.model_id=?1) AND EXISTS (SELECT 1 FROM observation_payloads r JOIN observation_expiry x ON x.observation_id=r.observation_id WHERE r.payload_id=p.payload_id AND r.modality='text' AND r.expires_at_utc>?2 AND x.expires_at_utc>?2) LIMIT ?3";

const INSERT_SQL: &str = "INSERT INTO embedding (payload_id, model_id, dim, dtype, vec, created_at) SELECT ?1, ?2, 256, 'f32', ?3, ?4 WHERE EXISTS (SELECT 1 FROM observation_payloads r JOIN observation_expiry e ON e.observation_id=r.observation_id WHERE r.payload_id=?1 AND r.modality='text' AND r.expires_at_utc>?5 AND e.expires_at_utc>?5) ON CONFLICT(payload_id) DO UPDATE SET model_id=excluded.model_id, vec=excluded.vec, created_at=excluded.created_at WHERE embedding.model_id<>excluded.model_id RETURNING payload_id";

const LOAD_SQL: &str = "SELECT r.observation_id, o.workspace_id, o.device_sequence, o.wall_start_utc, coalesce(json_extract(o.envelope_json,'$.source.agent.feeder'),''), e.vec FROM embedding e JOIN observation_payloads r ON r.payload_id=e.payload_id AND r.modality='text' AND r.expires_at_utc>?1 JOIN observation_expiry x ON x.observation_id=r.observation_id AND x.expires_at_utc>?1 JOIN observations o ON o.observation_id=r.observation_id WHERE e.model_id=?2 AND r.observation_id>?3 ORDER BY r.observation_id LIMIT 500";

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

    /// The attached encoder, or the installed model loaded once on first use.
    fn query_encoder(&self) -> Option<Arc<dyn Encoder>> {
        if let Some(encoder) = self.embed.borrow().encoder.clone() {
            return Some(encoder);
        }
        let dir = self.embed.borrow_mut().model_dir.take()?;
        let encoder = load_installed(&dir)?;
        self.set_encoder(Arc::clone(&encoder));
        Some(encoder)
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
            let Ok(body) = schema::text_body(data) else {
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
        if vec.len() != DIM {
            return Err("embedding_dim".into());
        }
        let blob = pack_vec(vec);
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

    fn missing_batch(&self, model_id: &str) -> Result<Vec<(String, String)>, String> {
        let now = canonical(&self.now())?;
        let rows = self.db.query(
            MISSING_SQL,
            &[
                Param::Text(model_id),
                Param::Text(&now),
                Param::Integer(BATCH),
            ],
        )?;
        let mut batch = Vec::new();
        for row in rows {
            let Cell::Blob(data) = &row[1] else {
                continue;
            };
            batch.push((
                text(&row[0])?.to_owned(),
                schema::text_body(data)?.to_string(),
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
        let (since, feeders) = super::read::filter_params(filter)?;
        let model = self
            .embed
            .borrow()
            .encoder
            .as_ref()
            .map_or(MODEL_ID.to_owned(), |encoder| encoder.model_id().to_owned());
        if self.db.scalar(
            "SELECT 1 FROM embedding WHERE model_id=?1 LIMIT 1",
            &[Param::Text(&model)],
        )? == Cell::Null
        {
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
        let vectors = self.rank_vectors(&model, &query, workspace.as_str(), filter, &since, cap)?;
        if vectors.first().is_none_or(|best| best.2 < MIN_TOP_COSINE) {
            return Ok(None);
        }
        let bm25 = self.bm25_ranks(fts, workspace, now, &since, &feeders)?;
        let mut scores: BTreeMap<String, (f64, i64)> = BTreeMap::new();
        for (rank, (id, sequence)) in bm25.into_iter().enumerate() {
            scores.insert(id, (rrf(rank), sequence));
        }
        for (rank, (id, sequence, _)) in vectors.into_iter().enumerate() {
            let entry = scores.entry(id).or_insert((0.0, sequence));
            entry.0 += rrf(rank);
            entry.1 = sequence;
        }
        let mut ranked: Vec<(String, f64, i64)> = scores
            .into_iter()
            .map(|(id, (score, sequence))| (id, score, sequence))
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.2.cmp(&a.2)).then(a.0.cmp(&b.0)));
        ranked.truncate(cap);
        Ok(Some(ranked.into_iter().map(|(id, _, _)| id).collect()))
    }

    fn bm25_ranks(
        &self,
        fts: &str,
        workspace: &WorkspaceId,
        now: &str,
        since: &str,
        feeders: &str,
    ) -> Result<Vec<(String, i64)>, String> {
        let rows = Zeroizing::new(self.db.query(
            SEARCH_SQL,
            &[
                Param::Text(fts),
                Param::Text(workspace.as_str()),
                Param::Text(now),
                Param::Text(since),
                Param::Text(feeders),
                Param::Integer(100),
            ],
        )?);
        let mut ranks = Vec::new();
        for row in rows.iter() {
            let value: serde_json::Value =
                serde_json::from_str(text(&row[0])?).map_err(|_| "journal_read_failed")?;
            let id = value["observation_id"]
                .as_str()
                .ok_or("journal_read_failed")?
                .to_owned();
            let sequence = value["device_sequence"]
                .as_str()
                .ok_or("journal_read_failed")?
                .parse()
                .map_err(|_| "journal_read_failed")?;
            ranks.push((id, sequence));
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
    ) -> Result<Vec<(String, i64, f32)>, String> {
        self.ensure_cache(model)?;
        let embed = self.embed.borrow();
        let rows = &embed.cache.as_ref().ok_or("embedding_cache")?.rows;
        let mut scored = Vec::new();
        for row in rows {
            if row.workspace != workspace {
                continue;
            }
            if !since.is_empty() && row.wall.as_str() < since {
                continue;
            }
            if !filter.feeders.is_empty()
                && !filter
                    .feeders
                    .iter()
                    .any(|feeder| feeder.id() == row.feeder)
            {
                continue;
            }
            let score = dot(&row.vec, query);
            if score >= MIN_COSINE {
                scored.push((row.id.clone(), row.sequence, score));
            }
        }
        drop(embed);
        scored.sort_by(|a, b| b.2.total_cmp(&a.2).then(b.1.cmp(&a.1)).then(a.0.cmp(&b.0)));
        scored.truncate(cap);
        Ok(scored)
    }

    fn ensure_cache(&self, model: &str) -> Result<(), String> {
        loop {
            let generation = {
                let embed = self.embed.borrow();
                if embed.cache.as_ref().is_some_and(|cache| {
                    cache.generation == embed.generation && cache.model_id == model
                }) {
                    return Ok(());
                }
                embed.generation
            };
            let rows = self.load_vectors(model)?;
            let mut embed = self.embed.borrow_mut();
            if embed.generation == generation {
                embed.cache = Some(Cache {
                    generation,
                    model_id: model.to_owned(),
                    rows,
                });
                return Ok(());
            }
        }
    }

    fn load_vectors(&self, model: &str) -> Result<Vec<VecRow>, String> {
        let now = canonical(&self.now())?;
        let mut rows = Vec::new();
        let mut after = String::new();
        loop {
            let batch = self.db.query(
                LOAD_SQL,
                &[Param::Text(&now), Param::Text(model), Param::Text(&after)],
            )?;
            if batch.is_empty() {
                break;
            }
            for row in &batch {
                let Cell::Blob(bytes) = &row[5] else {
                    continue;
                };
                let Some(vec) = unpack_vec(bytes) else {
                    continue;
                };
                let id = text(&row[0])?.to_owned();
                after.clone_from(&id);
                rows.push(VecRow {
                    id,
                    workspace: text(&row[1])?.to_owned(),
                    sequence: integer(row[2].clone())?,
                    wall: text(&row[3])?.to_owned(),
                    feeder: text(&row[4])?.to_owned(),
                    vec,
                });
            }
            if batch.len() < 500 {
                break;
            }
        }
        Ok(rows)
    }

    pub(super) fn records_for(
        &self,
        workspace: &WorkspaceId,
        ids: &[String],
    ) -> Result<Vec<Record>, String> {
        let mut records = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(record) = self.item(workspace, id)? {
                records.push(record);
            }
        }
        Ok(records)
    }
}

pub fn backfill_installed(directory: &Path, key: &[u8], model: &Path) -> Result<u64, String> {
    #[cfg(feature = "embed-ort")]
    {
        let Some(_running) = embed_lock(model) else {
            return Ok(0);
        };
        let cipher = VerifiedCipher::linked()?;
        let missing =
            Journal::open_with(&cipher, directory, key, false)?.missing_batch(MODEL_ID)?;
        if missing.is_empty() {
            return Ok(0);
        }
        let encoder = load_gemma(model)?;
        backfill_with(&cipher, directory, key, &encoder)
    }
    #[cfg(not(feature = "embed-ort"))]
    {
        let _ = (directory, key, model);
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
    backfill_with(&cipher, directory, key, encoder)
}

pub(crate) fn backfill_with(
    cipher: &VerifiedCipher,
    directory: &Path,
    key: &[u8],
    encoder: &dyn Encoder,
) -> Result<u64, String> {
    let mut stored = 0u64;
    loop {
        let journal = Journal::open_with(cipher, directory, key, false)?;
        let batch = journal.missing_batch(encoder.model_id())?;
        drop(journal);
        if batch.is_empty() {
            return Ok(stored);
        }
        let mut encoded = Vec::with_capacity(batch.len());
        for (id, text) in batch {
            encoded.push((id, encoder.embed_document(&text)?));
        }
        let journal = Journal::open_with(cipher, directory, key, false)?;
        for (id, vec) in &encoded {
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

fn load_installed(dir: &Path) -> Option<Arc<dyn Encoder>> {
    #[cfg(feature = "embed-ort")]
    {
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

fn pack_vec(vec: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(VEC_BYTES);
    for value in vec {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

fn unpack_vec(bytes: &[u8]) -> Option<Vec<f32>> {
    if bytes.len() != VEC_BYTES {
        return None;
    }
    Some(
        bytes
            .chunks_exact(4)
            .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            .collect(),
    )
}

fn dot(left: &[f32], right: &[f32]) -> f32 {
    left.iter().zip(right).map(|(a, b)| a * b).sum()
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
fn load_gemma(dir: &Path) -> Result<super::gemma::Gemma, String> {
    super::gemma::load(dir)
}

/// What the format-4 build opened. Format 5 is not in that list, so that
/// build refuses a format-5 store (`journal_schema_version_blocked`, exit 2).
#[cfg(test)]
pub fn format_4_build_opens(stored: &str) -> bool {
    matches!(stored, "2" | "3" | "4")
}
