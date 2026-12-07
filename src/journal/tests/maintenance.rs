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
    let mut journal = fixture.reopen();
    assert!(journal.inspect(&workspace()).unwrap().cleanup_pending);
    assert_eq!(count(&journal, "observations"), 0);
    journal.persist_pause(PolicyEpoch::ZERO).unwrap();
    reader.execute("ROLLBACK", &[]).unwrap();
    drop(reader);
    drop(journal);

    // Logical deletion is already complete, so the persisted marker must trigger retry.
    let journal = fixture.reopen();
    assert!(journal.is_paused());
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
    j.persist_pause(PolicyEpoch::ZERO).unwrap();
    assert_eq!(j.forget(&Forget::All, || Ok(())).unwrap(), 1);
}
#[test]
fn startup_expiry_failure_keeps_paused_recovery_and_forget_available() {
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
    assert!(j.is_paused());
    assert_eq!(j.write_failed_count(), 1);
    assert!(j.inspect(&workspace()).unwrap().cleanup_pending);
    assert_eq!(count(&j, "payloads"), 1);
    assert!(j.search(&workspace(), CANARY, 10).unwrap().is_empty());
    assert!(j.timeline(&workspace(), 10).unwrap()[0].text.is_none());
    let s = submitted(&j, CANARY, "personal", DATE, false);
    assert_eq!(
        j.accept(s, &allow),
        Acceptance::Terminal(Outcome::RejectedBeforeAccept(GapReason::Paused))
    );
    assert_eq!(j.persist_resume(), Err(GapReason::StorageBlocked));
    assert!(j.is_paused());
    j.persist_pause(PolicyEpoch::ZERO).unwrap();

    j.db.execute("DROP TRIGGER expiry_fault", &[]).unwrap();
    assert_eq!(j.forget(&Forget::All, || Ok(())).unwrap(), 1);
    assert_eq!(count(&j, "payloads"), 0);
    assert!(j.inspect(&workspace()).unwrap().cleanup_pending);
    j.persist_resume().unwrap();
    assert!(!j.is_paused());
    assert!(!j.inspect(&workspace()).unwrap().cleanup_pending);
    let s = submitted(&j, CANARY, "personal", DATE, false);
    assert_eq!(commit(&mut j, s).1, 2);
}
