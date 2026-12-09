use super::super::hybrid::LOAD_SQL;
use super::read::{
    ACTIVITY_LAST_SQL, ACTIVITY_LOCATORS_SQL, ACTIVITY_SQL, CONTEXT_SQL, GAPS_SQL, ITEMS_SQL,
    LATEST_SOURCE_EVENT_SQL, LATEST_WORKSPACE_EVENT_SQL, OLDEST_EVIDENCE_SQL,
    PREVIEW_FORGET_ITEM_SQL, READ_RECORD_SQL, READ_RECORDS_SQL, RECENT_SQL, SEARCH_SQL,
    SNAPSHOT_PREVIEW_FORGET_ITEM_SQL,
};
use super::*;

/// Loop rows of EXPLAIN QUERY PLAN as (alias, detail), outermost first. A subquery's loops
/// (the feeder filter's json_each) are included; see `joins` for the top-level join loops.
fn loops(journal: &Journal, sql: &str, params: &[Param<'_>]) -> Vec<(String, String)> {
    plan_rows(journal, sql, params)
        .into_iter()
        .map(|(_, alias, detail)| (alias, detail))
        .collect()
}

/// Only the top-level join loops (parent 0), outermost first.
fn joins(journal: &Journal, sql: &str, params: &[Param<'_>]) -> Vec<(String, String)> {
    plan_rows(journal, sql, params)
        .into_iter()
        .filter(|(parent, _, _)| *parent == 0)
        .map(|(_, alias, detail)| (alias, detail))
        .collect()
}

/// Every EXPLAIN QUERY PLAN detail line, including `USE TEMP B-TREE`.
fn details(journal: &Journal, sql: &str, params: &[Param<'_>]) -> Vec<String> {
    journal
        .db
        .query(&format!("EXPLAIN QUERY PLAN {sql}"), params)
        .unwrap()
        .iter()
        .filter_map(|row| match row.last() {
            Some(Cell::Text(detail)) => Some(detail.clone()),
            _ => None,
        })
        .collect()
}

/// SCAN and SEARCH rows as (parent, alias, detail).
fn plan_rows(journal: &Journal, sql: &str, params: &[Param<'_>]) -> Vec<(i64, String, String)> {
    let rows = journal
        .db
        .query(&format!("EXPLAIN QUERY PLAN {sql}"), params)
        .unwrap();
    rows.iter()
        .filter_map(|row| match (row.get(1), row.last()) {
            (Some(Cell::Integer(parent)), Some(Cell::Text(detail))) => {
                Some((*parent, detail.clone()))
            }
            _ => None,
        })
        .filter_map(|(parent, detail)| {
            let mut words = detail.split_whitespace();
            let op = words.next()?;
            let alias = words.next()?.to_owned();
            matches!(op, "SCAN" | "SEARCH").then_some((parent, alias, detail))
        })
        .collect()
}

/// The key columns a loop is constrained on, e.g. `(observation_id=? AND modality=?)`.
fn keys(detail: &str) -> Vec<String> {
    let inner = detail.rsplit_once('(').map_or("", |(_, rest)| rest);
    inner
        .trim_end_matches(')')
        .split(" AND ")
        .filter_map(|term| {
            term.split_once('=')
                .map(|(column, _)| column.trim().to_owned())
        })
        .collect()
}

/// Every inner loop is a keyed SEARCH on more than the workspace.
fn inner_loops_are_keyed(plan: &[(String, String)]) {
    for (alias, detail) in &plan[1..] {
        let keys = keys(detail);
        assert!(
            detail.starts_with("SEARCH") && keys.iter().any(|k| k != "workspace_id"),
            "{alias} is not a keyed lookup: {plan:?}"
        );
    }
}

#[test]
fn read_record_is_driven_by_the_observation() {
    let fixture = Fixture::new();
    let journal = fixture.create();
    let params = [
        Param::Text("id"),
        Param::Text("personal"),
        Param::Text(DATE),
    ];
    let plan = loops(&journal, READ_RECORD_SQL, &params);
    assert_eq!(plan.len(), 2, "{plan:?}");
    let (alias, detail) = &plan[0];
    assert_eq!(alias, "r", "{plan:?}");
    assert!(detail.starts_with("SEARCH"), "{plan:?}");
    assert!(keys(detail).contains(&"observation_id".into()), "{plan:?}");
    inner_loops_are_keyed(&plan);
    let (alias, detail) = &plan[1];
    assert_eq!(alias, "p", "{plan:?}");
    assert!(keys(detail).contains(&"payload_id".into()), "{plan:?}");
}

/// FTS matches drive into a single MATERIALIZED CTE; f, r (covering index), and o (keyed)
/// follow in that order; the cut reads the materialized CTE (never re-scanning FTS), and the
/// feeder filter's json_each subquery is the only other scan.
fn assert_search_plan(journal: &Journal, since: &str, feeders: &str) {
    for nth in [79, -1] {
        let params = [
            Param::Text("\"canary\""),
            Param::Text("personal"),
            Param::Text(DATE),
            Param::Text(since),
            Param::Text(feeders),
            Param::Integer(20),
            Param::Integer(nth),
        ];
        assert_fts_first(journal, SEARCH_SQL, &params);
    }
}

/// Context ORs its terms; its join is search's, so the same plan holds.
fn assert_context_plan(journal: &Journal, since: &str, feeders: &str) {
    for nth in [403, -1] {
        let params = [
            Param::Text("\"canary\" OR \"footer\""),
            Param::Text("personal"),
            Param::Text(DATE),
            Param::Text(since),
            Param::Text(feeders),
            Param::Integer(nth),
        ];
        assert_fts_first(journal, CONTEXT_SQL, &params);
    }
}

/// FTS matches materialize once into `m`; `f` (scan of `m`), `r` (covering index), and `o`
/// (keyed on observation_id) follow in that order; the cut reads `m` and `json_each` handles
/// the feeder filter.
fn assert_fts_first(journal: &Journal, sql: &str, params: &[Param<'_>]) {
    assert!(
        !sql.contains("json_extract"),
        "Format 6 query must not call json_extract: {sql}"
    );
    let plan = joins(journal, sql, params);
    let aliases: Vec<_> = plan.iter().map(|(alias, _)| alias.as_str()).collect();
    assert_eq!(aliases, ["f", "r", "o"], "{plan:?}");
    inner_loops_are_keyed(&plan);
    let (_, r_detail) = plan.iter().find(|(a, _)| a == "r").unwrap();
    assert!(
        r_detail.contains("COVERING INDEX payload_refs_by_payload"),
        "r must use covering index: {plan:?}"
    );
    for (alias, key) in [("r", "payload_id"), ("o", "observation_id")] {
        let (_, detail) = plan.iter().find(|(a, _)| a == alias).unwrap();
        assert!(
            keys(detail).contains(&key.into()),
            "{alias} not on {key}: {plan:?}"
        );
    }
    let all = loops(journal, sql, params);
    // FTS virtual table must be scanned exactly once (inside the MATERIALIZED CTE `m`).
    let fts_scans: Vec<_> = all
        .iter()
        .filter(|(alias, detail)| alias == "text_search" && detail.contains("VIRTUAL TABLE"))
        .collect();
    assert_eq!(fts_scans.len(), 1, "FTS must be scored once: {all:?}");
    let eqp_details = details(journal, sql, params);
    assert!(
        eqp_details.iter().any(|d| d == "MATERIALIZE m"),
        "m must be materialized once: {eqp_details:?}"
    );
    assert!(
        eqp_details.iter().any(|d| d == "CO-ROUTINE f"),
        "f must stream via co-routine without extra materialization: {eqp_details:?}"
    );
    let extra: Vec<_> = all.iter().filter(|row| !plan.contains(row)).collect();
    assert!(extra.len() <= 6, "{all:?}");
    for (alias, detail) in &extra {
        assert!(
            alias == "json_each"
                || alias == "m"
                || detail == "SCAN CONSTANT ROW"
                || (alias == "text_search" && detail.contains("VIRTUAL TABLE")),
            "{all:?}"
        );
    }
    let scans: Vec<_> = all
        .iter()
        .filter(|(alias, detail)| detail.starts_with("SCAN") && alias != "f")
        .map(|(alias, _)| alias.as_str())
        .collect();
    assert!(
        scans.iter().all(|alias| {
            *alias == "json_each"
                || *alias == "text_search"
                || *alias == "m"
                || *alias == "CONSTANT"
        }),
        "{all:?}"
    );
}

#[test]
fn search_is_driven_by_fts_matches() {
    let fixture = Fixture::new();
    let journal = fixture.create();
    // Filter unset: no since, every feeder.
    assert_search_plan(&journal, "", "[]");
    // Filter set: since and one feeder.
    assert_search_plan(&journal, DATE, "[\"git\"]");
}

#[test]
fn context_is_driven_by_fts_matches() {
    let fixture = Fixture::new();
    let journal = fixture.create();
    assert_context_plan(&journal, "", "[]");
    assert_context_plan(&journal, DATE, "[\"git\"]");
}

/// Loads planner statistics as if ANALYZE had seen them: (table, index, stat) rows.
fn skew(journal: &Journal, stats: &[(&str, &str, &str)]) {
    journal.db.execute("ANALYZE", &[]).unwrap();
    journal.db.execute("DELETE FROM sqlite_stat1", &[]).unwrap();
    for (table, index, stat) in stats {
        journal
            .db
            .execute(
                "INSERT INTO sqlite_stat1(tbl,idx,stat) VALUES(?1,?2,?3)",
                &[Param::Text(table), Param::Text(index), Param::Text(stat)],
            )
            .unwrap();
    }
    journal.db.execute("ANALYZE sqlite_schema", &[]).unwrap();
}

#[test]
fn search_join_order_holds_whatever_the_statistics() {
    // The schema alone already gives f, r, o; each CROSS JOIN keeps that order should
    // statistics ever say otherwise. Few refs tempt r ahead of f; an unselective
    // observations key tests that o stays inner.
    let few_refs = [
        ("observation_payloads", "payload_refs_by_payload", "2 1"),
        ("observation_payloads", "payload_refs_by_expiry", "2 1"),
        (
            "observation_payloads",
            "observation_payloads_m1_one_per_modality",
            "2 1 1",
        ),
        (
            "observations",
            "sqlite_autoindex_observations_2",
            "1000000 1 1",
        ),
    ];
    let loose_observations = [
        (
            "observation_payloads",
            "payload_refs_by_payload",
            "1000000 1",
        ),
        (
            "observations",
            "sqlite_autoindex_observations_1",
            "1000000 1000000",
        ),
        (
            "observations",
            "sqlite_autoindex_observations_2",
            "1000000 1000000 1000000",
        ),
    ];
    for stats in [&few_refs[..], &loose_observations[..]] {
        let fixture = Fixture::new();
        let journal = fixture.create();
        skew(&journal, stats);
        let params = [
            Param::Text("\"canary\""),
            Param::Text("personal"),
            Param::Text(DATE),
            Param::Text(DATE),
            Param::Text("[\"git\"]"),
            Param::Integer(20),
            Param::Integer(79),
        ];
        let plan = joins(&journal, SEARCH_SQL, &params);
        let aliases: Vec<_> = plan.iter().map(|(alias, _)| alias.as_str()).collect();
        assert_eq!(aliases, ["f", "r", "o"], "{stats:?}: {plan:?}");
        let context = [&params[..5], &[Param::Integer(403)]].concat();
        let plan = joins(&journal, CONTEXT_SQL, &context);
        let aliases: Vec<_> = plan.iter().map(|(alias, _)| alias.as_str()).collect();
        assert_eq!(aliases, ["f", "r", "o"], "{stats:?}: {plan:?}");
    }
}

/// Format 6: the workspace's observations drive alone via observations_by_scope_time
/// (covering wall_start_utc, device_sequence, expires_at_utc, feeder) with zero temp B-tree;
/// the feeder filter's json_each is the only other loop.
fn assert_recent_plan(journal: &Journal, since: Option<&str>, feeders: &str) {
    let sql = RECENT_SQL;
    let params = [
        Param::Text("personal"),
        Param::Integer(20),
        Param::Text(DATE),
        Param::Text(since.unwrap_or("")),
        Param::Text(feeders),
    ];
    let plan = joins(journal, sql, &params);
    let aliases: Vec<_> = plan.iter().map(|(alias, _)| alias.as_str()).collect();
    assert_eq!(aliases, ["o"], "{plan:?}");
    let (_, detail) = &plan[0];
    assert!(detail.starts_with("SEARCH"), "{plan:?}");
    assert!(keys(detail).contains(&"workspace_id".into()), "{plan:?}");
    let all = loops(journal, sql, &params);
    let extra: Vec<_> = all.iter().filter(|row| !plan.contains(row)).collect();
    assert!(
        extra.iter().all(|(alias, _)| alias == "json_each"),
        "{all:?}"
    );
    let details = details(journal, sql, &params);
    assert!(
        detail.contains("USING INDEX observations_by_scope_time")
            && detail.contains("wall_start_utc"),
        "{details:?}"
    );
    assert!(
        details.iter().all(|d| !d.contains("TEMP B-TREE")),
        "{details:?}"
    );
}

#[test]
fn recent_is_driven_by_the_workspace_whatever_the_statistics() {
    // An unselective expiry index tempts a scan of every workspace's expiry ahead of o.
    let loose_expiry_index = [
        (
            "observations",
            "observations_by_scope_time",
            "1000000 1000000 1000000 1",
        ),
        (
            "observations",
            "observations_by_workspace_sequence",
            "1000000 1000000 1",
        ),
        ("observations", "observations_by_expiry", "10 10"),
    ];
    for stats in [&[][..], &loose_expiry_index[..]] {
        let fixture = Fixture::new();
        let journal = fixture.create();
        if !stats.is_empty() {
            skew(&journal, stats);
        }
        // Filter unset, then since and one feeder.
        assert_recent_plan(&journal, None, "[]");
        assert_recent_plan(&journal, Some(DATE), "[\"git\"]");
    }
}

/// Format 6: one source's rows drive alone by covering index observations_by_source_locator
/// (including expires_at_utc) with zero expiry join.
fn assert_activity_plan(journal: &Journal) {
    let params = [
        Param::Text("git"),
        Param::Text("personal"),
        Param::Text(DATE),
    ];
    let plan = loops(journal, ACTIVITY_SQL, &params);
    let aliases: Vec<_> = plan.iter().map(|(alias, _)| alias.as_str()).collect();
    assert_eq!(aliases, ["o"], "{plan:?}");
    let (_, detail) = &plan[0];
    assert!(detail.starts_with("SEARCH"), "{plan:?}");
    assert!(
        detail.contains("USING COVERING INDEX observations_by_source_locator"),
        "{plan:?}"
    );
    assert!(keys(detail).contains(&"source_id".into()), "{plan:?}");
}

#[test]
fn activity_is_driven_by_the_source_whatever_the_statistics() {
    // A source index that looks unselective tempts the workspace index or an expiry scan.
    let loose_source_index = [
        (
            "observations",
            "observations_by_source_time",
            "1000000 1000000 1",
        ),
        (
            "observations",
            "observations_by_source_locator",
            "1000000 1000000 1000000 1000000 1000000 1",
        ),
        (
            "observations",
            "observations_by_scope_time",
            "1000000 2 1 1",
        ),
        ("observations", "observations_by_expiry", "10 10"),
    ];
    let tight_expiry = [
        (
            "observations",
            "observations_by_source_time",
            "1000000 1000000 1",
        ),
        (
            "observations",
            "observations_by_source_locator",
            "1000000 1000000 1000000 1000000 1000000 1",
        ),
        ("observations", "observations_by_expiry", "10 1"),
    ];
    for stats in [&[][..], &loose_source_index[..], &tight_expiry[..]] {
        let fixture = Fixture::new();
        let journal = fixture.create();
        if !stats.is_empty() {
            skew(&journal, stats);
        }
        assert_activity_plan(&journal);
    }
}

#[test]
fn gaps_are_one_scan_of_the_gap_table() {
    let fixture = Fixture::new();
    let journal = fixture.create();
    let plan = loops(
        &journal,
        GAPS_SQL,
        &[Param::Text(DATE), Param::Text(""), Param::Text("")],
    );
    assert_eq!(plan.len(), 1, "{plan:?}");
    assert!(plan[0].1.starts_with("SCAN coverage_gaps"), "{plan:?}");
}

#[test]
fn hybrid_vector_load_walks_without_rowid_pk_and_covering_refs_without_temp_sort() {
    let fixture = Fixture::new();
    let journal = fixture.create();
    let params = [
        Param::Text("personal"),
        Param::Text(MODEL_ID),
        Param::Text(""),
        Param::Text(""),
        Param::Text(DATE),
    ];
    let plan = joins(&journal, LOAD_SQL, &params);
    let aliases: Vec<_> = plan.iter().map(|(alias, _)| alias.as_str()).collect();
    assert_eq!(aliases, ["e", "r", "o"], "{plan:?}");
    assert!(
        plan[0].1.contains("PRIMARY KEY"),
        "e must walk WITHOUT ROWID PRIMARY KEY: {plan:?}"
    );
    assert!(
        plan[1].1.contains("COVERING INDEX payload_refs_by_payload"),
        "r must use covering index: {plan:?}"
    );
    inner_loops_are_keyed(&plan);
    let lines = details(&journal, LOAD_SQL, &params);
    assert!(
        lines.iter().all(|d| !d.contains("TEMP B-TREE")),
        "LOAD_SQL must not materialize a temp sort: {lines:?}"
    );
}

#[test]
fn fast_activity_skip_scan_and_batched_reads_use_indexes() {
    let fixture = Fixture::new();
    let journal = fixture.create();

    let last = details(
        &journal,
        ACTIVITY_LAST_SQL,
        &[Param::Text("git"), Param::Text("personal")],
    );
    assert!(
        last.iter()
            .any(|d| d.contains("USING INDEX observations_by_source_time")),
        "{last:?}"
    );
    assert!(last.iter().all(|d| !d.contains("TEMP B-TREE")), "{last:?}");

    let locators = details(
        &journal,
        ACTIVITY_LOCATORS_SQL,
        &[Param::Text("git"), Param::Text("personal")],
    );
    let covering_seeks = locators
        .iter()
        .filter(|d| d.contains("USING COVERING INDEX observations_by_source_locator"))
        .count();
    assert_eq!(covering_seeks, 2, "{locators:?}");

    let oldest = details(
        &journal,
        OLDEST_EVIDENCE_SQL,
        &[Param::Text("personal"), Param::Text(DATE)],
    );
    assert!(
        oldest
            .iter()
            .any(|d| d.contains("USING INDEX observations_by_scope_time")),
        "{oldest:?}"
    );
    assert!(
        oldest.iter().all(|d| !d.contains("TEMP B-TREE")),
        "{oldest:?}"
    );

    let latest_src = details(
        &journal,
        LATEST_SOURCE_EVENT_SQL,
        &[
            Param::Text("git"),
            Param::Text("personal"),
            Param::Text(DATE),
        ],
    );
    assert!(
        latest_src
            .iter()
            .any(|d| d.contains("USING INDEX observations_by_source_time")),
        "{latest_src:?}"
    );
    let latest_ws = details(
        &journal,
        LATEST_WORKSPACE_EVENT_SQL,
        &[Param::Text("personal"), Param::Text(DATE)],
    );
    assert!(
        latest_ws
            .iter()
            .any(|d| d.contains("USING COVERING INDEX observations_by_scope_time")),
        "{latest_ws:?}"
    );

    let batch_payloads = joins(
        &journal,
        READ_RECORDS_SQL,
        &[
            Param::Text("personal"),
            Param::Text(DATE),
            Param::Text("[\"id1\",\"id2\"]"),
        ],
    );
    let aliases: Vec<_> = batch_payloads.iter().map(|(a, _)| a.as_str()).collect();
    assert_eq!(aliases, ["j", "r", "p"], "{batch_payloads:?}");
    inner_loops_are_keyed(&batch_payloads);

    let batch_items = joins(
        &journal,
        ITEMS_SQL,
        &[
            Param::Text("personal"),
            Param::Text(DATE),
            Param::Text("[\"id1\",\"id2\"]"),
        ],
    );
    let aliases: Vec<_> = batch_items.iter().map(|(a, _)| a.as_str()).collect();
    assert_eq!(aliases, ["j", "o"], "{batch_items:?}");
    inner_loops_are_keyed(&batch_items);
}

#[test]
fn forget_item_preview_uses_indexed_union_without_scanning_observations() {
    let fixture = Fixture::new();
    let journal = fixture.create();

    for (name, sql, params) in [
        (
            "PREVIEW_FORGET_ITEM_SQL",
            PREVIEW_FORGET_ITEM_SQL,
            &[Param::Text("personal"), Param::Text("obs-id")][..],
        ),
        (
            "SNAPSHOT_PREVIEW_FORGET_ITEM_SQL",
            SNAPSHOT_PREVIEW_FORGET_ITEM_SQL,
            &[
                Param::Text("personal"),
                Param::Text("obs-id"),
                Param::Text(DATE),
            ][..],
        ),
    ] {
        let eqp = details(&journal, sql, params);
        assert!(
            eqp.iter()
                .all(|d| !d.contains("SCAN o") && !d.contains("SCAN observations")),
            "{name} must never scan observations: {eqp:?}"
        );
        assert!(
            eqp.iter()
                .all(|d| !d.contains("SCAN s") && !d.contains("SCAN l")),
            "{name} must never scan sessions or session_links: {eqp:?}"
        );
        let obs_seeks = eqp
            .iter()
            .filter(|d| d.contains("SEARCH o USING") && d.contains("observation_id=?"))
            .count();
        assert_eq!(
            obs_seeks, 2,
            "{name} must do keyed observation_id seeks in both UNION arms: {eqp:?}"
        );
        assert!(
            eqp.iter()
                .any(|d| d.contains("SEARCH s USING INDEX sessions_by_brief")),
            "{name} must seek sessions via sessions_by_brief: {eqp:?}"
        );
        assert!(
            eqp.iter()
                .any(|d| d.contains("SEARCH l USING INDEX session_links_by_session")),
            "{name} must seek session_links via session_links_by_session: {eqp:?}"
        );
    }
}
