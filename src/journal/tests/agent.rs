use super::*;
use crate::engine::Item;
use crate::ids::Feeder;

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

fn files(directory: &Path) -> BTreeMap<std::ffi::OsString, Vec<u8>> {
    let entries = fs::read_dir(directory).unwrap().map(Result::unwrap);
    entries
        .map(|e| (e.file_name(), fs::read(e.path()).unwrap()))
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

#[test]
fn agent_text_commits_without_os_permission_and_reads_back_as_agent() {
    let f = Fixture::new();
    let mut journal = f.create();
    journal
        .register_source(&agents(), &agent_source(), &approved("git"))
        .unwrap();
    let id = SubmissionId::parse(&random_id().unwrap()).unwrap();
    let now = journal.wall_now_ns();
    let submission = journal
        .agent_text_submission(
            &agents(),
            &agent_source(),
            Feeder::Git,
            id,
            "synthetic",
            &Item::default(),
            now,
            now + 1,
            1,
            2,
        )
        .unwrap();
    commit(&mut journal, submission);
    let rows = journal.timeline(&agents(), 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].envelope["source"], approved("git"));
    assert_eq!(
        rows[0].envelope["representations"][0]["extent"],
        "explicit_document"
    );
}

#[test]
fn unknown_or_unsupported_versions_fail_closed() {
    let mut stores = Vec::new();
    let f = Fixture::new();
    f.create()
        .db
        .execute("DROP TABLE journal_maintenance", &[])
        .unwrap();
    stores.push((f, "missing-maintenance"));
    for version in ["1", "2", "3", "4", "5", "7", "06", ""] {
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
        "journal_maintenance",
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
    assert_eq!(
        scalar(
            &j,
            "SELECT count(*) FROM sqlite_master WHERE name='observation_expiry'"
        ),
        Cell::Integer(0),
        "observation_expiry is dropped in Format 6"
    );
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
    // Every feeder (including window) is accepted by coverage_gaps.feeder CHECK.
    for feeder in [
        "git",
        "note",
        "window",
        "shell",
        "transcript",
        "codex",
        "cursor",
    ] {
        j.db.execute(
            &format!(
                "INSERT INTO coverage_gaps VALUES('{feeder}','d1','2099-01-01T00:00:00.000000000Z','2099-01-01T00:00:00.000000000Z','adapter_unavailable','all','{feeder}')"
            ),
            &[],
        )
        .unwrap();
    }
    assert!(
        j.db.execute(
            "INSERT INTO coverage_gaps VALUES('bad','d1','2099-01-01T00:00:00.000000000Z','2099-01-01T00:00:00.000000000Z','adapter_unavailable','all','cron')",
            &[],
        )
        .is_err()
    );
}
