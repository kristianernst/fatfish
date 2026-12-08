use super::*;

const DENIED: &str = "denied-gap-pressure-canary";

fn reject(journal: &mut Journal) {
    let mut submission = submitted(journal, DENIED, "personal", DATE, false);
    submission.metadata["forbidden"] = json!(DENIED);
    assert_eq!(
        journal.accept(submission, &allow),
        Acceptance::Terminal(Outcome::RejectedBeforeAccept(GapReason::PolicyExcluded))
    );
}

#[test]
fn rejected_submissions_cannot_grow_a_pinned_wal() {
    assert_eq!(WAL_CEILING, 64 * 1024 * 1024);
    let _cap = TestCap::wal(2 * 1024 * 1024);
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    let submission = submitted(&journal, CANARY, "personal", DATE, false);
    register(&mut journal, &submission);
    commit(&mut journal, submission);
    journal
        .db
        .execute("CREATE TABLE gap_pressure(data BLOB)", &[])
        .unwrap();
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
    let bytes = vec![0; 256 * 1024];
    let wal = fixture.directory.join("journal.db-wal");
    while fs::metadata(&wal).unwrap().len() < wal_ceiling() - 512 * 1024 {
        journal
            .db
            .execute(
                "INSERT INTO gap_pressure VALUES(?1)",
                &[Param::Blob(&bytes)],
            )
            .unwrap();
    }
    let before = fs::metadata(&wal).unwrap().len();
    assert!(before < wal_ceiling());
    for _ in 0..128 {
        // Advance each retry window to exercise capacity, not only throttling.
        journal.next_gap_flush = Instant::now();
        reject(&mut journal);
    }
    assert_eq!(fs::metadata(&wal).unwrap().len(), before);
    assert_eq!(count(&journal, "coverage_gaps"), 0);
    assert_eq!(count(&journal, "observations"), 1);
    reader.execute("ROLLBACK", &[]).unwrap();
    drop(reader);
    journal.next_gap_flush = Instant::now();
    journal.flush_gaps();
    assert_eq!(count(&journal, "coverage_gaps"), 1);
    assert!(journal.pending_gaps.is_empty());
    assert!(fs::metadata(&wal).unwrap().len() < wal_ceiling());
    assert!(
        search(&journal, &workspace(), DENIED, 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn rejection_storms_coalesce_and_bound_pending_gaps() {
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    let submission = submitted(&journal, CANARY, "personal", DATE, false);
    register(&mut journal, &submission);
    reject(&mut journal);
    assert_eq!(count(&journal, "coverage_gaps"), 1);
    // Hold the same monotonic window regardless of host/test-runner speed.
    journal.next_gap_flush = Instant::now() + std::time::Duration::from_secs(3600);
    let wal = fixture.directory.join("journal.db-wal");
    let before = fs::metadata(&wal).unwrap().len();
    for _ in 0..128 {
        reject(&mut journal);
        let mut submission = submitted(&journal, DENIED, "personal", DATE, false);
        submission.payloads[0].bytes = Zeroizing::new(vec![0; 512 * 1024 + 1]);
        assert_eq!(
            journal.accept(submission, &allow),
            Acceptance::Terminal(Outcome::RejectedBeforeAccept(GapReason::SizeLimit))
        );
    }
    for _ in 0..32 {
        let submission = submitted(&journal, CANARY, "personal", DATE, false);
        assert!(matches!(
            journal.accept(submission, &allow),
            Acceptance::Accepted(_)
        ));
    }
    let outcomes = journal.revoke_pending(GapReason::Paused, |_| true);
    journal.outcomes.extend(outcomes);
    for _ in 0..512 {
        let submission = submitted(&journal, CANARY, "personal", DATE, false);
        assert_eq!(
            journal.accept(submission, &allow),
            Acceptance::Terminal(Outcome::RejectedBeforeAccept(GapReason::QueueFull))
        );
    }
    assert_eq!(journal.pending_gaps.len(), 4);
    assert_eq!(journal.take_outcomes().count(), 32);
    // Revocations with new device identities use the same bounded queue.
    for _ in 0..128 {
        let mut submission = submitted(&journal, CANARY, "personal", DATE, false);
        submission.device = DeviceId::parse(&random_id().unwrap()).unwrap();
        submission.metadata["device_id"] = json!(submission.device.as_str());
        assert!(matches!(
            journal.accept(submission, &allow),
            Acceptance::Accepted(_)
        ));
        assert_eq!(
            journal
                .revoke_pending(GapReason::SourceChanged, |_| true)
                .len(),
            1
        );
    }
    assert_eq!(journal.pending_gaps.len(), MAX_PENDING_GAPS);
    assert_eq!(journal.in_flight_bytes(), 0);
    assert_eq!(fs::metadata(&wal).unwrap().len(), before);
    assert_eq!(count(&journal, "coverage_gaps"), 1);
    assert_eq!(count(&journal, "observations"), 0);
    journal.next_gap_flush = Instant::now();
    journal.flush_gaps();
    assert!(journal.pending_gaps.is_empty());
    assert_eq!(
        count(&journal, "coverage_gaps"),
        1 + MAX_PENDING_GAPS as i64
    );
    assert_eq!(
        journal
            .db
            .scalar(
                "SELECT count(*) FROM coverage_gaps WHERE wall_start_utc<>wall_end_utc",
                &[]
            )
            .unwrap(),
        Cell::Integer(0)
    );
    assert!(
        search(&journal, &workspace(), DENIED, 10)
            .unwrap()
            .is_empty()
    );
    scan_encrypted(&fixture.directory, DENIED.as_bytes());
}

#[test]
fn gap_pressure_and_failed_checks_do_not_block_pause_or_forget() {
    for pressure in ["quota", "reserve", "write"] {
        let fixture = Fixture::new();
        let mut journal = fixture.create();
        let submission = submitted(&journal, CANARY, "personal", DATE, false);
        register(&mut journal, &submission);
        commit(&mut journal, submission);
        if pressure == "quota" {
            File::create(fixture.directory.join("quota.padding"))
                .unwrap()
                .set_len(STORE_QUOTA - directory_bytes(&fixture.directory).unwrap())
                .unwrap();
        } else if pressure == "reserve" {
            journal.fault = Some(Fault {
                point: "capacity",
                crash: false,
            });
        } else {
            journal.db.execute(
                "CREATE TRIGGER gap_fault BEFORE INSERT ON coverage_gaps BEGIN SELECT RAISE(ABORT,'synthetic_gap_failure'); END",
                &[],
            ).unwrap();
        }
        let before_attempt = Instant::now();
        reject(&mut journal);
        assert!(journal.next_gap_flush >= before_attempt + GAP_FLUSH_INTERVAL);
        assert_eq!(count(&journal, "coverage_gaps"), 0);
        assert_eq!(journal.pending_gaps.len(), 1);
        assert!(journal.fault.is_none());
        journal.next_gap_flush = Instant::now() + std::time::Duration::from_secs(3600);
        journal.fault = Some(Fault {
            point: "capacity",
            crash: false,
        });
        for _ in 0..128 {
            reject(&mut journal);
        }
        assert!(
            journal.fault.is_some(),
            "failed checks were not rate-limited"
        );
        assert_eq!(count(&journal, "coverage_gaps"), 0);
        assert_eq!(journal.forget(&Forget::All, || Ok(())).unwrap(), 1);
        assert!(journal.pending_gaps.is_empty());
        journal.next_gap_flush = Instant::now();
        journal.flush_gaps();
        assert_eq!(count(&journal, "coverage_gaps"), 0);
        assert!(
            journal.fault.is_some(),
            "control paths consulted the diagnostic budget"
        );
    }
}

#[test]
fn gaps_pages_past_1000_rows_in_wall_start_and_id_order() {
    let fixture = Fixture::new();
    let journal = fixture.create();
    transaction(&journal.db, || {
        for i in 0..1001usize {
            // Mix tied timestamps (500 each) and a newer 1001st timestamp to exercise both tuple columns.
            let at = if i < 500 {
                "2026-09-14T08:00:00.000000000Z"
            } else if i < 1000 {
                "2026-09-14T09:00:00.000000000Z"
            } else {
                "2026-09-14T10:00:00.000000000Z"
            };
            journal.insert_gap(
                &format!("gap-{i:04}"),
                at,
                "adapter_unavailable",
                Some("git"),
            );
        }
        Ok(())
    })
    .unwrap();

    let gaps = journal.gaps().unwrap();
    assert_eq!(gaps.len(), 1001);
    assert_eq!(gaps[0].gap_id, "gap-0000");
    assert_eq!(gaps[999].gap_id, "gap-0999");
    assert_eq!(gaps[1000].gap_id, "gap-1000");
    for pair in gaps.windows(2) {
        assert!(
            (&pair[0].wall_start_utc, &pair[0].gap_id) < (&pair[1].wall_start_utc, &pair[1].gap_id),
            "gaps out of order: {:?} >= {:?}",
            pair[0].gap_id,
            pair[1].gap_id
        );
    }
}
