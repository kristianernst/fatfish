//! One transaction per ingest batch, a savepoint per item, FULL sync.
use super::*;

fn sequences(j: &Journal) -> Vec<Cell> {
    j.db.query(
        "SELECT device_sequence FROM observations ORDER BY device_sequence",
        &[],
    )
    .unwrap()
    .into_iter()
    .flatten()
    .collect()
}

/// FTS rows holding `marker`, read straight from the index.
fn found(j: &Journal, marker: &str) -> i64 {
    integer(
        j.db.scalar(
            "SELECT count(*) FROM text_search WHERE text_search MATCH ?1",
            &[Param::Text(marker)],
        )
        .unwrap(),
    )
    .unwrap()
}

/// Every row of the batch that committed is there; nothing else is, not even half an item.
fn assert_clean(j: &Journal, items: i64) {
    for table in ["observations", "payloads", "text_search"] {
        assert_eq!(count(j, table), items, "{table}");
    }
    assert_eq!(
        sequences(j),
        (1..=items).map(Cell::Integer).collect::<Vec<_>>(),
        "no sequence gap"
    );
    assert_eq!(
        j.db.scalar("SELECT next_device_sequence FROM control_state", &[])
            .unwrap(),
        Cell::Integer(items + 1)
    );
    assert_eq!(
        j.db.query("PRAGMA quick_check", &[]).unwrap(),
        [vec![Cell::Text("ok".into())]]
    );
    assert_eq!(
        j.db.scalar("SELECT count(*) FROM pragma_foreign_key_check", &[])
            .unwrap(),
        Cell::Integer(0)
    );
}

#[test]
fn a_failed_item_rolls_back_alone_and_the_batch_commits() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, "batchalpha", "personal", &now_utc(), false);
    register(&mut j, &s);
    j.begin_batch(1 << 20).unwrap();
    assert_eq!(commit(&mut j, s).1, 1);
    // The latest fault point: every row of this item is written, then it fails.
    let failed = submitted(&j, "batchbeta", "personal", &now_utc(), false);
    j.fault = Some(Fault {
        point: "before_commit",
        crash: false,
    });
    assert_eq!(j.store(failed), Outcome::WriteFailed);
    let s = submitted(&j, "batchgamma", "personal", &now_utc(), false);
    assert_eq!(commit(&mut j, s).1, 2, "the failed item left no gap");
    j.commit_batch().unwrap();
    drop(j);
    let j = f.reopen();
    assert_clean(&j, 2);
    let found = |term| found(&j, term);
    assert_eq!(
        (found("batchalpha"), found("batchbeta"), found("batchgamma")),
        (1, 0, 1)
    );
}

/// Once SQLite has rolled the batch back by itself, the next item's savepoint must not open
/// (and commit) a transaction of its own.
#[test]
fn a_savepoint_never_opens_its_own_transaction() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, "batchlostone", "personal", &now_utc(), false);
    register(&mut j, &s);
    j.begin_batch(1 << 20).unwrap();
    commit(&mut j, s);
    j.db.execute("ROLLBACK", &[]).unwrap();
    assert!(!j.batch_open());
    let s = submitted(&j, "batchlosttwo", "personal", &now_utc(), false);
    assert_eq!(j.store(s), Outcome::WriteFailed);
    assert!(j.commit_batch().is_err());
    drop(j);
    assert_clean(&f.reopen(), 0);
}

#[test]
fn synchronous_is_full_on_the_write_connection() {
    let f = Fixture::new();
    let mut j = f.create();
    let full = |j: &Journal| j.db.scalar("PRAGMA synchronous", &[]).unwrap();
    assert_eq!(full(&j), Cell::Integer(2));
    let s = submitted(&j, CANARY, "personal", &now_utc(), false);
    register(&mut j, &s);
    j.begin_batch(0).unwrap();
    assert_eq!(full(&j), Cell::Integer(2), "inside a batch");
    j.commit_batch().unwrap();
    drop(j);
    // The engine's open (`Journal::open_at_with_views`).
    let clock = crate::clock::ManualClock::new(wall_now_ns());
    let j = Journal::open_at_with_views(&f.directory, f.key.as_ref(), false, Box::new(clock), None)
        .unwrap();
    assert_eq!(full(&j), Cell::Integer(2));
}

