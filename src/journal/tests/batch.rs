//! BRA-221: one transaction per ingest batch, a savepoint per item, FULL sync.
use super::*;
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::process::Stdio;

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
    for table in [
        "observations",
        "payloads",
        "text_search",
        "observation_expiry",
    ] {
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
    let id = failed.id.clone();
    assert!(matches!(j.accept(failed, &allow), Acceptance::Accepted(_)));
    j.fault = Some(Fault {
        point: "before_commit",
        crash: false,
    });
    assert_eq!(j.commit_accepted(&id, &allow), Some(Outcome::WriteFailed));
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
    let id = s.id.clone();
    assert!(matches!(j.accept(s, &allow), Acceptance::Accepted(_)));
    assert_eq!(j.commit_accepted(&id, &allow), Some(Outcome::WriteFailed));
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
    // The engine's open (`Journal::open_at`).
    let clock = crate::policy::clock::ManualClock::new(crate::runtime::sink::wall_now_ns());
    let j = Journal::open_at(&f.directory, f.key.as_ref(), false, Box::new(clock)).unwrap();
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
    let mut j = Journal::open_with(&cipher, Path::new(&directory), key.as_ref(), false).unwrap();
    j.persist_resume().unwrap();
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
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "journal::tests::batch::batch_crash_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("FATFISH_BATCH_CRASH_DIRECTORY", &f.directory)
        .env("FATFISH_BATCH_CRASH_POINT", point)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
        close_inherited(&mut cmd);
        let mut child = cmd.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(f.key.as_ref())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(
            output.status.signal(),
            Some(libc::SIGKILL),
            "point={point} stderr={}",
            String::from_utf8_lossy(&output.stderr)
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
