//! Synthetic search and context latency. Temp journal, fixed seed, no network.
//! `sh scripts/bench-search.sh` builds this release and prints p50/p95.

use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use fatfish_spikes::engine::{Ask, Brief, Engine, Paths, Query, Reads, Status};
use fatfish_spikes::policy::clock::{MonotonicClock, WallClock};
use fatfish_spikes::policy::ids::Feeder;

const NOTES: u32 = 20_000;
const SEED: u64 = 276;
const WARMUP: usize = 3;
const SAMPLES: usize = 20;
const QUERIES: [&str; 3] = ["sqlite", "alpha", "sqlit"];
const WORDS: &[&str] = &[
    "note", "index", "journal", "query", "match", "token", "brief", "commit", "window", "source",
    "feeder", "cipher", "payload", "record", "filter", "recent", "status", "forget", "ingest",
    "context", "search", "bench", "sample", "latency", "table", "seed", "fixed", "plain", "local",
    "store", "limit", "bytes", "line", "item",
];

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn main() {
    let code = match run() {
        Ok(missed) if missed.is_empty() => 0,
        Ok(missed) => {
            eprintln!("bench-search: no hits for {}", missed.join(", "));
            1
        }
        Err(err) => {
            eprintln!("bench-search: {err}");
            2
        }
    };
    std::process::exit(code);
}

fn run() -> Result<Vec<String>, String> {
    let dir = std::env::temp_dir().join(format!("fatfish-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|e| e.to_string())?;
    let temp = Temp(dir);
    let paths = Paths::under(&temp.0).map_err(|e| e.code.to_owned())?;
    let clock: Rc<dyn WallClock> = Rc::new(MonotonicClock::default());
    let wait = Duration::from_secs(0);
    Engine::init(&paths, clock.clone(), wait).map_err(|e| e.code.to_owned())?;
    let mut engine = Engine::open(&paths, clock, wait).map_err(|e| e.code.to_owned())?;
    // This temp journal only. Note capture stays off until a feeder is enabled.
    engine
        .set_source(Feeder::Note, Ask::Enable)
        .map_err(|e| e.code.to_owned())?;
    seed(&mut engine)?;

    println!("bench-search notes={NOTES} seed={SEED} warmup={WARMUP} samples={SAMPLES}");
    println!("command  query   p50_ms  p95_ms");
    let mut missed = Vec::new();
    for query in QUERIES {
        if !timed("search", query, || {
            engine
                .search(query, &Query::default())
                .map(|hits| !hits.is_empty())
        })? {
            missed.push(format!("search {query}"));
        }
        if !timed("context", query, || {
            engine.context(query, &Brief::default()).map(|text| {
                !text.contains("Nothing relevant") && !text.contains("Nothing captured")
            })
        })? {
            missed.push(format!("context {query}"));
        }
    }
    Ok(missed)
}

fn timed(
    command: &str,
    query: &str,
    mut call: impl FnMut() -> Result<bool, fatfish_spikes::engine::Error>,
) -> Result<bool, String> {
    let mut hit = false;
    for _ in 0..WARMUP {
        hit = call().map_err(|e| e.code.to_owned())?;
    }
    let mut took = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let start = Instant::now();
        hit = call().map_err(|e| e.code.to_owned())?;
        took.push(start.elapsed());
    }
    took.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    println!(
        "{command:<7}  {query:<6}  {p50:6.2}  {p95:6.2}",
        p50 = ms(percentile(&took, 50)),
        p95 = ms(percentile(&took, 95))
    );
    Ok(hit)
}

fn percentile(sorted: &[Duration], pct: usize) -> Duration {
    sorted[(pct * sorted.len()).div_ceil(100) - 1]
}

fn seed(engine: &mut Engine) -> Result<(), String> {
    let mut state = SEED;
    let mut batch = String::new();
    for i in 0..NOTES {
        if !batch.is_empty() {
            batch.push('\n');
        }
        batch.push_str(&note(i, &mut state));
        if (i + 1).is_multiple_of(500) {
            store(engine, &batch)?;
            batch.clear();
        }
    }
    Ok(())
}

fn note(i: u32, state: &mut u64) -> String {
    let mut text = format!("n{i:05}");
    if i.is_multiple_of(10) {
        text.push_str(" sqlite");
    }
    if i.is_multiple_of(7) {
        text.push_str(" alpha");
    }
    for _ in 0..6 {
        let word = WORDS[(mix(state) as usize) % WORDS.len()];
        text.push(' ');
        text.push_str(word);
    }
    format!(r#"{{"v":1,"feeder":"note","text":"{text}","ref":"n{i:05}","locator":"bench"}}"#)
}

fn mix(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1);
    *state
}

fn store(engine: &mut Engine, batch: &str) -> Result<(), String> {
    for status in engine
        .ingest(batch.as_bytes())
        .map_err(|e| e.code.to_owned())?
    {
        if !matches!(status, Status::Ok(_)) {
            return Err(format!("seed rejected a note: {status:?}"));
        }
    }
    Ok(())
}