#[test]
fn batch_crash_child() {
    let Ok(directory) = std::env::var("FATFISH_BATCH_CRASH_DIRECTORY") else {
        return;
    };
    let point = std::env::var("FATFISH_BATCH_CRASH_POINT").unwrap();
    let mut key = Zeroizing::new([0u8; 32]);
    std::io::stdin().read_exact(key.as_mut_slice()).unwrap();
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let mut j = open_with(&cipher, Path::new(&directory), key.as_ref(), false).unwrap();
    j.begin_batch(1 << 20).unwrap();
    for (n, marker) in ["batchkilledone", "batchkilledtwo", "batchkilledthree"]
        .into_iter()
        .enumerate()
    {
        if n == 1 && point == "mid_item" {
            j.fault = Some(Fault {
                point: "before_commit",
                crash: true,
            });
        }
        let s = submitted(&j, marker, "personal", &now_utc(), false);
        commit(&mut j, s);
    }
    if point == "batch_commit" {
        j.fault = Some(Fault {
            point: "batch_commit",
            crash: true,
        });
    }
    j.commit_batch().unwrap();
    kill_test_process();
}

/// A real SIGKILL of the writer process, mid-item, before COMMIT and after it. The acked batch
/// before it always survives; the killed batch is all there or none of it.
#[test]
fn a_killed_batch_leaves_all_of_it_or_none() {
    for (point, killed) in [("mid_item", 0), ("batch_commit", 0), ("after_commit", 3)] {
        let f = Fixture::new();
        let mut j = f.create();
        let s = submitted(&j, "batchackedone", "personal", &now_utc(), false);
        register(&mut j, &s);
        j.begin_batch(1 << 20).unwrap();
        commit(&mut j, s);
        let s = submitted(&j, "batchackedtwo", "personal", &now_utc(), false);
        commit(&mut j, s);
        j.commit_batch().unwrap();
        drop(j);
        let dir = f.directory.to_str().unwrap();
        spawn_crash_child(
            "journal::tests::batch::batch_crash_child",
            &[
                ("FATFISH_BATCH_CRASH_DIRECTORY", dir),
                ("FATFISH_BATCH_CRASH_POINT", point),
            ],
            f.key.as_ref(),
        );
        let j = f.reopen();
        assert_clean(&j, 2 + killed);
        assert_eq!(
            (found(&j, "batchackedone"), found(&j, "batchackedtwo")),
            (1, 1)
        );
        for marker in ["batchkilledone", "batchkilledtwo", "batchkilledthree"] {
            assert_eq!(found(&j, marker), killed / 3, "point={point} {marker}");
        }
    }
}

#[test]
fn text_only_batch_skips_ring_eviction_and_image_batch_trims_it() {
    let f = Fixture::new();
    let mut j = f.create();
    j.set_image_ring_cap(u64::MAX);

    let first_img = submitted(&j, "ringimg1", "personal", DATE, true);
    register(&mut j, &first_img);
    let (img1_id, _) = commit(&mut j, first_img);

    let mut second_img = submitted(
        &j,
        "ringimg2",
        "personal",
        "2026-09-15T08:01:00.000000000Z",
        true,
    );
    second_img.payloads[1].projection_version = "window-png/2".into();
    second_img.payloads[1].keyed_digest = j.digest(&second_img.workspace, &second_img.payloads[1]);
    second_img.metadata["representations"][1]["projection_version"] = json!("window-png/2");
    commit(&mut j, second_img);

    let live_images = |j: &Journal| -> i64 {
        integer(
            j.db.scalar("SELECT count(*) FROM payloads WHERE modality='image'", &[])
                .unwrap(),
        )
        .unwrap()
    };
    assert_eq!(live_images(&j), 2);

    // Lower cap below the two stored images. A text-only batch must leave the over-cap ring untouched.
    j.set_image_ring_cap(1);
    let text_item = submitted(&j, "textonlybatch", "personal", DATE, false);
    register(&mut j, &text_item);
    j.begin_batch(1 << 20).unwrap();
    commit(&mut j, text_item);
    j.commit_batch().unwrap();
    assert_eq!(live_images(&j), 2);
    assert_eq!(
        j.item(&workspace(), &img1_id)
            .unwrap()
            .unwrap()
            .image_availability,
        "retained"
    );

    // A batch that commits an image triggers ring eviction and trims down below the cap.
    let mut third_img = submitted(
        &j,
        "ringimg3",
        "personal",
        "2026-09-15T08:02:00.000000000Z",
        true,
    );
    third_img.payloads[1].projection_version = "window-png/3".into();
    third_img.payloads[1].keyed_digest = j.digest(&third_img.workspace, &third_img.payloads[1]);
    third_img.metadata["representations"][1]["projection_version"] = json!("window-png/3");
    j.begin_batch(1 << 20).unwrap();
    commit(&mut j, third_img);
    j.commit_batch().unwrap();
    assert_eq!(live_images(&j), 0);
}

