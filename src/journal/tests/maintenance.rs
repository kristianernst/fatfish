use super::*;

#[test]
fn reopen_retries_committed_cleanup_without_new_expiry() {
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    let submission = submitted(&journal, CANARY, "personal", DATE, false);
    register(&mut journal, &submission);
    commit(&mut journal, submission);
    assert!(!journal.inspect(&workspace()).unwrap().cleanup_pending);
    journal.checkpoint().unwrap();
    let reader = fixture
        .cipher
        .open(
            &fixture.directory.join("journal.db"),
            fixture.key.as_ref(),
            true,
        )
        .unwrap();
    reader.execute("BEGIN", &[]).unwrap();
    reader
        .query("SELECT observation_id FROM observations", &[])
        .unwrap();
    assert_eq!(journal.forget(&Forget::All, || Ok(())).unwrap(), 1);
    assert!(journal.inspect(&workspace()).unwrap().cleanup_pending);
    drop(journal);

    // A still-pinned reader keeps cleanup pending without hiding the control surface.
    let journal = fixture.reopen();
    assert!(journal.inspect(&workspace()).unwrap().cleanup_pending);
    assert_eq!(count(&journal, "observations"), 0);
    reader.execute("ROLLBACK", &[]).unwrap();
    drop(reader);
    drop(journal);

    // Logical deletion is already complete, so the persisted marker must trigger retry.
    let journal = fixture.reopen();
    assert!(!journal.inspect(&workspace()).unwrap().cleanup_pending);
    assert!(journal.search(&workspace(), CANARY, 10).unwrap().is_empty());
    assert!(
        fs::metadata(fixture.directory.join("journal.db-wal"))
            .map_or(true, |m| m.len() < 16 * 1024)
    );
}

fn scoped_submissions(journal: &Journal) -> Vec<JournalSubmission> {
    [
        ("personal", DATE, "00000000-0000-4000-8000-000000000001"),
        (
            "personal",
            "2026-09-16T08:00:00Z",
            "00000000-0000-4000-8000-000000000001",
        ),
        ("personal", DATE, "00000000-0000-4000-8000-000000000002"),
        ("work", DATE, "00000000-0000-4000-8000-000000000003"),
        (
            "personal",
            "2026-09-15T09:00:00Z",
            "00000000-0000-4000-8000-000000000001",
        ),
        (
            "personal",
            "2026-09-15T09:30:00Z",
            "00000000-0000-4000-8000-000000000001",
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (workspace, date, source))| {
        let mut submission = submitted(journal, CANARY, workspace, date, false);
        submission.source = SourceId::parse(source).unwrap();
        submission.metadata["source"]["source_id"] = json!(source);
        if index == 5 {
            submission.wall_end_utc = "2026-09-15T07:30:00Z".into();
            submission.metadata["time"]["wall_end"] = json!(submission.wall_end_utc);
            submission.metadata["representations"][0]["time"]["wall_end"] =
                json!(submission.wall_end_utc);
        }
        submission
    })
    .collect()
}

