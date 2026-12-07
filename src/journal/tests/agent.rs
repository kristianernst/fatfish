use super::*;
use crate::policy::authority::PolicyAuthority;
use crate::policy::clock::ManualClock;
use crate::policy::ids::Feeder;

const AGENT_POLICY: &str = r#"{"schema_version":1,"capture_enabled":true,"grants":[{"id":"agents-git-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"git"},"text":true}]}"#;
const VERSION: &str = "SELECT value FROM schema_meta WHERE key='schema_version'";

fn agents() -> WorkspaceId {
    WorkspaceId::parse("agents").unwrap()
}

fn agent_source() -> SourceId {
    SourceId::parse("00000000-0000-4000-8000-000000000044").unwrap()
}

fn approved(feeder: &str) -> Value {
    json!({"source_id": agent_source().as_str(), "kind": "agent", "identity_method": "agent_feeder",
        "agent": {"feeder": feeder}, "approved_label": null, "approved_locator": null})
}

fn scalar(journal: &Journal, sql: &str) -> Cell {
    journal.db.scalar(sql, &[]).unwrap()
}

const TABLES: &str = "SELECT m.name, group_concat('\"' || p.name || '\"') FROM sqlite_master m, pragma_table_info(m.name) p WHERE m.type='table' GROUP BY m.name";
const LATER: &str = "2999-01-01T00:00:00.000000000Z";

fn raw(f: &Fixture) -> Connection {
    let path = f.directory.join("journal.db");
    f.cipher.open(&path, f.key.as_ref(), false).unwrap()
}

/// A copy of the journal main wrote at c252deb4 (contract v1, format 2, synthetic
/// key 0x42..): one committed CANARY observation. Expiry is pinned so it never ages out.
fn format_2() -> (Fixture, Connection) {
    let mut f = Fixture::new();
    f.key = Zeroizing::new([0x42; 32]);
    fs::create_dir(&f.directory).unwrap();
    let frozen = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/journal-format2-passphrase.db"
    );
    fs::copy(frozen, f.directory.join("journal.db")).unwrap();
    File::create(f.directory.join("writer.lock")).unwrap();
    let db = raw(&f);
    for sql in [
        "UPDATE observation_expiry SET expires_at_utc=?1",
        "UPDATE observation_payloads SET expires_at_utc=?1",
        "UPDATE coverage_gaps SET wall_start_utc=?1, wall_end_utc=?1",
    ] {
        db.execute(sql, &[Param::Text(LATER)]).unwrap();
    }
    assert_eq!(db.scalar(VERSION, &[]).unwrap(), Cell::Text("2".into()));
    (f, db)
}

/// Every row of every table over its format-2 columns, with rowids where they exist.
/// Envelopes are compared whole, as reads rebuild them, keys sorted.
fn snapshot(db: &Connection, tables: &[Vec<Cell>]) -> Vec<Vec<Vec<Cell>>> {
    let rows = |table: &[Cell]| {
        let [Cell::Text(name), Cell::Text(columns)] = table else {
            panic!("table shape")
        };
        let columns = columns.replace("\"envelope_json\"", "NULL");
        let select = |rowid| {
            db.query(
                &format!("SELECT {rowid}{columns} FROM \"{name}\" ORDER BY 1"),
                &[],
            )
        };
        let mut rows = select("rowid, ").or_else(|_| select("")).unwrap();
        rows.retain(|row| !row.contains(&Cell::Text("schema_version".into())));
        rows
    };
    let mut all: Vec<_> = tables.iter().map(|table| rows(table)).collect();
    let envelopes = super::stored_envelope::whole(db);
    all.push(
        envelopes
            .into_iter()
            .map(|(id, envelope)| vec![Cell::Text(id), Cell::Text(envelope)])
            .collect(),
    );
    all
}

fn files(directory: &Path) -> BTreeMap<std::ffi::OsString, Vec<u8>> {
    let entries = fs::read_dir(directory).unwrap().map(Result::unwrap);
    entries
        .map(|e| (e.file_name(), fs::read(e.path()).unwrap()))
        .collect()
}

