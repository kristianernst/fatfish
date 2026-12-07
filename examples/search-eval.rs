//! FAT-5 / FAT-26 search-quality eval (measurement only). Dev example, not a product
//! binary: `cargo run --example search-eval` via `scripts/search-eval.sh`.
//! Temp journal, pinned clock, synthetic fixtures under
//! tests/fixtures/search-eval/. Reports recall@5, recall@10 and MRR overall
//! and per case type. Exit 0 when the harness finishes scoring; non-zero only
//! if ingest/search/fixture loading breaks. Scores never fail the build.
//!
//! Default mode is v1 lexical (bm25). Opt into hybrid with `--mode hybrid` and
//! on-disk `FATFISH_EVAL_MODEL` + `FATFISH_EVAL_RUNTIME` (never downloads).
//! Opt into v2 scale & calibration testing with `--v2` (default 2000 deterministic
//! seeded synthetic distractors, 20 no-answer queries, evergreen + recency cases,
//! and `--mode synthetic-hybrid` with anisotropic cone embeddings + i8 vs f32 check).

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fatfish_spikes::engine::{Ask, Engine, Paths, Query, Reads, Status};
use fatfish_spikes::journal::{
    self, Encoder, MODEL_ID, QuantizedVec, attach_installed_model, extreme_value_z_top,
    relative_z_cut,
};
use fatfish_spikes::policy::clock::{ManualClock, WallClock};
use fatfish_spikes::policy::ids::Feeder;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Pinned "now" after ingest. All corpus times sit inside the 30-day window
/// ending here.
const NOW: &str = "2026-11-06T12:00:00Z";
const LIMIT: usize = 10;
const DEFAULT_V2_DISTRACTORS: usize = 2000;
const DEFAULT_SEED: u64 = 20_261_206;
const DIM: usize = 256;

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Lexical,
    Hybrid,
    SyntheticHybrid,
}

struct Options {
    mode: Mode,
    v2: bool,
    distractors: usize,
    seed: u64,
}

#[derive(Deserialize)]
struct QueryCase {
    id: String,
    #[serde(rename = "type")]
    case_type: String,
    query: String,
    expected: Vec<String>,
}

fn main() {
    let code = match run() {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("search-eval: {err}");
            2
        }
    };
    std::process::exit(code);
}

