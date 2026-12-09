use super::*;

#[test]
fn reopen_retries_committed_cleanup_without_new_expiry() {
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    let submission = submitted(&journal, CANARY, "personal", DATE, false);
    register(&mut journal, &submission);
    commit(&mut journal, submission);
    assert!(!cleanup_pending(&journal));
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
    assert_eq!(journal.forget(&Forget::All).unwrap(), 1);
    assert!(cleanup_pending(&journal));
    drop(journal);

    // A still-pinned reader keeps cleanup pending without hiding the control surface.
    let journal = fixture.reopen();
    assert!(cleanup_pending(&journal));
    assert_eq!(count(&journal, "observations"), 0);
    reader.execute("ROLLBACK", &[]).unwrap();
    drop(reader);
    drop(journal);

    // Logical deletion is already complete, so the persisted marker must trigger retry.
    let journal = fixture.reopen();
    assert!(!cleanup_pending(&journal));
    assert!(
        search(&journal, &workspace(), CANARY, 10)
            .unwrap()
            .is_empty()
    );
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
fn forget_deletes_only_the_matching_scope() {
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
            let selected_count = selected.iter().filter(|selected| **selected).count() as u64;
            assert_eq!(journal.preview_forget(&scope).unwrap(), selected_count);
            if fail_delete {
                journal.db.execute("CREATE TRIGGER forget_fault BEFORE DELETE ON observations BEGIN SELECT RAISE(ABORT,'synthetic_forget_failure'); END", &[]).unwrap();
            }
            let result = journal.forget(&scope);
            if fail_delete {
                assert!(result.is_err());
            } else {
                assert_eq!(result.unwrap(), selected_count);
            }
            assert_eq!(
                count(&journal, "observations"),
                (if fail_delete { 6 } else { 6 - selected_count }) as i64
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
    assert_eq!(j.store(s), Outcome::WriteFailed);
    assert_eq!(count(&j, "observations"), 1);
    assert_eq!(count(&j, "payloads"), 1);
    assert_eq!(j.forget(&Forget::All).unwrap(), 1);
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
    assert!(cleanup_pending(&j));
    assert_eq!(count(&j, "payloads"), 1);
    assert!(search(&j, &workspace(), CANARY, 10).unwrap().is_empty());
    assert!(j.timeline(&workspace(), 10).unwrap()[0].text.is_none());
    let s = submitted(&j, CANARY, "personal", DATE, false);
    assert_eq!(j.store(s), Outcome::WriteFailed);
    assert!(j.expire(&j.now()).is_err());

    j.db.execute("DROP TRIGGER expiry_fault", &[]).unwrap();
    assert_eq!(j.forget(&Forget::All).unwrap(), 1);
    assert_eq!(count(&j, "payloads"), 0);
    assert!(cleanup_pending(&j));
    j.expire(&j.now()).unwrap();
    assert!(!cleanup_pending(&j));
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
        DELETE_EXPIRED_TOMBSTONES_SQL, DELETE_ORPHAN_EMBEDDINGS_SQL, DELETE_ORPHAN_FTS_SQL,
        DELETE_ORPHAN_PAYLOADS_SQL, EXPIRED_OBS_BATCH_SQL, EXPIRED_REFS_BATCH_SQL,
        EXPIRED_SESSION_FRAMES_SQL, EXPIRED_TOMBSTONES_SQL, ORPHAN_PAYLOADS_SQL, RING_ROWS_SQL,
        RING_SIZE_SQL,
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

    let expired_obs = eqp_details(
        &j,
        EXPIRED_OBS_BATCH_SQL,
        &[Param::Text(DATE), Param::Integer(200)],
    );
    assert!(
        expired_obs
            .iter()
            .any(|d| d.contains("observations_by_expiry")),
        "EXPIRED_OBS_BATCH_SQL must use observations_by_expiry: {expired_obs:?}"
    );
    assert!(
        expired_obs.iter().all(|d| !d.contains("TEMP B-TREE")),
        "EXPIRED_OBS_BATCH_SQL must not sort: {expired_obs:?}"
    );

    let expired_refs = eqp_details(
        &j,
        EXPIRED_REFS_BATCH_SQL,
        &[Param::Text(DATE), Param::Integer(200)],
    );
    assert!(
        expired_refs
            .iter()
            .any(|d| d.contains("payload_refs_by_expiry")),
        "EXPIRED_REFS_BATCH_SQL must use payload_refs_by_expiry: {expired_refs:?}"
    );
    assert!(
        expired_refs.iter().all(|d| !d.contains("TEMP B-TREE")),
        "EXPIRED_REFS_BATCH_SQL must not sort: {expired_refs:?}"
    );

    let expired_frames = eqp_details(&j, EXPIRED_SESSION_FRAMES_SQL, &[Param::Text(DATE)]);
    assert!(
        expired_frames
            .iter()
            .any(|d| d.contains("USING COVERING INDEX session_frames_by_created")),
        "EXPIRED_SESSION_FRAMES_SQL must use session_frames_by_created without scanning png_bytes: {expired_frames:?}"
    );

    let expired_tombstones = eqp_details(&j, EXPIRED_TOMBSTONES_SQL, &[Param::Text(DATE)]);
    assert!(
        expired_tombstones
            .iter()
            .any(|d| d.contains("SEARCH schema_meta USING INDEX") && d.contains("key>")),
        "EXPIRED_TOMBSTONES_SQL must range-seek schema_meta PK: {expired_tombstones:?}"
    );
    let del_tombstones = eqp_details(
        &j,
        DELETE_EXPIRED_TOMBSTONES_SQL,
        &[Param::Text(DATE), Param::Integer(100)],
    );
    assert!(
        del_tombstones
            .iter()
            .any(|d| d.contains("SEARCH schema_meta USING INDEX") && d.contains("key>")),
        "DELETE_EXPIRED_TOMBSTONES_SQL must range-seek schema_meta PK: {del_tombstones:?}"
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

    let mut j = f.create_with_views(views.0.clone());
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

#[test]
fn hourly_expiry_throttles_physical_deletion_while_reads_hide_due_rows_immediately() {
    use crate::clock::ManualClock;
    use std::rc::Rc;

    const MIN_NS: u64 = 60 * 1_000_000_000;
    const DAY_NS: u64 = 86_400 * 1_000_000_000;
    let base_ns: u64 = 1_790_812_800_000_000_000; // 2026-10-01T00:00:00Z
    let clock = Rc::new(ManualClock::new(base_ns));
    let f = Fixture::new();

    let mut j = Journal::open_at_with_views(
        &f.directory,
        f.key.as_ref(),
        true,
        Box::new(clock.clone()),
        None,
    )
    .unwrap();
    let seed = |j: &mut Journal, marker: &str, offset_min: u64, first: bool| -> String {
        let at = wall_utc(base_ns + offset_min * MIN_NS);
        let s = submitted(j, marker, "personal", &at, false);
        if first {
            register(j, &s);
        }
        commit(j, s).0
    };
    let id1 = seed(&mut j, "expiryrowone", 0, true);
    let id2 = seed(&mut j, "expiryrowtwo", 10, false);
    let id3 = seed(&mut j, "expiryrowthree", 20, false);
    let id4 = seed(&mut j, "expiryrowfour", 90, false);
    drop(j);

    // 30d + 1m: first row is due and no sweep ran yet -> reader open physically sweeps it.
    clock.advance(30 * DAY_NS + MIN_NS);
    let reader =
        Journal::open_read_with_views(&f.directory, f.key.as_ref(), Box::new(clock.clone()), None)
            .unwrap();
    assert_eq!(count(&reader, "observations"), 3);
    assert!(reader.item(&workspace(), &id1).unwrap().is_none());
    drop(reader);

    // +10m (11m past 30d): id2 is now due, but only 10m elapsed since last physical sweep.
    // Reader AND writer opens throttle physical deletion, yet all reads hide id2 immediately.
    clock.advance(10 * MIN_NS);
    let reader =
        Journal::open_read_with_views(&f.directory, f.key.as_ref(), Box::new(clock.clone()), None)
            .unwrap();
    assert_eq!(
        count(&reader, "observations"),
        3,
        "reader open must throttle physical deletion within 1 hour"
    );
    assert!(reader.item(&workspace(), &id2).unwrap().is_none());
    assert!(
        search(&reader, &workspace(), "expiryrowtwo", 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(reader.timeline(&workspace(), 10).unwrap().len(), 2);
    drop(reader);

    let mut writer = Journal::open_at_with_views(
        &f.directory,
        f.key.as_ref(),
        false,
        Box::new(clock.clone()),
        None,
    )
    .unwrap();
    assert_eq!(
        count(&writer, "observations"),
        3,
        "writer open must throttle physical deletion within 1 hour"
    );
    assert!(writer.item(&workspace(), &id2).unwrap().is_none());

    // +10m (21m past 30d): id3 is now due too. Explicit `forget` forces an immediate physical
    // sweep even within the 1-hour throttle window.
    clock.advance(10 * MIN_NS);
    assert!(writer.item(&workspace(), &id3).unwrap().is_none());
    assert_eq!(count(&writer, "observations"), 3);
    assert_eq!(
        writer
            .forget(&Forget::Item {
                workspace: workspace(),
                observation_id: "00000000-0000-4000-8000-ffffffffffff".into(),
            })
            .unwrap(),
        0
    );
    assert_eq!(
        count(&writer, "observations"),
        1,
        "forget must force immediate physical sweep"
    );
    assert!(writer.item(&workspace(), &id4).unwrap().is_some());
    drop(writer);

    // +74m (95m past 30d): id4 is due and > 1 hour elapsed since last sweep -> reader open sweeps it.
    clock.advance(74 * MIN_NS);
    let reader =
        Journal::open_read_with_views(&f.directory, f.key.as_ref(), Box::new(clock.clone()), None)
            .unwrap();
    assert_eq!(count(&reader, "observations"), 0);
    assert!(reader.item(&workspace(), &id4).unwrap().is_none());
    drop(reader);

    // Explicit forced `expire()` bypasses the 1-hour throttle immediately (even 1 minute later).
    let mut writer = Journal::open_at_with_views(
        &f.directory,
        f.key.as_ref(),
        false,
        Box::new(clock.clone()),
        None,
    )
    .unwrap();
    let fresh = submitted(
        &writer,
        "forcedexpire",
        "personal",
        &wall_utc(clock.wall_ns() - 30 * DAY_NS + MIN_NS),
        false,
    );
    commit(&mut writer, fresh);
    clock.advance(2 * MIN_NS);
    // Automatic sweep is throttled (only 2 min elapsed), so row stays physically present
    // while reads hide it immediately.
    writer.expire_if_due(&wall_utc(clock.wall_ns())).unwrap();
    assert_eq!(count(&writer, "observations"), 1);
    assert!(writer.timeline(&workspace(), 10).unwrap().is_empty());
    // Forced expire purges it immediately.
    writer.expire(&wall_utc(clock.wall_ns())).unwrap();
    assert_eq!(count(&writer, "observations"), 0);
}

#[test]
fn due_backlog_of_5000_rows_drains_across_opens_while_reads_hide_due_rows() {
    use super::super::evict::{EXPIRE_CHUNK_LIMIT, LAST_EXPIRY_KEY};
    use crate::clock::ManualClock;
    use std::rc::Rc;

    const DAY_NS: u64 = 86_400 * 1_000_000_000;
    let base_ns: u64 = 1_790_812_800_000_000_000; // 2026-10-01T00:00:00Z
    let clock = Rc::new(ManualClock::new(base_ns));
    let f = Fixture::new();

    let mut j = Journal::open_at_with_views(
        &f.directory,
        f.key.as_ref(),
        true,
        Box::new(clock.clone()),
        None,
    )
    .unwrap();
    let old_at = wall_utc(base_ns);
    let first = submitted(&j, "backlogtoken0", "personal", &old_at, false);
    register(&mut j, &first);
    j.begin_batch(8 * 1024 * 1024).unwrap();
    commit(&mut j, first);
    for i in 1..5000usize {
        let s = submitted(&j, &format!("backlogtoken{i}"), "personal", &old_at, false);
        commit(&mut j, s);
    }
    // One live observation captured 5 days later so it stays visible throughout.
    let live_at = wall_utc(base_ns + 5 * DAY_NS);
    let live = submitted(&j, "survivingliveanchor", "personal", &live_at, false);
    commit(&mut j, live);
    j.commit_batch().unwrap();
    assert_eq!(count(&j, "observations"), 5001);
    drop(j);

    // Advance 31 days: all 5,000 old rows are due, the 1 live row still has 4 days left.
    clock.advance(31 * DAY_NS);

    let expected_opens = 5000usize.div_ceil(EXPIRE_CHUNK_LIMIT);
    let mut prev_obs = 5001i64;
    for step in 1..=expected_opens {
        // Alternate reader opens and writer opens to verify both paths bound expiry cleanly.
        let j = if step % 2 == 1 {
            Journal::open_read_with_views(
                &f.directory,
                f.key.as_ref(),
                Box::new(clock.clone()),
                None,
            )
            .unwrap()
        } else {
            Journal::open_at_with_views(
                &f.directory,
                f.key.as_ref(),
                false,
                Box::new(clock.clone()),
                None,
            )
            .unwrap()
        };
        let remaining = count(&j, "observations");
        let deleted = prev_obs - remaining;
        assert!(
            deleted > 0 && deleted <= EXPIRE_CHUNK_LIMIT as i64,
            "step {step}: expected 1..={EXPIRE_CHUNK_LIMIT} deleted, got {deleted} (prev={prev_obs}, rem={remaining})"
        );
        // Reads NEVER expose due rows, even while thousands remain physically unpurged.
        let timeline = j.timeline(&workspace(), 10).unwrap();
        assert_eq!(timeline.len(), 1, "step {step}: only live row visible");
        assert_eq!(
            timeline[0].text.as_deref().map(String::as_str),
            Some("survivingliveanchor"),
            "step {step}"
        );
        assert!(
            search(&j, &workspace(), "backlogtoken0", 10)
                .unwrap()
                .is_empty(),
            "step {step}: due row must stay hidden from search"
        );
        let stamped =
            j.db.scalar(
                "SELECT value FROM schema_meta WHERE key=?1",
                &[Param::Text(LAST_EXPIRY_KEY)],
            )
            .unwrap();
        if remaining > 1 {
            assert_eq!(
                stamped,
                Cell::Null,
                "step {step}: must not stamp last_expiry_at while due rows remain"
            );
            assert!(
                cleanup_pending(&j),
                "step {step}: cleanup_pending must stay set while backlog remains"
            );
        } else {
            assert!(
                matches!(stamped, Cell::Text(_)),
                "final step {step}: must stamp last_expiry_at once backlog is empty"
            );
        }
        prev_obs = remaining;
    }
    assert_eq!(prev_obs, 1);
}

#[test]
fn existing_format_6_journal_gains_secondary_indexes_without_format_bump() {
    let f = Fixture::new();
    let j = f.create();
    for idx in [
        "embedding_by_payload",
        "sessions_by_brief",
        "session_frames_by_item",
        "session_frames_by_created",
    ] {
        j.db.execute(&format!("DROP INDEX {idx}"), &[]).unwrap();
    }
    drop(j);

    let j = f.reopen();
    assert_eq!(
        j.db.scalar(
            "SELECT value FROM schema_meta WHERE key='schema_version'",
            &[],
        )
        .unwrap(),
        Cell::Text("6".into())
    );
    for idx in [
        "embedding_by_payload",
        "sessions_by_brief",
        "session_frames_by_item",
        "session_frames_by_created",
    ] {
        assert_eq!(
            j.db.scalar(
                "SELECT count(*) FROM sqlite_master WHERE type='index' AND name=?1",
                &[Param::Text(idx)],
            )
            .unwrap(),
            Cell::Integer(1),
            "missing restored index {idx}"
        );
    }
}