#[test]
fn agent_text_commits_without_os_permission_and_reads_back_as_agent() {
    let f = Fixture::new();
    let mut journal = f.create();
    journal
        .register_source(&agents(), &agent_source(), &approved("git"))
        .unwrap();
    let mut authority = PolicyAuthority::new(ManualClock::new(1));
    authority.activate_policy(AGENT_POLICY).unwrap();
    let mut runtime = CaptureRuntime::with_sink(authority, journal);
    let git = SourceIdentity::Agent {
        feeder: Feeder::Git,
    };
    runtime.adapter_mut().set_resolved(git.clone());
    runtime.gate_mut().verify_session();
    runtime.resume().unwrap();
    let CaptureOutcome::Accepted(id) = runtime.capture(&agent_source(), &git, Want::Text) else {
        panic!("agent text must be admitted without Accessibility");
    };
    assert!(matches!(
        runtime.complete_accepted(&id),
        CaptureOutcome::Submitted(_)
    ));
    let rows = runtime.sink().timeline(&agents(), 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].envelope["source"], approved("git"));
    assert_eq!(
        rows[0].envelope["representations"][0]["extent"],
        "explicit_document"
    );
}

#[test]
fn format_2_journal_migrates_every_row_and_rowid_once() {
    let (f, db) = format_2();
    let source = |id: &str, kind: &str| {
        format!(
            "INSERT INTO sources VALUES('00000000-0000-4000-8000-0000000000{id}','personal','{kind}','{{}}')"
        )
    };
    let gap = format!(
        "INSERT INTO coverage_gaps VALUES('legacy','d1','{LATER}','{LATER}','paused','all')"
    );
    let deleted = "DELETE FROM sources WHERE source_id LIKE '%0011'".to_string();
    for sql in [
        source("99", "native"),
        source("11", "browser"),
        source("55", "editor"),
        deleted,
        gap,
    ] {
        db.execute(&sql, &[]).unwrap();
    }
    let tables = db.query(TABLES, &[]).unwrap();
    let before = snapshot(&db, &tables);
    assert_eq!(before.iter().filter(|rows| rows.is_empty()).count(), 0);
    drop(db);

    let mut j = f.reopen();
    assert_eq!(scalar(&j, VERSION), Cell::Text(CURRENT_FORMAT.into()));
    assert_eq!(snapshot(&j.db, &tables), before);
    let latest = j.latest_source(&workspace()).unwrap().unwrap();
    assert_eq!(latest.as_str(), "00000000-0000-4000-8000-000000000055");
    assert_eq!(j.search(&workspace(), CANARY, 10).unwrap().len(), 1);
    assert_eq!(
        scalar(
            &j,
            "SELECT count(*) FROM coverage_gaps WHERE feeder IS NOT NULL"
        ),
        Cell::Integer(0)
    );
    let fresh = Fixture::new();
    let fresh = fresh.create();
    for table in ["sources", "coverage_gaps"] {
        let shape = format!(
            "SELECT group_concat(name||type||\"notnull\"||pk) FROM pragma_table_info('{table}')"
        );
        assert_eq!(scalar(&j, &shape), scalar(&fresh, &shape));
    }
    assert_eq!(index_catalog(&j.db), index_catalog(&fresh.db));
    assert_eq!(scalar(&j, "PRAGMA foreign_keys"), Cell::Integer(1));
    let orphan = "INSERT INTO sources VALUES('orphan','nowhere','agent','{}')";
    assert!(j.db.execute(orphan, &[]).is_err());
    let gap = |feeder: &str| {
        j.db.execute(&format!("INSERT INTO coverage_gaps VALUES('{feeder}','d1','{LATER}','{LATER}','adapter_unavailable','all','{feeder}')"), &[])
    };
    for feeder in [
        "git",
        "note",
        "window",
        "shell",
        "transcript",
        "codex",
        "cursor",
    ] {
        gap(feeder).unwrap();
    }
    assert!(gap("cron").is_err());
    j.register_source(&agents(), &agent_source(), &approved("note"))
        .unwrap();
    let dump = "SELECT group_concat(sql, ';') FROM sqlite_master";
    let (schema, rows) = (scalar(&j, dump), snapshot(&j.db, &tables));
    drop(j);

    let j = f.reopen();
    assert_eq!(scalar(&j, VERSION), Cell::Text(CURRENT_FORMAT.into()));
    assert_eq!((scalar(&j, dump), snapshot(&j.db, &tables)), (schema, rows));
}