fn run() -> Result<(), String> {
    let opts = parse_options(env::args().skip(1))?;
    let version = if opts.v2 { "v2" } else { "v1" };

    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/search-eval");
    let corpus =
        fs::read_to_string(fixtures.join("corpus.jsonl")).map_err(|e| format!("corpus: {e}"))?;
    let mut times: BTreeMap<String, String> = serde_json::from_str(
        &fs::read_to_string(fixtures.join("corpus.captured_at.json"))
            .map_err(|e| format!("corpus.captured_at: {e}"))?,
    )
    .map_err(|e| format!("corpus.captured_at json: {e}"))?;
    let mut queries: Vec<QueryCase> = serde_json::from_str(
        &fs::read_to_string(fixtures.join("queries.json")).map_err(|e| format!("queries: {e}"))?,
    )
    .map_err(|e| format!("queries json: {e}"))?;
    if queries.is_empty() {
        return Err("queries.json is empty".into());
    }

    let mut full_corpus = corpus;
    if opts.v2 {
        append_v2_fixtures(&mut full_corpus, &mut times, &mut queries);
    }

    let labelled_refs = labelled_refs(&full_corpus)?;
    let earliest = earliest_time(&times)?;
    let temp = Temp(make_eval_temp_dir()?);
    let dir = temp.0.clone();
    let paths = Paths::under(&dir).map_err(|e| e.code.to_owned())?;
    // Start at the earliest stamp so ManualClock only advances.
    let clock = Rc::new(ManualClock::new(earliest));
    let wall: Rc<dyn WallClock> = clock.clone();
    Engine::init(&paths, wall.clone(), Duration::ZERO).map_err(|e| e.code.to_owned())?;
    let mut engine =
        Engine::open(&paths, wall.clone(), Duration::ZERO).map_err(|e| e.code.to_owned())?;
    for feeder in Feeder::ALL {
        engine
            .set_source(feeder, Ask::Enable)
            .map_err(|e| e.code.to_owned())?;
    }

    ingest_corpus(&mut engine, &clock, &full_corpus, &times)?;
    set_clock(&clock, NOW)?;

    let mut all_docs: Vec<(String, String)> = corpus_docs(&full_corpus)?;
    if opts.distractors > 0 {
        let synth = generate_distractors(opts.distractors, opts.seed);
        ingest_distractors(&mut engine, &synth)?;
        all_docs.extend(synth.into_iter().map(|d| (d.reference, d.text)));
    }

    let mut synthetic_encoder: Option<Arc<SyntheticConeEncoder>> = None;
    let (model_label, backfill_n) = match opts.mode {
        Mode::Lexical => ("none".to_owned(), None),
        Mode::Hybrid => {
            drop(engine);
            let (next, label, n) = enable_hybrid(&paths, wall.clone())?;
            engine = next;
            (label, Some(n))
        }
        Mode::SyntheticHybrid => {
            let enc = Arc::new(SyntheticConeEncoder::new(opts.seed));
            let n = engine.journal().backfill_with_encoder(enc.as_ref())?;
            engine.journal().set_encoder(enc.clone());
            synthetic_encoder = Some(enc);
            (format!("synthetic-cone-256d+seed={}", opts.seed), Some(n))
        }
    };

    let query = Query {
        limit: LIMIT,
        ..Query::default()
    };
    let mut overall = Scores::default();
    let mut by_type: BTreeMap<String, Scores> = BTreeMap::new();
    let mut no_answer_empty = 0usize;
    let mut no_answer_clean = 0usize;
    let mut no_answer_n = 0usize;
    let mut dump: Vec<String> = Vec::new();
    let mut latencies_ms: Vec<f64> = Vec::with_capacity(queries.len());
    let mut recency_oauth_mrr: Option<f64> = None;

    let mode_name = match opts.mode {
        Mode::Lexical => "lexical",
        Mode::Hybrid => "hybrid",
        Mode::SyntheticHybrid => "synthetic-hybrid",
    };
    let extra = if opts.v2 || opts.distractors > 0 {
        format!(" distractors={} seed={}", opts.distractors, opts.seed)
    } else {
        String::new()
    };
    match backfill_n {
        Some(n) => println!(
            "search-eval {version} mode={mode_name} model={model_label} backfill={n}{extra}"
        ),
        None => println!("search-eval {version} mode={mode_name} model={model_label}{extra}"),
    }
    println!(
        "search-eval: corpus={} queries={} now={NOW} limit={LIMIT}",
        all_docs.len(),
        queries.len()
    );

    for case in &queries {
        let t0 = Instant::now();
        let hits = engine
            .search(&case.query, &query)
            .map_err(|e| format!("search {}: {}", case.id, e.code))?;
        latencies_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        let ranked: Vec<String> = hits
            .iter()
            .filter_map(|h| h.reference.as_deref().map(str::to_owned))
            .collect();
        dump.push(
            serde_json::json!({
                "id": case.id,
                "type": case.case_type,
                "query": case.query,
                "expected": case.expected,
                "got": ranked,
            })
            .to_string(),
        );
        if case.case_type == "no-answer" {
            no_answer_n += 1;
            if ranked.is_empty() {
                no_answer_empty += 1;
            }
            if ranked.iter().all(|r| !labelled_refs.contains(r.as_str())) {
                no_answer_clean += 1;
            }
            continue;
        }
        let got = score(&case.expected, &ranked);
        if case.id == "recency-oauth-note" {
            recency_oauth_mrr = Some(got.mrr);
        }
        overall.add(&got);
        by_type.entry(case.case_type.clone()).or_default().add(&got);
    }

    if let Some(path) = env::var_os("FATFISH_EVAL_DUMP") {
        fs::write(&path, dump.join("\n") + "\n")
            .map_err(|e| format!("dump {}: {e}", PathBuf::from(&path).display()))?;
        eprintln!(
            "search-eval: wrote per-query dump to {}",
            PathBuf::from(path).display()
        );
    }

    println!();
    println!(
        "{:<14} {:>7} {:>9} {:>10} {:>7}",
        "type", "n", "recall@5", "recall@10", "MRR"
    );
    print_row("all", &overall);
    for (ty, scores) in &by_type {
        print_row(ty, scores);
    }
    if no_answer_n > 0 {
        println!();
        println!(
            "no-answer: n={no_answer_n} empty_rate={:.2} clean_rate={:.2}",
            no_answer_empty as f64 / no_answer_n as f64,
            no_answer_clean as f64 / no_answer_n as f64
        );
        println!(
            "  empty_rate = share of no-answer queries with zero hits; clean_rate = share whose top-{LIMIT} contains no labelled corpus ref"
        );
    }
    if opts.v2 || opts.mode == Mode::SyntheticHybrid {
        latencies_ms.sort_by(|a, b| a.total_cmp(b));
        let p50 = latencies_ms[latencies_ms.len() / 2];
        let p95 = latencies_ms[((latencies_ms.len() * 95) / 100).min(latencies_ms.len() - 1)];
        println!();
        println!(
            "v2-metrics: recency_oauth_mrr={:.2} latency_p50_ms={p50:.2} latency_p95_ms={p95:.2}",
            recency_oauth_mrr.unwrap_or(0.0)
        );
    }
    let quant_encoder: Option<Arc<dyn Encoder>> = match synthetic_encoder {
        Some(enc) => Some(enc),
        None if opts.mode == Mode::Hybrid && env::var_os("FATFISH_EVAL_QUANT_CHECK").is_some() => {
            Some(journal::load_installed_encoder(&journal::model_dir(
                &paths.key,
            ))?)
        }
        None => None,
    };
    if let Some(enc) = quant_encoder {
        let diag = compare_i8_vs_f32(&all_docs, &queries, enc.as_ref())?;
        println!(
            "quant-check: i8_vs_f32 max_cos_err={:.6} mean_cos_err={:.6} sem_mrr_f32={:.4} sem_mrr_i8={:.4} mrr_delta={:.5}",
            diag.max_cos_err,
            diag.mean_cos_err,
            diag.mrr_f32,
            diag.mrr_i8,
            (diag.mrr_f32 - diag.mrr_i8).abs()
        );
    }
    println!();
    println!("search-eval: ok (report only; scores do not fail the build)");
    let _ = temp;
    Ok(())
}

