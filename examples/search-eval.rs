//! FAT-5 search-quality eval (measurement only). Dev example, not a product
//! binary: `cargo run --example search-eval` via `scripts/search-eval.sh`.
//! Temp journal, pinned clock, synthetic fixtures under
//! tests/fixtures/search-eval/. Reports recall@5, recall@10 and MRR overall
//! and per case type. Exit 0 when the harness finishes scoring; non-zero only
//! if ingest/search/fixture loading breaks. Scores never fail the build.
//!
//! Default mode is lexical (bm25). Opt into hybrid with `--mode hybrid` and
//! on-disk `FATFISH_EVAL_MODEL` + `FATFISH_EVAL_RUNTIME` (never downloads).
//! Eval corpus/labels are frozen as **v1**; bump the version string when they
//! change (see docs/design/search-eval.md).

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use fatfish_spikes::engine::{Ask, Engine, Paths, Query, Reads, Status};
use fatfish_spikes::journal::{self, MODEL_ID, attach_installed_model};
use fatfish_spikes::policy::clock::{ManualClock, WallClock};
use fatfish_spikes::policy::ids::Feeder;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Pinned "now" after ingest. All corpus times sit inside the 30-day window
/// ending here.
const NOW: &str = "2026-11-06T12:00:00Z";
const LIMIT: usize = 10;
/// Frozen corpus + query labels. Bump when either fixture changes.
const EVAL_VERSION: &str = "v1";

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
    let mode = parse_mode(env::args().skip(1))?;

    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/search-eval");
    let corpus =
        fs::read_to_string(fixtures.join("corpus.jsonl")).map_err(|e| format!("corpus: {e}"))?;
    let times: BTreeMap<String, String> = serde_json::from_str(
        &fs::read_to_string(fixtures.join("corpus.captured_at.json"))
            .map_err(|e| format!("corpus.captured_at: {e}"))?,
    )
    .map_err(|e| format!("corpus.captured_at json: {e}"))?;
    let queries: Vec<QueryCase> = serde_json::from_str(
        &fs::read_to_string(fixtures.join("queries.json")).map_err(|e| format!("queries: {e}"))?,
    )
    .map_err(|e| format!("queries json: {e}"))?;
    if queries.is_empty() {
        return Err("queries.json is empty".into());
    }

    let labelled_refs = labelled_refs(&corpus)?;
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

    ingest_corpus(&mut engine, &clock, &corpus, &times)?;
    set_clock(&clock, NOW)?;

    let (model_label, backfill_n) = match mode {
        Mode::Lexical => ("none".to_owned(), None),
        Mode::Hybrid => {
            drop(engine);
            let (next, label, n) = enable_hybrid(&paths, wall.clone())?;
            engine = next;
            (label, Some(n))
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

    let mode_name = match mode {
        Mode::Lexical => "lexical",
        Mode::Hybrid => "hybrid",
    };
    match backfill_n {
        Some(n) => {
            println!("search-eval {EVAL_VERSION} mode={mode_name} model={model_label} backfill={n}")
        }
        None => println!("search-eval {EVAL_VERSION} mode={mode_name} model={model_label}"),
    }
    println!(
        "search-eval: corpus={} queries={} now={NOW} limit={LIMIT}",
        corpus.lines().filter(|l| !l.is_empty()).count(),
        queries.len()
    );

    for case in &queries {
        let hits = engine
            .search(&case.query, &query)
            .map_err(|e| format!("search {}: {}", case.id, e.code))?;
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
    println!();
    println!("search-eval: ok (report only; scores do not fail the build)");
    let _ = temp;
    Ok(())
}

/// `--mode lexical|hybrid`, or env `FATFISH_EVAL_MODE`, or both
/// `FATFISH_EVAL_MODEL`+`FATFISH_EVAL_RUNTIME` (implies hybrid). Default lexical.
fn parse_mode(args: impl IntoIterator<Item = String>) -> Result<Mode, String> {
    let mut chosen: Option<Mode> = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            continue;
        } else if arg == "--mode" {
            let value = args
                .next()
                .ok_or_else(|| "search-eval: --mode needs lexical or hybrid".to_owned())?;
            chosen = Some(parse_mode_value(&value)?);
        } else if let Some(value) = arg.strip_prefix("--mode=") {
            chosen = Some(parse_mode_value(value)?);
        } else {
            return Err(format!(
                "search-eval: unknown argument {arg} (want --mode lexical|hybrid)"
            ));
        }
    }
    if let Some(mode) = chosen {
        return Ok(mode);
    }
    if let Ok(value) = env::var("FATFISH_EVAL_MODE") {
        return parse_mode_value(&value);
    }
    if env::var_os("FATFISH_EVAL_MODEL").is_some() && env::var_os("FATFISH_EVAL_RUNTIME").is_some()
    {
        return Ok(Mode::Hybrid);
    }
    Ok(Mode::Lexical)
}

fn parse_mode_value(value: &str) -> Result<Mode, String> {
    match value {
        "lexical" => Ok(Mode::Lexical),
        "hybrid" => Ok(Mode::Hybrid),
        other => Err(format!(
            "search-eval: mode must be lexical or hybrid, got {other}"
        )),
    }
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