#[test]
fn sql_format_stamps_match_current_format() {
    // New stores and the last schema step both land on CURRENT_FORMAT.
    let stamp =
        format!("UPDATE schema_meta SET value='{CURRENT_FORMAT}' WHERE key='schema_version';");
    for sql in [EXTENSION, MIGRATE_6_SWAP] {
        assert_eq!(sql.matches("key='schema_version'").count(), 1);
        assert!(sql.contains(&stamp));
    }
    assert!(MIGRATE_5.contains("UPDATE schema_meta SET value='5' WHERE key='schema_version';"));
    assert!(MIGRATE_4.contains("UPDATE schema_meta SET value='4' WHERE key='schema_version';"));
    assert!(MIGRATE_5.contains("UPDATE schema_meta SET value='5' WHERE key='schema_version';"));
}

#[test]
fn failed_migration_rolls_back_and_unknown_versions_fail_closed() {
    let (f, db) = format_2();
    db.execute("PRAGMA foreign_keys=OFF", &[]).unwrap();
    db.execute(
        "INSERT INTO sources VALUES('orphan','nowhere','native','{}')",
        &[],
    )
    .unwrap();
    db.execute("PRAGMA foreign_keys=ON", &[]).unwrap();
    let tables = db.query(TABLES, &[]).unwrap();
    let before = snapshot(&db, &tables);
    // The rebuild copies the orphan; only foreign_key_check refuses it.
    assert_eq!(migrate_3(&db), Err("journal_migration_failed".into()));
    assert_eq!(
        db.scalar("PRAGMA foreign_keys", &[]).unwrap(),
        Cell::Integer(1)
    );
    assert_eq!(db.scalar(VERSION, &[]).unwrap(), Cell::Text("2".into()));
    assert_eq!(snapshot(&db, &tables), before);
    drop(db);
    let opened = Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false);
    assert!(matches!(opened, Err(e) if e == "journal_migration_failed"));
    assert_eq!(snapshot(&raw(&f), &tables), before);

    let (f, db) = format_2();
    db.execute("DROP TABLE journal_maintenance", &[]).unwrap();
    drop(db);
    let mut stores = vec![(f, "contract-only")];
    for version in ["1", "7", "02", ""] {
        let f = Fixture::new();
        let update = format!("UPDATE schema_meta SET value='{version}' WHERE key='schema_version'");
        f.create().db.execute(&update, &[]).unwrap();
        stores.push((f, version));
    }
    for (f, version) in &stores {
        let before = files(&f.directory);
        let opened = Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false);
        assert!(opened.is_err(), "{version}");
        assert!(before == files(&f.directory), "{version}");
    }
}

/// BRA-187: the read commands read a format-2 journal at its stored format and key form,
/// gaps included (no feeder), and write nothing: no upgrade, no rekey, no -wal or -shm.
#[test]
fn format_2_journal_reads_read_only() {
    let (f, db) = format_2();
    let gap = "INSERT INTO coverage_gaps VALUES('gap','d1',?1,?1,'paused','all')";
    db.execute(gap, &[Param::Text(LATER)]).unwrap();
    drop(db);
    let before = files(&f.directory);
    let clock = Box::new(ManualClock::new(1_791_446_400_000_000_000)); // 2026-10-08
    let journal = Journal::open_read(&f.directory, f.key.as_ref(), clock).unwrap();
    let gaps = journal.gaps().unwrap();
    assert!(!gaps.is_empty() && gaps.iter().all(|gap| gap.feeder.is_none()));
    let mut records = 0;
    for workspace in journal.workspaces().unwrap() {
        let workspace = WorkspaceId::parse(&workspace).unwrap();
        records += journal.timeline(&workspace, 10).unwrap().len();
    }
    assert_eq!(records, 1);
    drop(journal);
    assert!(files(&f.directory) == before);
    assert_eq!(
        raw(&f).scalar(VERSION, &[]).unwrap(),
        Cell::Text("2".into())
    );
}