/// `--mode lexical|hybrid|synthetic-hybrid`, `--v2`, `--distractors N`, `--seed S`.
fn parse_options(args: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut chosen: Option<Mode> = None;
    let mut v2 = false;
    let mut distractors: Option<usize> = None;
    let mut seed = DEFAULT_SEED;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            continue;
        } else if arg == "--mode" {
            let value = args.next().ok_or_else(|| {
                "search-eval: --mode needs lexical, hybrid, or synthetic-hybrid".to_owned()
            })?;
            chosen = Some(parse_mode_value(&value)?);
        } else if let Some(value) = arg.strip_prefix("--mode=") {
            chosen = Some(parse_mode_value(value)?);
        } else if arg == "--v2" {
            v2 = true;
        } else if arg == "--distractors" {
            let value = args
                .next()
                .ok_or_else(|| "search-eval: --distractors needs a count".to_owned())?;
            distractors = Some(parse_distractors(&value)?);
            v2 = true;
        } else if let Some(value) = arg.strip_prefix("--distractors=") {
            distractors = Some(parse_distractors(value)?);
            v2 = true;
        } else if arg == "--seed" {
            let value = args
                .next()
                .ok_or_else(|| "search-eval: --seed needs an integer".to_owned())?;
            seed = value
                .parse()
                .map_err(|_| format!("search-eval: invalid --seed {value}"))?;
        } else if let Some(value) = arg.strip_prefix("--seed=") {
            seed = value
                .parse()
                .map_err(|_| format!("search-eval: invalid --seed {value}"))?;
        } else {
            return Err(format!(
                "search-eval: unknown argument {arg} (want --mode lexical|hybrid|synthetic-hybrid [--v2] [--distractors N] [--seed S])"
            ));
        }
    }
    let mode = if let Some(mode) = chosen {
        mode
    } else if let Ok(value) = env::var("FATFISH_EVAL_MODE") {
        parse_mode_value(&value)?
    } else if env::var_os("FATFISH_EVAL_MODEL").is_some()
        && env::var_os("FATFISH_EVAL_RUNTIME").is_some()
    {
        Mode::Hybrid
    } else {
        Mode::Lexical
    };
    let distractors = distractors.unwrap_or(if v2 { DEFAULT_V2_DISTRACTORS } else { 0 });
    Ok(Options {
        mode,
        v2,
        distractors,
        seed,
    })
}

fn parse_distractors(value: &str) -> Result<usize, String> {
    let n: usize = value
        .parse()
        .map_err(|_| format!("search-eval: invalid --distractors {value}"))?;
    if n > 20_000 {
        return Err("search-eval: --distractors must be <= 20000".into());
    }
    Ok(n)
}

fn parse_mode_value(value: &str) -> Result<Mode, String> {
    match value {
        "lexical" => Ok(Mode::Lexical),
        "hybrid" => Ok(Mode::Hybrid),
        "synthetic-hybrid" => Ok(Mode::SyntheticHybrid),
        other => Err(format!(
            "search-eval: mode must be lexical, hybrid, or synthetic-hybrid, got {other}"
        )),
    }
}

/// Adds v2 evergreen architecture notes and 13 additional no-answer queries (20 total)
/// so v2 validates no-answer calibration and evergreen recall alongside all frozen v1 cases.
fn append_v2_fixtures(
    corpus: &mut String,
    times: &mut BTreeMap<String, String>,
    queries: &mut Vec<QueryCase>,
) {
    if !corpus.ends_with('\n') {
        corpus.push('\n');
    }
    corpus.push_str(
        r#"{"v":1,"feeder":"note","text":"Architecture invariant: format 6 stores int8 vectors in a WITHOUT ROWID table keyed by workspace and payload.","ref":"note-evergreen-without-rowid"}"#,
    );
    corpus.push('\n');
    corpus.push_str(
        r#"{"v":1,"feeder":"note","text":"Design rule: keyless embed worker binds a 0600 local socket and exits after 90s idle.","ref":"note-evergreen-keyless-worker"}"#,
    );
    corpus.push('\n');
    times.insert(
        "note-evergreen-without-rowid".into(),
        "2026-10-13T10:00:00Z".into(),
    );
    times.insert(
        "note-evergreen-keyless-worker".into(),
        "2026-10-14T10:00:00Z".into(),
    );

    queries.push(QueryCase {
        id: "evergreen-without-rowid".into(),
        case_type: "evergreen".into(),
        query: "WITHOUT ROWID int8 vectors workspace payload".into(),
        expected: vec!["note-evergreen-without-rowid".into()],
    });
    queries.push(QueryCase {
        id: "evergreen-keyless-worker".into(),
        case_type: "evergreen".into(),
        query: "keyless embed worker idle exit".into(),
        expected: vec!["note-evergreen-keyless-worker".into()],
    });
    for (id, q) in [
        ("none-origami", "origami crane paper fold crease"),
        ("none-sailing", "sailing spinnaker gybe reef knot"),
        ("none-astronomy", "pulsar timing array gravitational waves"),
        ("none-botany", "bryophyte moss sporophyte capsule"),
        ("none-geology", "basalt columnar jointing magma flow"),
        ("none-luthier", "spruce soundboard bracing acoustic guitar"),
        ("none-aquarium", "freshwater planted tank co2 diffuser"),
        ("none-cycling", "derailleur hanger alignment cassette gear"),
        ("none-knitting", "brioche stitch merino wool gauge"),
        ("none-fencing", "foil parry riposte en garde"),
        ("none-baking", "croissant laminated butter dough fold"),
        ("none-woodwork", "dovetail chisel mortise tenon joint"),
        ("none-meteor", "perseid radiant zenith hourly rate"),
    ] {
        queries.push(QueryCase {
            id: id.into(),
            case_type: "no-answer".into(),
            query: q.into(),
            expected: Vec::new(),
        });
    }
}