#[test]
fn forget_cancels_only_the_same_scope_as_committed_history() {
    for (scope, selected) in [
        (
            Forget::Period {
                workspace: workspace(),
                start_utc: "2026-09-15T10:00:00+02:00".into(),
                end_utc: "2026-09-15T11:00:00+02:00".into(),
            },
            [true, false, true, false, false, true],
        ),
        (
            Forget::Source {
                workspace: workspace(),
                source: SourceId::parse("00000000-0000-4000-8000-000000000001").unwrap(),
            },
            [true, true, false, false, true, true],
        ),
        (
            Forget::Workspace(workspace()),
            [true, true, true, false, true, true],
        ),
        (Forget::All, [true; 6]),
    ] {
        for fail_delete in [false, true] {
            let fixture = Fixture::new();
            let mut journal = fixture.create();
            let seeds = scoped_submissions(&journal);
            for submission in &seeds {
                register(&mut journal, submission);
            }
            for submission in seeds {
                commit(&mut journal, submission);
            }
            let mut ids = Vec::new();
            for submission in scoped_submissions(&journal) {
                ids.push(submission.id.clone());
                assert!(matches!(
                    journal.accept(submission, &allow),
                    Acceptance::Accepted(_)
                ));
            }
            let selected_count = selected.iter().filter(|selected| **selected).count() as u64;
            assert_eq!(journal.preview_forget(&scope).unwrap(), selected_count);
            if fail_delete {
                journal.db.execute("CREATE TRIGGER forget_fault BEFORE DELETE ON observations BEGIN SELECT RAISE(ABORT,'synthetic_forget_failure'); END", &[]).unwrap();
            }
            let invalidated = Counter::new(false);
            let result = journal.forget(&scope, || {
                invalidated.set(true);
                Ok(())
            });
            assert!(invalidated.get());
            if fail_delete {
                assert!(result.is_err());
            } else {
                assert_eq!(result.unwrap(), selected_count);
            }
            for (id, selected) in ids.iter().zip(selected) {
                let outcome = journal.commit_accepted(id, &allow).unwrap();
                if selected {
                    assert_eq!(outcome, Outcome::RevokedInFlight(GapReason::SourceChanged));
                } else {
                    assert!(matches!(outcome, Outcome::Committed { .. }));
                }
                assert!(journal.commit_accepted(id, &allow).is_none());
            }
            assert_eq!(
                count(&journal, "observations"),
                (if fail_delete { 6 } else { 6 - selected_count }) as i64
                    + (6 - selected_count) as i64
            );
        }
    }
}

#[test]
fn sqlite_full_rolls_back_and_leaves_control_and_deletion_available() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    commit(&mut j, s);
    let pages = integer(j.db.scalar("PRAGMA page_count", &[]).unwrap()).unwrap();
    j.db.execute(&format!("PRAGMA max_page_count={}", pages + 1), &[])
        .unwrap();
    let s = submitted(&j, &"boundword ".repeat(20_000), "personal", DATE, false);
    let id = s.id.clone();
    assert!(matches!(j.accept(s, &allow), Acceptance::Accepted(_)));
    assert_eq!(j.commit_accepted(&id, &allow), Some(Outcome::WriteFailed));
    assert_eq!(count(&j, "observations"), 1);
    assert_eq!(count(&j, "payloads"), 1);
    assert_eq!(j.in_flight_bytes(), 0);
    assert_eq!(j.forget(&Forget::All, || Ok(())).unwrap(), 1);
}
#[test]
fn startup_expiry_failure_keeps_recovery_and_forget_available() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    commit(&mut j, s);
    j.db.execute(
        "UPDATE observation_payloads SET expires_at_utc='2026-09-14T00:00:00.000000000Z'",
        &[],
    )
    .unwrap();
    j.db.execute(
        "CREATE TRIGGER expiry_fault BEFORE DELETE ON observation_payloads BEGIN SELECT RAISE(ABORT,'synthetic_expiry_failure'); END",
        &[],
    ).unwrap();
    drop(j);

    let mut j = f.reopen();
    assert_eq!(j.write_failed_count(), 1);
    assert!(j.inspect(&workspace()).unwrap().cleanup_pending);
    assert_eq!(count(&j, "payloads"), 1);
    assert!(j.search(&workspace(), CANARY, 10).unwrap().is_empty());
    assert!(j.timeline(&workspace(), 10).unwrap()[0].text.is_none());
    let s = submitted(&j, CANARY, "personal", DATE, false);
    assert_eq!(
        j.accept(s, &allow),
        Acceptance::Terminal(Outcome::WriteFailed)
    );
    assert!(j.expire(&j.now()).is_err());

    j.db.execute("DROP TRIGGER expiry_fault", &[]).unwrap();
    assert_eq!(j.forget(&Forget::All, || Ok(())).unwrap(), 1);
    assert_eq!(count(&j, "payloads"), 0);
    assert!(j.inspect(&workspace()).unwrap().cleanup_pending);
    j.expire(&j.now()).unwrap();
    assert!(!j.inspect(&workspace()).unwrap().cleanup_pending);
    let s = submitted(&j, CANARY, "personal", DATE, false);
    assert_eq!(commit(&mut j, s).1, 2);
}