/// Every index: table, name, unique, partial, then each column as `name:desc` in seqno order.
fn index_catalog(db: &Connection) -> Vec<String> {
    let tables = db
        .query(
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            &[],
        )
        .unwrap();
    let mut lines = Vec::new();
    for table in tables {
        let Cell::Text(table) = &table[0] else {
            panic!("table name")
        };
        let quoted = table.replace('"', "\"\"");
        let indexes = db
            .query(&format!("PRAGMA index_list(\"{quoted}\")"), &[])
            .unwrap();
        for index in indexes {
            let Cell::Text(name) = &index[1] else {
                panic!("index name")
            };
            let unique = integer(index[2].clone()).unwrap();
            let partial = integer(index[4].clone()).unwrap();
            let quoted_index = name.replace('"', "\"\"");
            let columns = db
                .query(&format!("PRAGMA index_xinfo(\"{quoted_index}\")"), &[])
                .unwrap();
            let columns: Vec<_> = columns
                .iter()
                .map(|column| {
                    let name = match &column[2] {
                        Cell::Text(name) => name.as_str(),
                        Cell::Null => "rowid",
                        _ => panic!("column name"),
                    };
                    let desc = integer(column[3].clone()).unwrap();
                    format!("{name}:{desc}")
                })
                .collect();
            lines.push(format!(
                "{table}|{name}|unique={unique}|partial={partial}|{}",
                columns.join(",")
            ));
        }
    }
    lines.sort();
    lines
}

fn flat(sql: &[String]) -> Vec<String> {
    sql.iter()
        .map(|statement| {
            statement
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .replace("CREATE TABLE \"", "CREATE TABLE ")
                .replace("\" (", " (")
        })
        .collect()
}

fn schema_sql(db: &Connection) -> Vec<String> {
    db.query(
        "SELECT sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY type, name",
        &[],
    )
    .unwrap()
    .into_iter()
    .map(|row| text(&row[0]).unwrap().to_owned())
    .collect()
}

fn has_index(db: &Connection, name: &str) -> bool {
    db.scalar(
        "SELECT count(*) FROM sqlite_master WHERE name=?1",
        &[Param::Text(name)],
    )
    .unwrap()
        == Cell::Integer(1)
}

fn locator_mismatches(db: &Connection) -> i64 {
    integer(
        db.scalar(
            "SELECT count(*) FROM observations WHERE locator IS NOT json_extract(envelope_json,'$.item.locator')",
            &[],
        )
        .unwrap(),
    )
    .unwrap()
}

fn recent_rows(j: &Journal) -> Vec<String> {
    j.timeline(&workspace(), 10)
        .unwrap()
        .into_iter()
        .map(|row| {
            format!(
                "{} {}",
                row.envelope["device_sequence"].as_str().unwrap(),
                row.envelope["time"]["wall_start"].as_str().unwrap()
            )
        })
        .collect()
}

/// Drop format 6/5/4 additions so the next open is a real 3 -> 4 -> 5 -> 6 migration.
fn strip_to_format_3(j: &Journal) {
    super::stored_envelope::to_format_5(&j.db);
    j.db.execute("DROP TABLE embedding", &[]).unwrap();
    j.db.execute("DROP INDEX observations_by_workspace_sequence", &[])
        .unwrap();
    j.db.execute("DROP INDEX observations_by_source_locator", &[])
        .unwrap();
    j.db.execute("ALTER TABLE observations DROP COLUMN locator", &[])
        .unwrap();
    j.db.execute(
        "UPDATE schema_meta SET value='3' WHERE key='schema_version'",
        &[],
    )
    .unwrap();
}

#[test]
fn a_fresh_store_is_format_6() {
    let j = Fixture::new().create();
    assert_eq!(scalar(&j, VERSION), Cell::Text("6".into()));
    assert_eq!(CURRENT_FORMAT, "6");
    for table in [
        "embedding",
        "sessions",
        "session_links",
        "session_frames",
        "appshot_meta",
    ] {
        assert_eq!(
            scalar(
                &j,
                &format!("SELECT count(*) FROM sqlite_master WHERE name='{table}'")
            ),
            Cell::Integer(1),
            "{table}"
        );
    }
    assert!(has_index(&j.db, "observations_by_workspace_sequence"));
    assert!(has_index(&j.db, "observations_by_source_locator"));
    assert!(has_index(&j.db, "observations_by_expiry"));
    let cols =
        j.db.query(
            "SELECT name FROM pragma_table_info('observations') ORDER BY cid DESC LIMIT 1",
            &[],
        )
        .unwrap();
    assert_eq!(text(&cols[0][0]).unwrap(), "expires_at_utc");
}

