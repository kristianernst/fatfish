//! Format 6 (`compact`): stored envelopes lose the fields their columns hold and every
//! read rebuilds them exactly.
use super::*;
use compact::Columns;

const NOW: &str = "2026-09-11T08:15:00.000000000Z";

fn example(name: &str) -> Value {
    serde_json::from_str(match name {
        "text" => include_str!("../../../examples/m12/observation-text.json"),
        "paired" => include_str!("../../../examples/m12/observation-paired.json"),
        _ => include_str!("../../../examples/m12/observation-image.json"),
    })
    .unwrap()
}

/// The columns a writer derives from `envelope`, with wall times canonical as it stores them.
fn columns(envelope: &Value) -> (Vec<String>, [i64; 6]) {
    let s = |v: &Value| v.as_str().unwrap().to_owned();
    let n = |v: &Value| s(v).parse::<i64>().unwrap();
    let (auth, time) = (&envelope["authorization"], &envelope["time"]);
    let texts = vec![
        s(&envelope["observation_id"]),
        s(&envelope["workspace_id"]),
        s(&envelope["source"]["source_id"]),
        s(&envelope["device_id"]),
        s(&envelope["boot_id"]),
        s(&envelope["adapter"]["submission_id"]),
        canonical(&s(&time["wall_start"])).unwrap(),
        canonical(&s(&time["wall_end"])).unwrap(),
        s(&time["clock_domain_id"]),
    ];
    let numbers = [
        n(&envelope["device_sequence"]),
        n(&auth["policy_epoch"]),
        n(&auth["source_epoch"]),
        n(&auth["session_epoch"]),
        n(&time["monotonic_start_ns"]),
        n(&time["monotonic_end_ns"]),
    ];
    (texts, numbers)
}

fn view<'a>((t, n): &'a (Vec<String>, [i64; 6])) -> Columns<'a> {
    Columns {
        observation_id: &t[0],
        workspace_id: &t[1],
        source_id: &t[2],
        device_id: &t[3],
        device_sequence: n[0],
        boot_id: &t[4],
        adapter_submission_id: &t[5],
        policy_epoch: n[1],
        source_epoch: n[2],
        session_epoch: n[3],
        wall_start_utc: &t[6],
        wall_end_utc: &t[7],
        monotonic_start_ns: n[4],
        monotonic_end_ns: n[5],
        clock_domain_id: &t[8],
    }
}

/// Every row of `table` as a read rebuilds it: (rowid, whole envelope), by rowid.
fn rebuilt(db: &Connection, table: &str) -> Vec<(i64, Value)> {
    let sql = format!(
        "SELECT o.rowid,{} FROM {table} o ORDER BY o.rowid",
        compact::stored!()
    );
    let rows = db.query(&sql, &[]).unwrap();
    rows.iter()
        .map(|row| {
            let mut envelope: Value = serde_json::from_str(text(&row[1]).unwrap()).unwrap();
            compact::expand(&mut envelope, &Columns::from_row(&row[2..]).unwrap());
            (integer(row[0].clone()).unwrap(), envelope)
        })
        .collect()
}

/// Each observation id with its whole envelope, keys sorted.
pub(super) fn whole(db: &Connection) -> Vec<(String, String)> {
    let mut rows: Vec<_> = rebuilt(db, "observations")
        .into_iter()
        .map(|(_, e)| {
            (
                e["observation_id"].as_str().unwrap().to_owned(),
                e.to_string(),
            )
        })
        .collect();
    rows.sort();
    rows
}

/// Stores `envelope` the way the writer does and reads it back the way a read does.
fn round_trip(db: &Connection, envelope: &Value, row: &(Vec<String>, [i64; 6])) -> (Value, Value) {
    db.execute("DELETE FROM temp.o", &[]).unwrap();
    let mut stored = envelope.clone();
    compact::compact(&mut stored, &view(row));
    compact::insert(db, "temp.o", None, &view(row), &stored.to_string()).unwrap();
    let mut read = rebuilt(db, "temp.o");
    (stored, read.remove(0).1)
}

/// Rewrites a store as format 5 wrote it: the contract's `observations`, whose checks pin
/// every envelope field to its column, holding whole envelopes.
pub(super) fn to_format_5(db: &Connection) {
    let start = SCHEMA.find("CREATE TABLE observations (").unwrap();
    let end = start + SCHEMA[start..].find(") STRICT;").unwrap() + ") STRICT;".len();
    let table = SCHEMA[start..end].replace("TABLE observations (", "TABLE observations_v5 (");
    let indexes = MIGRATE_6_SWAP
        .lines()
        .filter(|line| line.starts_with("CREATE INDEX"))
        .collect::<Vec<_>>()
        .join("\n");
    let rows = db
        .query(
            concat!(
                "SELECT o.rowid,",
                compact::stored!(),
                " FROM observations o"
            ),
            &[],
        )
        .unwrap();
    db.execute("PRAGMA foreign_keys=OFF", &[]).unwrap();
    execute_script(db, &table).unwrap();
    for row in &rows {
        let columns = Columns::from_row(&row[2..]).unwrap();
        let mut envelope: Value = serde_json::from_str(text(&row[1]).unwrap()).unwrap();
        compact::expand(&mut envelope, &columns);
        let rowid = Some(integer(row[0].clone()).unwrap());
        compact::insert(
            db,
            "observations_v5",
            rowid,
            &columns,
            &envelope.to_string(),
        )
        .unwrap();
    }
    execute_script(
        db,
        &format!(
            "DROP TABLE observations;
            ALTER TABLE observations_v5 RENAME TO observations;
            {indexes}
            UPDATE schema_meta SET value='5' WHERE key='schema_version';"
        ),
    )
    .unwrap();
    db.execute("PRAGMA foreign_keys=ON", &[]).unwrap();
}

