use super::read::{READ_RECORD_SQL, SEARCH_SQL};
use super::*;

/// Loop rows of EXPLAIN QUERY PLAN as (alias, detail), outermost first.
fn loops(journal: &Journal, sql: &str, params: &[Param<'_>]) -> Vec<(String, String)> {
    let rows = journal
        .db
        .query(&format!("EXPLAIN QUERY PLAN {sql}"), params)
        .unwrap();
    rows.iter()
        .filter_map(|row| match row.last() {
            Some(Cell::Text(detail)) => Some(detail.clone()),
            _ => None,
        })
        .filter_map(|detail| {
            let mut words = detail.split_whitespace();
            let op = words.next()?;
            let alias = words.next()?.to_owned();
            matches!(op, "SCAN" | "SEARCH").then_some((alias, detail))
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
    assert!(keys(detail).contains(&"observation_id".into()), "{plan:?}");
    inner_loops_are_keyed(&plan);
    let (alias, detail) = &plan[1];
    assert_eq!(alias, "p", "{plan:?}");
    assert!(keys(detail).contains(&"payload_id".into()), "{plan:?}");
}

#[test]
fn search_is_driven_by_fts_matches() {
    let fixture = Fixture::new();
    let journal = fixture.create();
    let params = [
        Param::Text("\"canary\""),
        Param::Text("personal"),
        Param::Integer(20),
        Param::Text(DATE),
    ];
    let plan = loops(&journal, SEARCH_SQL, &params);
    assert_eq!(plan.len(), 4, "{plan:?}");
    let (alias, detail) = &plan[0];
    assert_eq!(alias, "f", "{plan:?}");
    assert!(detail.contains("VIRTUAL TABLE"), "{plan:?}");
    inner_loops_are_keyed(&plan);
}