#[test]
fn format_3_round_trip_keeps_recent_and_status_and_backfills_locators() {
    let f = Fixture::new();
    let mut j = f.create();
    let first = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &first);
    let source = first.source.clone();
    commit(&mut j, first);
    for (date, locator) in [
        (DATE, Some("fatfish")),
        (DATE, Some("fatfish")),
        ("2026-09-14T08:00:00Z", Some("other")),
    ] {
        let mut s = submitted(&j, CANARY, "personal", date, false);
        if let Some(locator) = locator {
            s.metadata["item"] = json!({"ref": "abc", "locator": locator});
        }
        commit(&mut j, s);
    }
    assert_eq!(locator_mismatches(&j.db), 0);
    assert_eq!(
        integer(scalar(
            &j,
            "SELECT count(*) FROM observations WHERE locator='fatfish'"
        ))
        .unwrap(),
        2
    );
    assert_eq!(
        integer(scalar(
            &j,
            "SELECT count(*) FROM observations WHERE locator IS NULL"
        ))
        .unwrap(),
        1
    );
    let recent = recent_rows(&j);
    let status = j.activity(&workspace(), &source).unwrap();
    assert_eq!(status.1, 2);
    // BRA-241: among equal wall times, higher device_sequence wins; the Sep 14 row is last.
    assert_eq!(recent[0], "3 2026-09-15T08:00:00.000000000Z");
    assert_eq!(recent[3], "4 2026-09-14T08:00:00Z");
    strip_to_format_3(&j);
    assert_eq!(scalar(&j, VERSION), Cell::Text("3".into()));
    assert!(!has_index(&j.db, "observations_by_workspace_sequence"));
    assert_eq!(j.activity(&workspace(), &source).unwrap(), status);
    assert_eq!(recent_rows(&j), recent);
    drop(j);

    let j = f.reopen();
    assert_eq!(scalar(&j, VERSION), Cell::Text("6".into()));
    assert_eq!(locator_mismatches(&j.db), 0);
    assert!(has_index(&j.db, "observations_by_workspace_sequence"));
    assert!(has_index(&j.db, "observations_by_source_locator"));
    let fresh = Fixture::new().create();
    assert_eq!(index_catalog(&j.db), index_catalog(&fresh.db));
    // ALTER TABLE stores `locator` on the column's line. A fresh CREATE
    // breaks that line. The statements are the same once whitespace is gone.
    assert_eq!(flat(&schema_sql(&j.db)), flat(&schema_sql(&fresh.db)));
    assert_eq!(j.activity(&workspace(), &source).unwrap(), status);
    assert_eq!(recent_rows(&j), recent);
}

#[test]
fn failed_format_4_migration_rolls_back_to_format_3() {
    let (f, db) = format_2();
    assert_eq!(migrate_3(&db), Ok(()));
    db.execute("PRAGMA foreign_keys=OFF", &[]).unwrap();
    db.execute(
        "INSERT INTO sources VALUES('orphan','nowhere','native','{}')",
        &[],
    )
    .unwrap();
    db.execute("PRAGMA foreign_keys=ON", &[]).unwrap();
    let tables = db.query(TABLES, &[]).unwrap();
    let before = snapshot(&db, &tables);
    assert_eq!(migrate_4(&db), Err("journal_migration_failed".into()));
    assert_eq!(
        db.scalar("PRAGMA foreign_keys", &[]).unwrap(),
        Cell::Integer(1)
    );
    assert_eq!(db.scalar(VERSION, &[]).unwrap(), Cell::Text("3".into()));
    assert!(!has_index(&db, "observations_by_workspace_sequence"));
    assert_eq!(snapshot(&db, &tables), before);
    drop(db);

    let opened = Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false);
    assert!(matches!(opened, Err(e) if e == "journal_migration_failed"));
    let db = raw(&f);
    assert_eq!(db.scalar(VERSION, &[]).unwrap(), Cell::Text("3".into()));
    assert_eq!(snapshot(&db, &tables), before);
    db.execute("DELETE FROM sources WHERE source_id='orphan'", &[])
        .unwrap();
    drop(db);
    let j = Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false).unwrap();
    assert_eq!(scalar(&j, VERSION), Cell::Text("6".into()));
    assert!(has_index(&j.db, "observations_by_workspace_sequence"));
    assert_eq!(locator_mismatches(&j.db), 0);
}