#[test]
fn format_5_upgrades_to_compact_envelopes_that_read_back_whole() {
    let f = Fixture::new();
    let mut j = f.create();
    for (i, paired) in [false, true, false].into_iter().enumerate() {
        let s = submitted(&j, &format!("{CANARY}{i}"), "personal", NOW, paired);
        register(&mut j, &s);
        commit(&mut j, s);
    }
    to_format_5(&j.db);
    let before_rows = whole(&j.db);
    let bytes = "SELECT sum(length(envelope_json)) FROM observations";
    let before = integer(j.db.scalar(bytes, &[]).unwrap()).unwrap();
    drop(j);
    let other = Fixture::new();
    let fresh = other.create();

    let j = f.reopen();
    assert_eq!(
        j.db.scalar(
            "SELECT value FROM schema_meta WHERE key='schema_version'",
            &[]
        )
        .unwrap(),
        Cell::Text("6".into())
    );
    assert_eq!(whole(&j.db), before_rows);
    let after = integer(j.db.scalar(bytes, &[]).unwrap()).unwrap();
    assert!(after * 4 < before * 3, "{before} -> {after}");
    let sql = "SELECT type,name,sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY 1,2";
    assert_eq!(
        j.db.query(sql, &[]).unwrap(),
        fresh.db.query(sql, &[]).unwrap()
    );
    assert_eq!(
        j.search(&workspace(), &format!("{CANARY}1"), 10)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn every_envelope_reads_back_exactly_as_written() {
    let f = Fixture::new();
    let j = f.create();
    j.db.execute(
        "CREATE TEMP TABLE o AS SELECT * FROM observations WHERE 0",
        &[],
    )
    .unwrap();
    let canonical_times = |mut v: Value| {
        v["time"]["wall_start"] = json!(NOW);
        v["time"]["wall_end"] = json!(NOW);
        let time = v["time"].clone();
        for rep in v["representations"].as_array_mut().unwrap() {
            rep["time"] = time.clone();
        }
        v
    };
    let mut skewed = canonical_times(example("text"));
    skewed["device_sequence"] = json!("0042");
    let cases = [
        ("text", example("text")),
        ("paired", example("paired")),
        ("image", example("image")),
        ("text, canonical times", canonical_times(example("text"))),
        ("paired, equal times", canonical_times(example("paired"))),
        ("text, a field unlike its column", skewed),
    ];
    for (name, envelope) in cases {
        let row = columns(&envelope);
        let (stored, read) = round_trip(&j.db, &envelope, &row);
        assert_eq!(read, envelope, "{name}");
        assert!(stored.get("observation_id").is_none(), "{name}");
        assert!(stored["authorization"].get("class").is_none(), "{name}");
        // A missing [1].time would make json_insert append a third representation.
        let reps = |v: &Value| v["representations"].as_array().unwrap().len();
        assert_eq!(reps(&read), reps(&envelope), "{name}");
    }
    // Times strip only where the columns rebuild them: canonical, and one representation.
    let row = columns(&canonical_times(example("text")));
    let (stored, _) = round_trip(&j.db, &canonical_times(example("text")), &row);
    assert!(stored.get("time").is_none());
    assert!(stored["representations"][0].get("time").is_none());
    let paired = canonical_times(example("paired"));
    let (stored, _) = round_trip(&j.db, &paired, &columns(&paired));
    assert!(stored.get("time").is_none());
    assert!(stored["representations"][1].get("time").is_some());
    let (stored, _) = round_trip(&j.db, &example("text"), &columns(&example("text")));
    assert!(
        stored.get("time").is_some(),
        "milliseconds are not the stored form"
    );
}

#[test]
fn the_writer_stores_the_compact_form_and_reads_return_the_whole_envelope() {
    let f = Fixture::new();
    let mut j = f.create();
    for paired in [false, true] {
        let s = submitted(&j, CANARY, "personal", NOW, paired);
        register(&mut j, &s);
        let (id, _) = commit(&mut j, s);
        let raw =
            j.db.scalar(
                "SELECT envelope_json FROM observations WHERE observation_id=?1",
                &[Param::Text(&id)],
            )
            .unwrap();
        let raw: Value = serde_json::from_str(text(&raw).unwrap()).unwrap();
        let record = j.item(&workspace(), &id).unwrap().unwrap();
        assert!(raw.get("observation_id").is_none());
        assert!(raw.get("time").is_none());
        assert_eq!(record.envelope["observation_id"], id.as_str());
        assert_eq!(record.envelope["authorization"]["class"], "capture");
        assert_eq!(schema::validate_envelope(&record.envelope), Ok(()));
        let mut again = record.envelope.clone();
        compact::compact(&mut again, &view(&columns(&record.envelope)));
        assert_eq!(again, raw, "paired={paired}");
    }
}