struct Distractor {
    reference: String,
    feeder: &'static str,
    locator: &'static str,
    captured: String,
    text: String,
}

fn generate_distractors(count: usize, seed: u64) -> Vec<Distractor> {
    const DOMAINS: &[&str] = &[
        "shader",
        "linker",
        "profiler",
        "scheduler",
        "allocator",
        "parser",
        "renderer",
        "compactor",
        "telemetry",
        "dispatcher",
        "formatter",
        "planner",
        "verifier",
        "importer",
        "exporter",
        "migrator",
    ];
    const ACTIONS: &[&str] = &[
        "benchmark",
        "refactor",
        "audit",
        "stabilize",
        "instrument",
        "partition",
        "coalesce",
        "deduplicate",
        "normalize",
        "checkpoint",
        "reindex",
        "simplify",
    ];
    const ARTIFACTS: &[&str] = &[
        "ringbuffer",
        "btree",
        "arena",
        "manifest",
        "pipeline",
        "snapshot",
        "workqueue",
        "bytecode",
        "framegraph",
        "lockfile",
        "journal",
        "slab",
    ];
    const LOCATORS: &[&str] = &["atlas", "borealis", "cinder", "delta", "ember", "forge"];
    const FEEDERS: &[&str] = &["git", "shell", "transcript", "codex", "cursor"];

    let start_unix = OffsetDateTime::parse("2026-10-10T00:00:00Z", &Rfc3339)
        .unwrap()
        .unix_timestamp();
    let span_secs = OffsetDateTime::parse("2026-11-06T11:30:00Z", &Rfc3339)
        .unwrap()
        .unix_timestamp()
        - start_unix;

    let mut state = seed ^ 0x9E37_79B9_7F4A_7C15;
    let mut next = || -> usize {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 32) as usize
    };

    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let d = DOMAINS[next() % DOMAINS.len()];
        let a = ACTIONS[next() % ACTIONS.len()];
        let r = ARTIFACTS[next() % ARTIFACTS.len()];
        let loc = LOCATORS[next() % LOCATORS.len()];
        let feeder = FEEDERS[i % FEEDERS.len()];
        let offset = (next() as i64).abs() % span_secs;
        let ts = OffsetDateTime::from_unix_timestamp(start_unix + offset)
            .unwrap()
            .format(&Rfc3339)
            .unwrap();
        let text = format!(
            "Synthetic distractor {i}: {a} {d} {r} phase {} checksum {:04x} in module {loc}.",
            (i % 19) + 1,
            next() & 0xffff
        );
        out.push(Distractor {
            reference: format!("dist-{i:05}"),
            feeder,
            locator: loc,
            captured: ts,
            text,
        });
    }
    out
}

fn ingest_distractors(engine: &mut Engine, items: &[Distractor]) -> Result<(), String> {
    for chunk in items.chunks(400) {
        let mut batch = String::new();
        for item in chunk {
            let line = serde_json::json!({
                "v": 1,
                "feeder": item.feeder,
                "text": item.text,
                "ref": item.reference,
                "locator": item.locator,
                "captured": item.captured,
            });
            batch.push_str(&line.to_string());
            batch.push('\n');
        }
        let results = engine
            .ingest(batch.as_bytes())
            .map_err(|e| format!("distractor ingest: {}", e.code))?;
        for res in results {
            if !matches!(res, Status::Ok(_) | Status::Dup(_)) {
                return Err(format!("distractor rejected: {res:?}"));
            }
        }
    }
    Ok(())
}

/// Deterministic cone-anisotropic 256-d synthetic encoder simulating EmbeddingGemma 300M's
/// geometry: unrelated documents cluster inside a high-cosine cone (~0.72 baseline cosine),
/// while semantic topic clusters (including paraphrases and typos) share residual subspaces.
struct SyntheticConeEncoder {
    seed: u64,
    cone_axis: [f32; DIM],
}

impl SyntheticConeEncoder {
    fn new(seed: u64) -> Self {
        let cone_axis = unit_from_hash(seed ^ 0xC0AE_A715_0000_0001);
        Self { seed, cone_axis }
    }

