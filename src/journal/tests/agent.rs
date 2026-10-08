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

/// An empty journal rebuilt as format 2: contract v1 plus maintenance at '2', as on main before v2.
fn format_2(f: &Fixture) -> Journal {
    let j = f.create();
    let v1 = SCHEMA
        .replace("('schema_version', '2')", "('schema_version', '1')")
        .replace(",'agent'", "")
        .replace(",\n  -- Allowlisted agent feeder id; NULL for native and pre-v2 gaps.\n  feeder TEXT CHECK(feeder IN ('git','note'))", "");
    assert!(!v1.contains("agent") && !v1.contains("feeder"));
    transaction(&j.db, || {
        for table in "text_search observation_expiry journal_maintenance observation_payloads observations payloads coverage_gaps control_state sources workspaces schema_meta".split(' ') {
            j.db.execute(&format!("DROP TABLE {table}"), &[])?;
        }
        execute_script(&j.db, &v1)?;
        execute_script(&j.db, &EXTENSION.replace("value='3'", "value='2'"))?;
        let owner = Param::Text(&j.owner_principal_id);
        j.db.execute("INSERT INTO schema_meta VALUES('owner_principal_id', ?1)", &[owner])
    })
    .unwrap();
    assert_eq!(scalar(&j, VERSION), Cell::Text("2".into()));
    j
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
fn format_2_journal_migrates_once_and_stays_readable() {
    let f = Fixture::new();
    let mut j = format_2(&f);
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    let (observation, _) = commit(&mut j, s);
    let legacy =
        format!("INSERT INTO coverage_gaps VALUES('legacy','d1','{DATE}','{DATE}','paused','all')");
    j.db.execute(&legacy, &[]).unwrap();
    let latest = j.latest_source(&workspace()).unwrap();
    drop(j);

    let mut j = f.reopen();
    assert_eq!(scalar(&j, VERSION), Cell::Text("3".into()));
    let rows = j.timeline(&workspace(), 10).unwrap();
    assert_eq!(rows[0].envelope["observation_id"], observation);
    assert_eq!(j.search(&workspace(), CANARY, 10).unwrap().len(), 1);
    assert_eq!(j.latest_source(&workspace()).unwrap(), latest);
    assert_eq!(scalar(&j, "SELECT feeder FROM coverage_gaps"), Cell::Null);
    let fresh = Fixture::new();
    let fresh = fresh.create();
    for table in ["sources", "coverage_gaps"] {
        let shape = format!(
            "SELECT group_concat(name||type||\"notnull\"||pk) FROM pragma_table_info('{table}')"
        );
        assert_eq!(scalar(&j, &shape), scalar(&fresh, &shape));
    }
    assert_eq!(scalar(&j, "PRAGMA foreign_keys"), Cell::Integer(1));
    let orphan = "INSERT INTO sources VALUES('orphan','nowhere','agent','{}')";
    assert!(j.db.execute(orphan, &[]).is_err());
    let gap = |feeder: &str| {
        j.db.execute(&format!("INSERT INTO coverage_gaps VALUES('{feeder}','d1','{DATE}','{DATE}','adapter_unavailable','all','{feeder}')"), &[])
    };
    gap("git").unwrap();
    assert!(gap("shell").is_err());
    j.register_source(&agents(), &agent_source(), &approved("note"))
        .unwrap();
    let dump = "SELECT group_concat(sql, ';') FROM sqlite_master";
    let schema = scalar(&j, dump);
    drop(j);

    let j = f.reopen();
    assert_eq!(scalar(&j, VERSION), Cell::Text("3".into()));
    assert_eq!(scalar(&j, dump), schema);
    assert_eq!((count(&j, "observations"), count(&j, "sources")), (1, 2));
    assert_eq!(count(&j, "coverage_gaps"), 2);
}

#[test]
fn failed_migration_rolls_back_and_unknown_versions_fail_closed() {
    let f = Fixture::new();
    let j = format_2(&f);
    j.db.execute("CREATE TABLE sources_v3(id INTEGER) STRICT", &[])
        .unwrap();
    drop(j);
    assert!(Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false).is_err());
    let db = f.directory.join("journal.db");
    let db = f.cipher.open(&db, f.key.as_ref(), false).unwrap();
    assert_eq!(db.scalar(VERSION, &[]).unwrap(), Cell::Text("2".into()));
    db.execute("DROP TABLE sources_v3", &[]).unwrap();
    drop(db);
    assert_eq!(scalar(&f.reopen(), VERSION), Cell::Text("3".into()));

    let f = Fixture::new();
    let j = format_2(&f);
    j.db.execute("DROP TABLE journal_maintenance", &[]).unwrap();
    drop(j);
    let mut stores = vec![(f, "contract-only")];
    for version in ["1", "4", "02", ""] {
        let f = Fixture::new();
        let update = format!("UPDATE schema_meta SET value='{version}' WHERE key='schema_version'");
        f.create().db.execute(&update, &[]).unwrap();
        stores.push((f, version));
    }
    for (f, version) in &stores {
        let before = fs::read(f.directory.join("journal.db")).unwrap();
        let opened = Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false);
        assert!(opened.is_err(), "{version}");
        assert!(before == fs::read(f.directory.join("journal.db")).unwrap());
    }
}