#[test]
fn soft_checkpoint_bounds_wal_with_open_persistent_reader_and_ignores_busy() {
    use super::super::write::WAL_SOFT_CHECKPOINT_BYTES;
    use crate::clock::ManualClock;
    use std::rc::Rc;

    assert_eq!(WAL_SOFT_CHECKPOINT_BYTES, 4 * 1024 * 1024);
    let f = Fixture::new();
    let clock = Rc::new(ManualClock::new(
        schema::wall_ns("2026-09-15T08:00:00Z").unwrap() as u64,
    ));
    let mut j = Journal::open_at_with_views(
        &f.directory,
        f.key.as_ref(),
        true,
        Box::new(clock.clone()),
        None,
    )
    .unwrap();
    let first = submitted(&j, "walsoftseed", "personal", DATE, false);
    register(&mut j, &first);
    commit(&mut j, first);
    drop(j);

    // Keep an idle persistent RPC reader open across all writes (dropping its shared flock
    // between reads, matching `fatfish rpc`).
    let (reader, guard, mut dv, mut sv) = Journal::open_persistent_read_with_views(
        &f.directory,
        f.key.as_ref(),
        Box::new(clock.clone()),
        None,
    )
    .unwrap();
    drop(guard);

    let mut writer = Journal::open_at_with_views(
        &f.directory,
        f.key.as_ref(),
        false,
        Box::new(clock.clone()),
        None,
    )
    .unwrap();

    // Commit 12 batches of ~600 KiB text (~7.2 MiB+ WAL frames total). Soft checkpoint at
    // 4 MiB must truncate the WAL while the idle persistent reader is open so WAL stays <= 8 MiB.
    let mut saw_checkpoint = false;
    let mut prev_wal = 0u64;
    let mut peak_wal = 0u64;
    for batch in 0..12usize {
        writer.begin_batch(2 * 1024 * 1024).unwrap();
        for item in 0..25usize {
            let body = format!("softwal-{batch}-{item} {}", "checkpointword ".repeat(1500));
            let s = submitted(&writer, &body, "personal", DATE, false);
            commit(&mut writer, s);
        }
        writer.commit_batch().unwrap();
        let wal = writer.wal_len();
        peak_wal = peak_wal.max(wal);
        if wal < prev_wal {
            saw_checkpoint = true;
        }
        prev_wal = wal;
    }
    assert!(
        saw_checkpoint,
        "expected soft checkpoint to truncate WAL across 7+ MiB of batch commits (peak={peak_wal})"
    );
    assert!(
        peak_wal <= 8 * 1024 * 1024,
        "peak WAL exceeded 8 MiB bound: {peak_wal}"
    );
    drop(writer);

    // Persistent reader immediately observes all 301 committed items.
    let _guard = reader.lock_shared().unwrap();
    assert!(reader.sync_external_changes(&mut dv, &mut sv).unwrap());
    assert_eq!(count(&reader, "observations"), 301);
    drop(_guard);

    // Single-commit path also soft-checkpoints once WAL >= 4 MiB, AND ignores a busy active
    // read transaction without failing or blocking the writer.
    let mut writer = Journal::open_at_with_views(
        &f.directory,
        f.key.as_ref(),
        false,
        Box::new(clock.clone()),
        None,
    )
    .unwrap();
    // Hold an active SQLite read transaction on `reader` to simulate a mid-query RPC reader.
    reader.db().execute("BEGIN", &[]).unwrap();
    let _ = reader
        .db()
        .scalar("SELECT count(*) FROM observations", &[])
        .unwrap();
    for i in 0..80usize {
        let body = format!("singlebusy-{i} {}", "busywalword ".repeat(3500));
        let s = submitted(&writer, &body, "personal", DATE, false);
        commit(&mut writer, s);
        if writer.wal_len() >= WAL_SOFT_CHECKPOINT_BYTES {
            break;
        }
    }
    // Writer succeeded despite busy reader pinning the WAL >= 4 MiB.
    assert!(writer.wal_len() >= WAL_SOFT_CHECKPOINT_BYTES);
    // Release the active read transaction; the very next single commit soft-checkpoints cleanly.
    reader.db().execute("ROLLBACK", &[]).unwrap();
    let after_body = format!("afterbusy {}", "freewalword ".repeat(50));
    let after_sub = submitted(&writer, &after_body, "personal", DATE, false);
    commit(&mut writer, after_sub);
    assert_eq!(
        writer.wal_len(),
        0,
        "single commit after busy reader releases must truncate WAL to 0"
    );
    drop(writer);
    drop(reader);
}