    fn encode(&self, text: &str, is_query: bool) -> Vec<f32> {
        let lower = text.to_ascii_lowercase();
        let mut residual = [0.0f32; DIM];

        // Semantic topic signatures covering v1/v2 exact, paraphrase, typo, recency, evergreen.
        let topics: &[(&str, &[&str])] = &[
            (
                "topic-oauth",
                &[
                    "oauth",
                    "oath",
                    "token",
                    "refresh",
                    "refesh",
                    "renew",
                    "login",
                    "credential",
                ],
            ),
            (
                "topic-stripe",
                &[
                    "stripe",
                    "stirpe",
                    "webhook",
                    "webhoook",
                    "signature",
                    "payment",
                    "forged",
                    "callback",
                ],
            ),
            (
                "topic-k8s",
                &[
                    "kubectl",
                    "kubctl",
                    "rollout",
                    "rollot",
                    "kubelet",
                    "deploy",
                    "production",
                    "readiness",
                ],
            ),
            (
                "topic-sqlcipher",
                &[
                    "sqlcipher",
                    "sqlcypher",
                    "amalgamation",
                    "encrypted",
                    "journal",
                    "artifact",
                    "vendored",
                ],
            ),
            (
                "topic-hybrid",
                &[
                    "hybrid",
                    "rrf",
                    "bm25",
                    "embeddinggemma",
                    "256d",
                    "vectors",
                    "keyword",
                    "on-device",
                    "embeddings",
                ],
            ),
            (
                "topic-wayland",
                &["wayland", "at-spi", "active", "capture-window"],
            ),
            (
                "topic-privacy",
                &[
                    "no-network",
                    "phones",
                    "laptop",
                    "internet",
                    "outbound",
                    "network",
                ],
            ),
            (
                "topic-pause",
                &["pause", "screen", "share", "stop", "recording", "resume"],
            ),
            (
                "topic-feeders",
                &[
                    "feed-cursor",
                    "feed-codex",
                    "agent-transcripts",
                    "rollout",
                    "jsonl",
                    "prompts",
                    "assistant",
                    "feeders",
                ],
            ),
            (
                "topic-calendar",
                &["calendar", "calender", "timezone", "timezon", "recurring"],
            ),
            (
                "topic-protobuf",
                &["protobuf", "protobuff", "schema", "shema", "envelope"],
            ),
            ("topic-rsync", &["rsync", "rysnc", "backup", "bakup"]),
            ("topic-deadline", &["friday", "deadline", "harness"]),
            ("topic-ratelimit", &["rate", "limit", "ingest", "endpoint"]),
            (
                "topic-without-rowid",
                &["without", "rowid", "int8", "workspace", "payload"],
            ),
            (
                "topic-keyless-worker",
                &["keyless", "worker", "idle", "0600", "90s"],
            ),
        ];

        let mut matched_topic = false;
        for &(topic_name, keywords) in topics {
            let hits = keywords.iter().filter(|&&kw| lower.contains(kw)).count();
            if hits >= 2 || (hits == 1 && keywords[0].len() >= 6 && lower.contains(keywords[0])) {
                let tv = unit_from_hash(fnv64(topic_name.as_bytes()) ^ self.seed);
                let weight = (hits as f32).sqrt();
                for (dst, &v) in residual.iter_mut().zip(tv.iter()) {
                    *dst += weight * v;
                }
                matched_topic = true;
            }
        }

        // Add per-item deterministic isotropic noise so distractors and no-answer queries
        // occupy distinct directions inside the shared anisotropic cone.
        let noise_weight = if matched_topic {
            if is_query { 0.25 } else { 0.30 }
        } else {
            1.0
        };
        let noise =
            unit_from_hash(fnv64(lower.as_bytes()) ^ self.seed ^ (is_query as u64 * 0x5555));
        let mut r_norm = residual.iter().map(|x| x * x).sum::<f32>().sqrt();
        if r_norm > 1e-6 {
            for x in &mut residual {
                *x /= r_norm;
            }
        }
        for (dst, &n) in residual.iter_mut().zip(noise.iter()) {
            *dst += noise_weight * n;
        }
        r_norm = residual.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
        for x in &mut residual {
            *x /= r_norm;
        }

        // Combine with shared cone axis: cos(a, b) = c^2 / (c^2 + 1) ~= 0.72 for c = 1.60.
        const CONE_WEIGHT: f32 = 1.60;
        let mut out = vec![0.0f32; DIM];
        let mut norm_sq = 0.0f32;
        for i in 0..DIM {
            let v = CONE_WEIGHT * self.cone_axis[i] + residual[i];
            out[i] = v;
            norm_sq += v * v;
        }
        let inv = 1.0 / norm_sq.sqrt();
        for x in &mut out {
            *x *= inv;
        }
        out
    }
}

impl Encoder for SyntheticConeEncoder {
    fn model_id(&self) -> &str {
        MODEL_ID
    }
    fn embed_document(&self, text: &str) -> Result<Vec<f32>, String> {
        Ok(self.encode(text, false))
    }
    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
        Ok(self.encode(text, true))
    }
}