fn eqp_details(journal: &Journal, sql: &str, params: &[Param<'_>]) -> Vec<String> {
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

#[test]
fn evict_statements_use_covering_indexes_and_keyed_deletes() {
    use super::super::evict::{
        DELETE_ORPHAN_EMBEDDINGS_SQL, DELETE_ORPHAN_FTS_SQL, DELETE_ORPHAN_PAYLOADS_SQL,
        EXPIRED_IDS_SQL, ORPHAN_PAYLOADS_SQL, RING_ROWS_SQL, RING_SIZE_SQL,
    };

    let f = Fixture::new();
    let j = f.create();

    let ring_size = eqp_details(&j, RING_SIZE_SQL, &[Param::Text(DATE)]);
    assert!(
        ring_size
            .iter()
            .any(|d| d.contains("COVERING INDEX payload_refs_by_payload")),
        "RING_SIZE_SQL must drive from payload_refs_by_payload: {ring_size:?}"
    );
    assert!(
        ring_size
            .iter()
            .any(|d| d.contains("SEARCH p USING INDEX") && d.contains("payload_id=?")),
        "RING_SIZE_SQL must look up payloads by primary key: {ring_size:?}"
    );
    assert!(
        ring_size
            .iter()
            .all(|d| !d.contains("SCAN p") && !d.contains("SCAN payloads")),
        "RING_SIZE_SQL must not scan payloads: {ring_size:?}"
    );

    let ring_rows = eqp_details(
        &j,
        RING_ROWS_SQL,
        &[
            Param::Text(DATE),
            Param::Text(""),
            Param::Integer(0),
            Param::Text(""),
        ],
    );
    assert!(
        ring_rows
            .iter()
            .any(|d| d.contains("SEARCH p USING") && d.contains("payload_id=?")),
        "RING_ROWS_SQL must key-lookup payloads: {ring_rows:?}"
    );
    assert!(
        ring_rows
            .iter()
            .any(|d| d.contains("SEARCH o USING") && d.contains("observation_id=?")),
        "RING_ROWS_SQL must key-lookup observations: {ring_rows:?}"
    );
    assert!(
        ring_rows
            .iter()
            .all(|d| !d.contains("SCAN p") && !d.contains("SCAN o")),
        "RING_ROWS_SQL must drive from observation_payloads: {ring_rows:?}"
    );

    let expired_ids = eqp_details(&j, EXPIRED_IDS_SQL, &[Param::Text(DATE), Param::Text("")]);
    assert!(
        expired_ids
            .iter()
            .any(|d| d.contains("payload_refs_by_expiry")),
        "EXPIRED_IDS_SQL must use payload_refs_by_expiry: {expired_ids:?}"
    );
    assert!(
        expired_ids
            .iter()
            .any(|d| d.contains("observations_by_expiry")),
        "EXPIRED_IDS_SQL must use observations_by_expiry: {expired_ids:?}"
    );

    let orphans = eqp_details(&j, ORPHAN_PAYLOADS_SQL, &[]);
    assert!(
        orphans
            .iter()
            .any(|d| d.contains("SCAN p USING COVERING INDEX")),
        "ORPHAN_PAYLOADS_SQL must scan payloads via covering index: {orphans:?}"
    );
    assert!(
        orphans
            .iter()
            .any(|d| d.contains("SEARCH r USING COVERING INDEX payload_refs_by_payload")),
        "ORPHAN_PAYLOADS_SQL must probe payload_refs_by_payload covering index: {orphans:?}"
    );

    let del_emb = eqp_details(
        &j,
        DELETE_ORPHAN_EMBEDDINGS_SQL,
        &[Param::Text("personal"), Param::Text("[\"p1\",\"p2\"]")],
    );
    assert!(
        del_emb
            .iter()
            .any(|d| d.contains("SEARCH embedding USING PRIMARY KEY")
                && d.contains("workspace_id=?")
                && d.contains("payload_id=?")),
        "DELETE_ORPHAN_EMBEDDINGS_SQL must delete by (workspace_id, payload_id) PK: {del_emb:?}"
    );

    let del_fts = eqp_details(&j, DELETE_ORPHAN_FTS_SQL, &[Param::Text("[\"p1\"]")]);
    assert!(
        del_fts.iter().any(|d| d.contains("LIST SUBQUERY")),
        "DELETE_ORPHAN_FTS_SQL must materialize json_each once: {del_fts:?}"
    );

    let del_pay = eqp_details(
        &j,
        DELETE_ORPHAN_PAYLOADS_SQL,
        &[Param::Text("[\"p1\",\"p2\"]")],
    );
    assert!(
        del_pay
            .iter()
            .any(|d| { d.contains("SEARCH payloads USING") && d.contains("(payload_id=?)") }),
        "DELETE_ORPHAN_PAYLOADS_SQL must delete payloads by primary key: {del_pay:?}"
    );
}

#[test]
fn expire_pages_past_1000_expired_observations_with_views_and_cleans_orphans() {
    let f = Fixture::new();
    let views = crate::storage::host::TempDir(
        f.directory
            .parent()
            .unwrap()
            .join(format!("fatfish-views-{}", random_id().unwrap())),
    );
    fs::create_dir_all(&views.0).unwrap();

    let mut j = f.create();
    j.set_views_dir(Some(views.0.clone()));
    let first = submitted(&j, "expirepage0", "personal", DATE, false);
    register(&mut j, &first);
    j.begin_batch(8 * 1024 * 1024).unwrap();
    let mut ids = Vec::with_capacity(1001);
    ids.push(commit(&mut j, first).0);
    for i in 1..1001usize {
        let s = submitted(&j, &format!("expirepage{i}"), "personal", DATE, false);
        let (obs_id, _) = commit(&mut j, s);
        ids.push(obs_id);
    }
    j.commit_batch().unwrap();
    assert_eq!(count(&j, "observations"), 1001);
    assert_eq!(count(&j, "payloads"), 1001);
    assert_eq!(count(&j, "text_search"), 1001);

    // Attach embeddings across the 1000-row orphan page boundary.
    let first_pid = text(
        &j.db
            .scalar(
                "SELECT payload_id FROM observation_payloads WHERE observation_id=?1",
                &[Param::Text(&ids[0])],
            )
            .unwrap(),
    )
    .unwrap()
    .to_owned();
    let last_pid = text(
        &j.db
            .scalar(
                "SELECT payload_id FROM observation_payloads WHERE observation_id=?1",
                &[Param::Text(&ids[1000])],
            )
            .unwrap(),
    )
    .unwrap()
    .to_owned();
    let vec = super::super::hybrid::fake_vec("expirepage");
    assert!(j.insert_if_live(&first_pid, MODEL_ID, &vec).unwrap());
    assert!(j.insert_if_live(&last_pid, MODEL_ID, &vec).unwrap());
    assert_eq!(count(&j, "embedding"), 2);

    // Materialize synthetic view files for observations on both sides of the 1000-row boundary.
    let mut sorted_ids = ids.clone();
    sorted_ids.sort();
    let checked = [&sorted_ids[0], &sorted_ids[999], &sorted_ids[1000]];
    for id in checked {
        fs::write(views.0.join(format!("{id}.webp")), b"synthetic-view").unwrap();
    }

    j.expire("2026-11-01T00:00:00.000000000Z").unwrap();
    assert_eq!(count(&j, "observations"), 0);
    assert_eq!(count(&j, "observation_payloads"), 0);
    assert_eq!(count(&j, "payloads"), 0);
    assert_eq!(count(&j, "text_search"), 0);
    assert_eq!(count(&j, "embedding"), 0);
    for id in checked {
        assert!(
            !views.0.join(format!("{id}.webp")).exists(),
            "view file for expired observation {id} was not unlinked"
        );
    }

    // A following commit succeeds cleanly (maintenance_failed is false).
    let fresh = submitted(
        &j,
        "after-large-expiry",
        "personal",
        "2026-11-01T00:00:00.000000000Z",
        false,
    );
    commit(&mut j, fresh);
    assert_eq!(count(&j, "observations"), 1);
}
