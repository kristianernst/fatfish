//! `Journal::ranked` joins only the best matches; it must return what the uncut query does.
use super::read::{
    CONTEXT_SQL, CUT_PER_ROW, SEARCH_SQL, UNCUT, keyword_query, take_ranked_sql_runs,
};
use super::*;

const WORDS: [&str; 4] = ["alpha", "beta", "gamma", "delta"];

fn uncut(j: &Journal, sql: &str, mut params: Vec<Param<'_>>) -> Vec<String> {
    params.push(Param::Integer(UNCUT));
    j.db.query(sql, &params)
        .unwrap()
        .iter()
        .map(|row| text(&row[1]).unwrap().to_owned())
        .collect()
}

fn ids(records: Vec<Record>) -> Vec<String> {
    records
        .iter()
        .map(|r| r.envelope["observation_id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn the_cut_returns_exactly_what_the_whole_query_does() {
    let f = Fixture::new();
    let mut j = f.create();
    let mut expired = Vec::new();
    let elsewhere = SourceId::parse(&random_id().unwrap()).unwrap();
    for i in 0..72usize {
        // Few distinct texts, so most scores tie; the dates split the since filter.
        let text = (0..=i % 3)
            .map(|k| WORDS[(i + k) % WORDS.len()])
            .collect::<Vec<_>>()
            .join(" ");
        let space = if i % 9 == 0 { "other" } else { "personal" };
        let day = 10 + i % 6;
        let date = format!("2026-09-{day}T08:00:00.000000000Z");
        let mut s = submitted(&j, &format!("{text} n{i}"), space, &date, false);
        if space == "other" {
            s.source = elsewhere.clone();
            s.metadata["source"]["source_id"] = json!(s.source.as_str());
        }
        register(&mut j, &s);
        let (id, _) = commit(&mut j, s);
        if i % 7 == 0 {
            expired.push(id);
        }
    }
    for id in &expired {
        j.db.execute(
            "UPDATE observations SET expires_at_utc='2000-01-01T00:00:00.000000000Z' WHERE observation_id=?1",
            &[Param::Text(id)],
        )
        .unwrap();
    }
    let now = canonical(&j.now()).unwrap();
    let mut cut_active = false;
    for since in ["", "2026-09-15T00:00:00.000000000Z"] {
        let filter = Filter {
            since: (!since.is_empty()).then(|| since.to_owned()),
            ..Filter::default()
        };
        for terms in ["alpha", "beta gamma", "delta"] {
            let and = keyword_query(terms, " AND ").unwrap().unwrap();
            for limit in 1..=12i64 {
                let params = vec![
                    Param::Text(&and),
                    Param::Text("personal"),
                    Param::Text(&now),
                    Param::Text(since),
                    Param::Text("[]"),
                    Param::Integer(limit),
                ];
                let want = uncut(&j, SEARCH_SQL, params);
                let got = ids(j
                    .search_filtered(&workspace(), terms, &filter, limit as usize)
                    .unwrap());
                assert_eq!(got, want, "search {terms:?} limit={limit} since={since:?}");
                cut_active |= want.len() as i64 == limit && limit * CUT_PER_ROW < 64;
            }
            let or = keyword_query(terms, " OR ").unwrap().unwrap();
            let params = vec![
                Param::Text(&or),
                Param::Text("personal"),
                Param::Text(&now),
                Param::Text(since),
                Param::Text("[]"),
            ];
            let want = uncut(&j, CONTEXT_SQL, params);
            let (got, more) = j.context(&workspace(), Some(terms), &filter).unwrap();
            assert_eq!(ids(got), want[..want.len().min(100)], "context {terms:?}");
            assert_eq!(more, want.len() > 100);
        }
    }
    assert!(cut_active, "no case cut below the match count");
}

#[test]
fn sparse_and_empty_queries_execute_ranked_sql_once() {
    let f = Fixture::new();
    let mut j = f.create();
    let ws = workspace();

    let first = submitted(&j, "bootstrap note", "personal", DATE, false);
    register(&mut j, &first);
    j.begin_batch(16 * 1024 * 1024).unwrap();
    commit(&mut j, first);
    for i in 0..3usize {
        let s = submitted(
            &j,
            &format!("sparsecanary item {i}"),
            "personal",
            DATE,
            false,
        );
        commit(&mut j, s);
    }
    for i in 0..5usize {
        let s = submitted(&j, &format!("ctxcanary item {i}"), "personal", DATE, false);
        commit(&mut j, s);
    }
    for i in 0..10usize {
        let s = submitted(
            &j,
            &format!("oldonlycanary item {i}"),
            "personal",
            "2026-09-01T08:00:00.000000000Z",
            false,
        );
        commit(&mut j, s);
    }
    // Exact boundary N == limit * CUT_PER_ROW (20 for limit = 5, CUT_PER_ROW = 4):
    // 18 old + 2 new -> cut includes all 20 rows, so no sentinel and still 1 pass.
    for i in 0..20usize {
        let at = if i < 18 {
            "2026-09-01T08:00:00.000000000Z"
        } else {
            DATE
        };
        let s = submitted(
            &j,
            &format!("boundarycanary item {i}"),
            "personal",
            at,
            false,
        );
        commit(&mut j, s);
    }
    for i in 0..120usize {
        let s = submitted(
            &j,
            &format!("broadcanary item {i}"),
            "personal",
            DATE,
            false,
        );
        commit(&mut j, s);
    }
    j.commit_batch().unwrap();

    let none = Filter::default();
    let newer = Filter {
        since: Some("2026-09-10T00:00:00.000000000Z".into()),
        ..Filter::default()
    };

    // 1. Sparse search (3 hits < limit 20): exactly 1 SQL execution.
    let _ = take_ranked_sql_runs();
    let sparse = j.search_filtered(&ws, "sparsecanary", &none, 20).unwrap();
    assert_eq!(sparse.len(), 3);
    assert_eq!(take_ranked_sql_runs(), 1, "sparse search must run once");

    // 2. 0-hit search (no-answer non-alphabetic token): exactly 1 SQL execution.
    let _ = take_ranked_sql_runs();
    let miss_tok = j.search_filtered(&ws, "zzqxv998877", &none, 20).unwrap();
    assert!(miss_tok.is_empty());
    assert_eq!(
        take_ranked_sql_runs(),
        1,
        "0-hit token search must run once"
    );

    // 3. 0-hit search (no-answer alphabetic query): exactly 1 SQL execution.
    let _ = take_ranked_sql_runs();
    let miss_alpha = j
        .search_filtered(&ws, "xylophone orchestra", &none, 20)
        .unwrap();
    assert!(miss_alpha.is_empty());
    assert_eq!(
        take_ranked_sql_runs(),
        1,
        "0-hit no-answer search must run once"
    );

    // 4. Filtered-sparse search (10 FTS rows <= 80, all filtered out -> 0 hits): 1 SQL execution.
    let _ = take_ranked_sql_runs();
    let filtered_sparse = j.search_filtered(&ws, "oldonlycanary", &newer, 20).unwrap();
    assert!(filtered_sparse.is_empty());
    assert_eq!(
        take_ranked_sql_runs(),
        1,
        "filtered sparse (<= cut) search must run once"
    );

    // 5. Exact cut-boundary count (20 FTS rows == 5 * 4, 2 survive filter): 1 SQL execution.
    let _ = take_ranked_sql_runs();
    let boundary = j.search_filtered(&ws, "boundarycanary", &newer, 5).unwrap();
    assert_eq!(boundary.len(), 2);
    assert_eq!(
        take_ranked_sql_runs(),
        1,
        "exact boundary count (N == limit * CUT_PER_ROW) must run once"
    );

    // 6. Sparse context (5 hits < 101): exactly 1 SQL execution.
    let _ = take_ranked_sql_runs();
    let (ctx_hits, more) = j.context(&ws, Some("ctxcanary"), &none).unwrap();
    assert_eq!(ctx_hits.len(), 5);
    assert!(!more);
    assert_eq!(take_ranked_sql_runs(), 1, "sparse context must run once");

    // 7. 0-hit context: exactly 1 SQL execution.
    let _ = take_ranked_sql_runs();
    let (ctx_miss, more) = j.context(&ws, Some("xylophone orchestra"), &none).unwrap();
    assert!(ctx_miss.is_empty());
    assert!(!more);
    assert_eq!(take_ranked_sql_runs(), 1, "0-hit context must run once");

    // 8. Broad search (120 FTS rows > 80, 20 survive under cut): 1 SQL execution.
    let _ = take_ranked_sql_runs();
    let broad = j.search_filtered(&ws, "broadcanary", &none, 20).unwrap();
    assert_eq!(broad.len(), 20);
    assert_eq!(
        take_ranked_sql_runs(),
        1,
        "broad search with full limit under cut must run once"
    );
}

#[test]
fn filtered_cut_overflow_retries_uncut_and_matches_exact_results() {
    let f = Fixture::new();
    let mut j = f.create();
    let ws = workspace();

    let git_source = SourceId::parse("00000000-0000-4000-8000-000000000009").unwrap();
    let note_seed = submitted(&j, "seed note", "personal", DATE, false);
    register(&mut j, &note_seed);
    let mut git_seed = submitted(&j, "seed git", "personal", DATE, false);
    git_seed.source = git_source.clone();
    git_seed.metadata["source"]["source_id"] = json!(git_source.as_str());
    git_seed.metadata["source"]["agent"]["feeder"] = json!("git");
    register(&mut j, &git_seed);

    let pad = (0..30)
        .map(|k| format!("filler{k}"))
        .collect::<Vec<_>>()
        .join(" ");

    let mut expired_ids = Vec::new();
    let mut since_targets = Vec::new();
    let mut feeder_targets = Vec::new();
    let mut expiry_targets = Vec::new();

    j.begin_batch(32 * 1024 * 1024).unwrap();
    // Case A (`since` filter): 90 high-BM25 old notes + 5 lower-BM25 newer targets (> 80 cut).
    for i in 0..90usize {
        let s = submitted(
            &j,
            &format!("sinceterm sinceterm sinceterm s{i}"),
            "personal",
            "2026-09-01T08:00:00.000000000Z",
            false,
        );
        commit(&mut j, s);
    }
    for i in 0..5usize {
        let s = submitted(
            &j,
            &format!("sinceterm {pad} starget{i}"),
            "personal",
            "2026-09-15T08:00:00.000000000Z",
            false,
        );
        since_targets.push(commit(&mut j, s).0);
    }

    // Case B (`feeders` filter): 90 high-BM25 git notes + 5 lower-BM25 note targets.
    for i in 0..90usize {
        let mut s = submitted(
            &j,
            &format!("feederterm feederterm feederterm g{i}"),
            "personal",
            DATE,
            false,
        );
        s.source = git_source.clone();
        s.metadata["source"]["source_id"] = json!(git_source.as_str());
        s.metadata["source"]["agent"]["feeder"] = json!("git");
        commit(&mut j, s);
    }
    for i in 0..5usize {
        let s = submitted(
            &j,
            &format!("feederterm {pad} ftarget{i}"),
            "personal",
            DATE,
            false,
        );
        feeder_targets.push(commit(&mut j, s).0);
    }

    // Case C (`expiry` filter): 90 high-BM25 expired notes + 5 lower-BM25 live targets.
    for i in 0..90usize {
        let s = submitted(
            &j,
            &format!("expiryterm expiryterm expiryterm e{i}"),
            "personal",
            DATE,
            false,
        );
        expired_ids.push(commit(&mut j, s).0);
    }
    for i in 0..5usize {
        let s = submitted(
            &j,
            &format!("expiryterm {pad} etarget{i}"),
            "personal",
            DATE,
            false,
        );
        expiry_targets.push(commit(&mut j, s).0);
    }
    j.commit_batch().unwrap();

    for id in &expired_ids {
        j.db.execute(
            "UPDATE observations SET expires_at_utc='2000-01-01T00:00:00.000000000Z' WHERE observation_id=?1",
            &[Param::Text(id)],
        )
        .unwrap();
    }

    let now = canonical(&j.now()).unwrap();

    // 1. `since` cut-overflow (0 surviving under top-80 cut -> must retry uncut and return all 5).
    let since = "2026-09-10T00:00:00.000000000Z";
    let since_filter = Filter {
        since: Some(since.into()),
        ..Filter::default()
    };
    let fts_since = keyword_query("sinceterm", " AND ").unwrap().unwrap();
    let want_since = uncut(
        &j,
        SEARCH_SQL,
        vec![
            Param::Text(&fts_since),
            Param::Text("personal"),
            Param::Text(&now),
            Param::Text(since),
            Param::Text("[]"),
            Param::Integer(20),
        ],
    );
    assert_eq!(want_since.len(), 5);
    let _ = take_ranked_sql_runs();
    let got_since = ids(j
        .search_filtered(&ws, "sinceterm", &since_filter, 20)
        .unwrap());
    assert_eq!(got_since, want_since);
    assert_eq!(
        take_ranked_sql_runs(),
        2,
        "since cut-overflow must retry uncut"
    );
    for id in &since_targets {
        assert!(got_since.contains(id));
    }

    // Also verify `limit = 1` cut-overflow (sentinel must occupy slot 0 when 0 survive top 4).
    let want_since_1 = uncut(
        &j,
        SEARCH_SQL,
        vec![
            Param::Text(&fts_since),
            Param::Text("personal"),
            Param::Text(&now),
            Param::Text(since),
            Param::Text("[]"),
            Param::Integer(1),
        ],
    );
    assert_eq!(want_since_1.len(), 1);
    let _ = take_ranked_sql_runs();
    let got_since_1 = ids(j
        .search_filtered(&ws, "sinceterm", &since_filter, 1)
        .unwrap());
    assert_eq!(got_since_1, want_since_1);
    assert_eq!(
        take_ranked_sql_runs(),
        2,
        "limit=1 cut-overflow must retry uncut"
    );

    // 2. `feeders` cut-overflow (top 90 are git; filter asks for note -> must retry uncut).
    let note_filter = Filter {
        feeders: vec![Feeder::Note],
        ..Filter::default()
    };
    let fts_feeder = keyword_query("feederterm", " AND ").unwrap().unwrap();
    let want_feeder = uncut(
        &j,
        SEARCH_SQL,
        vec![
            Param::Text(&fts_feeder),
            Param::Text("personal"),
            Param::Text(&now),
            Param::Text(""),
            Param::Text("[\"note\"]"),
            Param::Integer(20),
        ],
    );
    assert_eq!(want_feeder.len(), 5);
    let _ = take_ranked_sql_runs();
    let got_feeder = ids(j
        .search_filtered(&ws, "feederterm", &note_filter, 20)
        .unwrap());
    assert_eq!(got_feeder, want_feeder);
    assert_eq!(
        take_ranked_sql_runs(),
        2,
        "feeders cut-overflow must retry uncut"
    );
    for id in &feeder_targets {
        assert!(got_feeder.contains(id));
    }

    // 3. `expiry` cut-overflow (top 90 are expired; 5 live targets sit past rank 80 -> retry uncut).
    let fts_expiry = keyword_query("expiryterm", " AND ").unwrap().unwrap();
    let want_expiry = uncut(
        &j,
        SEARCH_SQL,
        vec![
            Param::Text(&fts_expiry),
            Param::Text("personal"),
            Param::Text(&now),
            Param::Text(""),
            Param::Text("[]"),
            Param::Integer(20),
        ],
    );
    assert_eq!(want_expiry.len(), 5);
    let _ = take_ranked_sql_runs();
    let got_expiry = ids(j
        .search_filtered(&ws, "expiryterm", &Filter::default(), 20)
        .unwrap());
    assert_eq!(got_expiry, want_expiry);
    assert_eq!(
        take_ranked_sql_runs(),
        2,
        "expiry cut-overflow must retry uncut"
    );
    for id in &expiry_targets {
        assert!(got_expiry.contains(id));
    }

    // 4. Partial cut-overflow (1 high-BM25 target inside top 80 + 5 targets past rank 80,
    //    limit = 20 -> 1 < 20 under cut, so sentinel must still trigger uncut retry).
    let top_target = submitted(
        &j,
        "sinceterm sinceterm sinceterm sinceterm stopmatch",
        "personal",
        "2026-09-15T08:00:00.000000000Z",
        false,
    );
    let top_id = commit(&mut j, top_target).0;
    let want_partial = uncut(
        &j,
        SEARCH_SQL,
        vec![
            Param::Text(&fts_since),
            Param::Text("personal"),
            Param::Text(&now),
            Param::Text(since),
            Param::Text("[]"),
            Param::Integer(20),
        ],
    );
    assert_eq!(want_partial.len(), 6);
    assert_eq!(want_partial[0], top_id);
    let _ = take_ranked_sql_runs();
    let got_partial = ids(j
        .search_filtered(&ws, "sinceterm", &since_filter, 20)
        .unwrap());
    assert_eq!(got_partial, want_partial);
    assert_eq!(
        take_ranked_sql_runs(),
        2,
        "partial (< limit) cut-overflow must retry uncut"
    );

    // For `limit = 1`, that 1 high-BM25 surviving target fills `limit` under the cut,
    // dropping the sentinel and completing in a single SQL execution!
    let _ = take_ranked_sql_runs();
    let got_top_1 = ids(j
        .search_filtered(&ws, "sinceterm", &since_filter, 1)
        .unwrap());
    assert_eq!(got_top_1, vec![top_id]);
    assert_eq!(
        take_ranked_sql_runs(),
        1,
        "limit=1 satisfied under cut must finish in 1 SQL execution"
    );
}

#[test]
#[ignore]
fn bench_ranked_8k() {
    use std::time::{Duration, Instant};

    const NOTES: usize = 8_000;
    const WARMUP: usize = 5;
    const SAMPLES: usize = 40;
    const FILLER: &[&str] = &[
        "note", "index", "journal", "query", "match", "token", "brief", "commit", "window",
        "source", "feeder", "cipher", "payload", "record", "filter", "recent", "status", "forget",
        "ingest", "context", "search", "bench", "sample", "latency", "table", "seed", "fixed",
        "plain", "local", "store", "limit", "bytes", "line", "item",
    ];

    let f = Fixture::new();
    let mut j = f.create();
    let mut state: u64 = 276;
    let mut mix = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        state
    };

    let first = submitted(&j, "n00000 sqlite bootstrap", "personal", DATE, false);
    register(&mut j, &first);
    j.begin_batch(64 * 1024 * 1024).unwrap();
    commit(&mut j, first);
    for i in 1..NOTES {
        let mut text = format!("n{i:05}");
        if i % 10 == 0 {
            text.push_str(" sqlite");
        }
        if matches!(i, 123 | 3456 | 6789) {
            text.push_str(" sparsehit");
        }
        if matches!(i, 200 | 1500 | 3200 | 5100 | 7400) {
            text.push_str(" ctxsparse");
        }
        for _ in 0..6 {
            let word = FILLER[(mix() as usize) % FILLER.len()];
            text.push(' ');
            text.push_str(word);
        }
        let s = submitted(&j, &text, "personal", DATE, false);
        commit(&mut j, s);
        if (i + 1) % 500 == 0 {
            j.commit_batch().unwrap();
            if i + 1 < NOTES {
                j.begin_batch(64 * 1024 * 1024).unwrap();
            }
        }
    }
    if j.batch_open() {
        j.commit_batch().unwrap();
    }

    let ws = workspace();
    let filter = Filter::default();

    fn measure(label: &str, mut f: impl FnMut() -> usize) {
        let mut hits = 0;
        for _ in 0..WARMUP {
            hits = f();
        }
        let mut samples = Vec::with_capacity(SAMPLES);
        for _ in 0..SAMPLES {
            let t0 = Instant::now();
            hits = f();
            samples.push(t0.elapsed());
        }
        samples.sort();
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let p50 = ms(samples[(50 * samples.len()).div_ceil(100) - 1]);
        let p95 = ms(samples[(95 * samples.len()).div_ceil(100) - 1]);
        let mean = samples.iter().map(|d| ms(*d)).sum::<f64>() / samples.len() as f64;
        eprintln!("{label:<32} hits={hits:<4} p50={p50:6.3}ms  p95={p95:6.3}ms  mean={mean:6.3}ms");
    }

    eprintln!("=== bench_ranked_8k (notes={NOTES}, warmup={WARMUP}, samples={SAMPLES}) ===");
    measure("sparse search (3 hits)", || {
        j.search_filtered(&ws, "sparsehit", &filter, 20)
            .unwrap()
            .len()
    });
    measure("0-hit search (no-answer alpha)", || {
        j.search_filtered(&ws, "xylophone orchestra", &filter, 20)
            .unwrap()
            .len()
    });
    measure("0-hit search (no-answer token)", || {
        j.search_filtered(&ws, "x99z88q77", &filter, 20)
            .unwrap()
            .len()
    });
    measure("sparse context (5 hits)", || {
        j.context(&ws, Some("ctxsparse"), &filter).unwrap().0.len()
    });
    measure("broad search (>100 hits)", || {
        j.search_filtered(&ws, "sqlite", &filter, 20).unwrap().len()
    });
}