fn fnv64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn unit_from_hash(mut state: u64) -> [f32; DIM] {
    let mut v = [0.0f32; DIM];
    let mut n2 = 0.0f32;
    for x in &mut v {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let u1 = (((state >> 40) as f32) + 0.5) / ((1u32 << 24) as f32);
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let u2 = (((state >> 40) as f32) + 0.5) / ((1u32 << 24) as f32);
        let g = (-2.0 * u1.ln()).sqrt() * (std::f32::consts::TAU * u2).cos();
        *x = g;
        n2 += g * g;
    }
    let inv = 1.0 / n2.sqrt();
    for x in &mut v {
        *x *= inv;
    }
    v
}

struct QuantDiag {
    max_cos_err: f32,
    mean_cos_err: f64,
    mrr_f32: f64,
    mrr_i8: f64,
}

/// Measures raw f32 vs Format 6 symmetric int8 cosine fidelity and pure semantic MRR delta
/// across the full corpus + queries using the same corpus-cone centering + extreme-value gate.
fn compare_i8_vs_f32(
    docs: &[(String, String)],
    queries: &[QueryCase],
    enc: &dyn Encoder,
) -> Result<QuantDiag, String> {
    let mut f32_vecs = Vec::with_capacity(docs.len());
    let mut i8_vecs = Vec::with_capacity(docs.len());
    for (_, text) in docs {
        let v = enc.embed_document(text)?;
        let q = QuantizedVec::quantize(&v)?;
        f32_vecs.push(v);
        i8_vecs.push(q);
    }

    // Compute corpus centroid for centering (matching hybrid.rs).
    let mut mean = [0.0f32; DIM];
    for v in &f32_vecs {
        for (m, &x) in mean.iter_mut().zip(v.iter()) {
            *m += x;
        }
    }
    let inv_n = 1.0 / (f32_vecs.len().max(1) as f32);
    for m in &mut mean {
        *m *= inv_n;
    }
    let center = |v: &[f32]| -> Vec<f32> {
        let mut c = vec![0.0f32; DIM];
        let mut n2 = 0.0f32;
        for i in 0..DIM {
            let d = v[i] - mean[i];
            c[i] = d;
            n2 += d * d;
        }
        let inv = 1.0 / n2.sqrt().max(1e-6);
        for x in &mut c {
            *x *= inv;
        }
        c
    };
    let f32_ctr: Vec<Vec<f32>> = f32_vecs.iter().map(|v| center(v)).collect();
    let i8_ctr: Vec<QuantizedVec> = f32_ctr
        .iter()
        .map(|v| QuantizedVec::quantize(v).unwrap())
        .collect();

    let mut max_err = 0.0f32;
    let mut sum_err = 0.0f64;
    let mut err_n = 0usize;
    let mut mrr_f32_sum = 0.0f64;
    let mut mrr_i8_sum = 0.0f64;
    let mut scored_n = 0usize;
    let z_top = extreme_value_z_top(docs.len(), 0.02);

    for case in queries {
        let qv = enc.embed_query(&case.query)?;
        let qq = QuantizedVec::quantize(&qv)?;
        for (fv, iv) in f32_vecs.iter().zip(i8_vecs.iter()) {
            let cf: f32 = fv.iter().zip(qv.iter()).map(|(a, b)| a * b).sum();
            let ci = iv.dot(&qq);
            let e = (cf - ci).abs();
            if e > max_err {
                max_err = e;
            }
            sum_err += f64::from(e);
            err_n += 1;
        }
        if case.case_type == "no-answer" {
            continue;
        }
        let qc_f32 = center(&qv);
        let qc_i8 = QuantizedVec::quantize(&qc_f32)?;
        let rank_scores = |raw_scores: &[f32], ctr_scores: &[f32]| -> Vec<String> {
            let mut copy = raw_scores.to_vec();
            copy.sort_by(|a, b| a.total_cmp(b));
            let med = copy[copy.len() / 2];
            let mut devs: Vec<f32> = copy.iter().map(|&x| (x - med).abs()).collect();
            devs.sort_by(|a, b| a.total_cmp(b));
            let scale = (1.4826 * devs[devs.len() / 2]).max(0.025);
            let max_s = *copy.last().unwrap_or(&0.0);
            let z_max = f64::from(max_s - med) / f64::from(scale);
            if z_max < z_top {
                return Vec::new();
            }
            let cut = med + (relative_z_cut(z_top, z_max) as f32) * scale;
            let mut hits: Vec<(usize, f32)> = raw_scores
                .iter()
                .zip(ctr_scores.iter())
                .enumerate()
                .filter_map(|(i, (&r, &c))| (r >= cut && c >= 0.15).then_some((i, c)))
                .collect();
            hits.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            hits.into_iter()
                .take(LIMIT)
                .map(|(i, _)| docs[i].0.clone())
                .collect()
        };
        let rf: Vec<f32> = f32_vecs
            .iter()
            .map(|d| d.iter().zip(qv.iter()).map(|(a, b)| a * b).sum())
            .collect();
        let ri: Vec<f32> = i8_vecs.iter().map(|d| d.dot(&qq)).collect();
        let sf: Vec<f32> = f32_ctr
            .iter()
            .map(|d| d.iter().zip(qc_f32.iter()).map(|(a, b)| a * b).sum())
            .collect();
        let si: Vec<f32> = i8_ctr.iter().map(|d| d.dot(&qc_i8)).collect();
        mrr_f32_sum += score(&case.expected, &rank_scores(&rf, &sf)).mrr;
        mrr_i8_sum += score(&case.expected, &rank_scores(&ri, &si)).mrr;
        scored_n += 1;
    }
    Ok(QuantDiag {
        max_cos_err: max_err,
        mean_cos_err: sum_err / (err_n.max(1) as f64),
        mrr_f32: mrr_f32_sum / (scored_n.max(1) as f64),
        mrr_i8: mrr_i8_sum / (scored_n.max(1) as f64),
    })
}

