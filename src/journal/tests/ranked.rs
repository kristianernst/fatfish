//! `Journal::ranked` joins only the best matches; it must return what the uncut query does.
use super::read::{CONTEXT_SQL, CUT_PER_ROW, SEARCH_SQL, UNCUT, keyword_query};
use super::*;

const WORDS: [&str; 4] = ["alpha", "beta", "gamma", "delta"];

fn uncut(j: &Journal, sql: &str, mut params: Vec<Param<'_>>) -> Vec<String> {
    params.push(Param::Text(UNCUT));
    j.db.query(sql, &params)
        .unwrap()
        .iter()
        .map(|row| {
            let envelope: Value = serde_json::from_str(text(&row[0]).unwrap()).unwrap();
            envelope["observation_id"].as_str().unwrap().to_owned()
        })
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
            "UPDATE observation_expiry SET expires_at_utc='2000-01-01T00:00:00.000000000Z' WHERE observation_id=?1",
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