fn corpus_docs(corpus: &str) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for (i, line) in corpus.lines().enumerate() {
        if line.is_empty() {
            continue;
        }
        let v: serde_json::Value =
            serde_json::from_str(line).map_err(|e| format!("corpus line {}: {e}", i + 1))?;
        let r = v["ref"]
            .as_str()
            .ok_or_else(|| format!("corpus line {}: missing ref", i + 1))?;
        let t = v["text"]
            .as_str()
            .ok_or_else(|| format!("corpus line {}: missing text", i + 1))?;
        out.push((r.to_owned(), t.to_owned()));
    }
    Ok(out)
}

fn enable_hybrid(paths: &Paths, wall: Rc<dyn WallClock>) -> Result<(Engine, String, u64), String> {
    if !cfg!(feature = "embed-ort") {
        return Err(
            "hybrid mode unavailable on this build (rebuild with --features embed-ort)".into(),
        );
    }

    // Before any ORT / Gemma init: never phone home (George / no-network).
    // SAFETY: single-threaded eval process; set before load_gemma / backfill.
    unsafe {
        env::set_var("ORT_DISABLE_TELEMETRY", "1");
    }

    let model = env::var_os("FATFISH_EVAL_MODEL")
        .map(PathBuf::from)
        .ok_or_else(|| {
            "hybrid mode needs FATFISH_EVAL_MODEL (on-disk model dir); never downloads".to_owned()
        })?;
    let runtime = env::var_os("FATFISH_EVAL_RUNTIME")
        .map(PathBuf::from)
        .ok_or_else(|| {
            "hybrid mode needs FATFISH_EVAL_RUNTIME (on-disk ORT library); never downloads"
                .to_owned()
        })?;

    if !model.is_dir() {
        return Err(format!(
            "hybrid model missing or not a directory: {}",
            model.display()
        ));
    }
    if !runtime.is_file() {
        return Err(format!(
            "hybrid runtime library missing: {}",
            runtime.display()
        ));
    }

    let label = model_label(&model)?;
    journal::install_model(&journal::model_dir(&paths.key), &model)
        .map_err(|e| format!("install-model: {e}"))?;
    journal::install_runtime(&journal::runtime_dir(&paths.key), &runtime)
        .map_err(|e| format!("install-runtime: {e}"))?;

    let n = Engine::backfill(paths, wall.clone(), Duration::ZERO)
        .map_err(|e| format!("backfill: {}", e.code))?;
    eprintln!("search-eval: hybrid backfill encoded {n} payloads");

    let engine = Engine::open(paths, wall, Duration::ZERO).map_err(|e| e.code.to_owned())?;
    attach_installed_model(engine.journal(), &paths.key);
    Ok((engine, label, n))
}

fn model_label(source: &Path) -> Result<String, String> {
    let onnx = source.join("onnx/model_quantized.onnx");
    let bytes = fs::read(&onnx).map_err(|e| {
        format!(
            "hybrid model missing onnx/model_quantized.onnx at {}: {e}",
            source.display()
        )
    })?;
    let hash = hex(&Sha256::digest(&bytes));
    Ok(format!("{MODEL_ID}+{}", &hash[..12.min(hash.len())]))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Exclusive temp dir for the eval journal. Never `remove_dir_all` a
/// predictable path first: a pre-planted symlink/dir must not be followed or
/// deleted. Optional `FATFISH_SEARCH_EVAL_TEMP` must not already exist.
fn make_eval_temp_dir() -> Result<PathBuf, String> {
    if let Ok(forced) = std::env::var("FATFISH_SEARCH_EVAL_TEMP") {
        let dir = PathBuf::from(forced);
        create_exclusive_0700(&dir)?;
        return Ok(dir);
    }
    let mut last_err = String::from("make_eval_temp_dir: no attempt");
    for attempt in 0..32u32 {
        let name = format!(
            "fatfish-seval-{}-{:08x}-{}",
            std::process::id(),
            nonce_word(attempt),
            attempt
        );
        let dir = std::env::temp_dir().join(name);
        match create_exclusive_0700(&dir) {
            Ok(()) => return Ok(dir),
            Err(err) => last_err = err,
        }
    }
    Err(last_err)
}

fn nonce_word(attempt: u32) -> u32 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    std::process::id().hash(&mut h);
    attempt.hash(&mut h);
    if let Ok(dur) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        dur.as_nanos().hash(&mut h);
    }
    h.finish() as u32
}

fn create_exclusive_0700(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(dir)
            .map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    #[cfg(not(unix))]
    {
        fs::create_dir(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    Ok(())
}

fn labelled_refs(corpus: &str) -> Result<BTreeSet<String>, String> {
    let mut refs = BTreeSet::new();
    for (i, line) in corpus.lines().enumerate() {
        if line.is_empty() {
            continue;
        }
        let v: serde_json::Value =
            serde_json::from_str(line).map_err(|e| format!("corpus line {}: {e}", i + 1))?;
        let r = v
            .get("ref")
            .and_then(|x| x.as_str())
            .ok_or_else(|| format!("corpus line {}: missing ref", i + 1))?;
        refs.insert(r.to_owned());
    }
    Ok(refs)
}

fn earliest_time(times: &BTreeMap<String, String>) -> Result<u64, String> {
    let mut earliest: Option<u64> = None;
    for at in times.values() {
        let ns = unix_ns(at)?;
        earliest = Some(earliest.map_or(ns, |e| e.min(ns)));
    }
    earliest.ok_or_else(|| "corpus.captured_at.json is empty".into())
}

fn ingest_corpus(
    engine: &mut Engine,
    clock: &ManualClock,
    corpus: &str,
    times: &BTreeMap<String, String>,
) -> Result<(), String> {
    let mut rows: Vec<(u64, String, String)> = Vec::new();
    for (i, line) in corpus.lines().enumerate() {
        if line.is_empty() {
            continue;
        }
        let v: serde_json::Value =
            serde_json::from_str(line).map_err(|e| format!("corpus line {}: {e}", i + 1))?;
        let r = v
            .get("ref")
            .and_then(|x| x.as_str())
            .ok_or_else(|| format!("corpus line {}: missing ref", i + 1))?;
        let at = times
            .get(r)
            .ok_or_else(|| format!("corpus.captured_at missing ref {r}"))?;
        rows.push((unix_ns(at)?, r.to_owned(), line.to_owned()));
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    for (ns, ref_key, line) in rows {
        let now = clock.wall_ns();
        if ns > now {
            clock.advance(ns - now);
        } else if ns < now {
            return Err(format!(
                "clock went past {ref_key} (ns={ns} now={now}); times must sort ascending"
            ));
        }
        let results = engine
            .ingest(line.as_bytes())
            .map_err(|e| e.code.to_owned())?;
        match results.as_slice() {
            [Status::Ok(_)] | [Status::Dup(_)] => {}
            other => return Err(format!("ingest refused for {ref_key}: {other:?}")),
        }
    }
    Ok(())
}

fn set_clock(clock: &ManualClock, at: &str) -> Result<(), String> {
    let target = unix_ns(at)?;
    let now = clock.wall_ns();
    if target < now {
        return Err(format!("cannot move clock backward to {at}"));
    }
    if target > now {
        clock.advance(target - now);
    }
    Ok(())
}

fn unix_ns(at: &str) -> Result<u64, String> {
    let at = OffsetDateTime::parse(at, &Rfc3339).map_err(|e| format!("time {at}: {e}"))?;
    u64::try_from(at.unix_timestamp_nanos()).map_err(|_| format!("time {at}: out of range"))
}

#[derive(Default)]
struct Scores {
    n: usize,
    recall5: f64,
    recall10: f64,
    mrr: f64,
}

impl Scores {
    fn add(&mut self, got: &CaseScore) {
        self.n += 1;
        self.recall5 += got.recall5;
        self.recall10 += got.recall10;
        self.mrr += got.mrr;
    }

    fn avg(&self) -> (f64, f64, f64) {
        if self.n == 0 {
            return (0.0, 0.0, 0.0);
        }
        let n = self.n as f64;
        (self.recall5 / n, self.recall10 / n, self.mrr / n)
    }
}

struct CaseScore {
    recall5: f64,
    recall10: f64,
    mrr: f64,
}

fn score(expected: &[String], ranked: &[String]) -> CaseScore {
    let want: BTreeSet<&str> = expected.iter().map(String::as_str).collect();
    if want.is_empty() {
        return CaseScore {
            recall5: 0.0,
            recall10: 0.0,
            mrr: 0.0,
        };
    }
    let hit_at = |k: usize| {
        let found = ranked
            .iter()
            .take(k)
            .filter(|r| want.contains(r.as_str()))
            .count();
        found as f64 / want.len() as f64
    };
    let mut mrr = 0.0;
    for (i, r) in ranked.iter().take(LIMIT).enumerate() {
        if want.contains(r.as_str()) {
            mrr = 1.0 / (i as f64 + 1.0);
            break;
        }
    }
    CaseScore {
        recall5: hit_at(5),
        recall10: hit_at(10),
        mrr,
    }
}

fn print_row(label: &str, scores: &Scores) {
    let (r5, r10, mrr) = scores.avg();
    println!(
        "{label:<14} {n:>7} {r5:>9.2} {r10:>10.2} {mrr:>7.2}",
        n = scores.n
    );
}
