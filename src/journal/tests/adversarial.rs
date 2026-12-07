use super::*;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

fn reserve_empty(directory: &Path) {
    DirBuilder::new().mode(0o700).create(directory).unwrap();
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(directory.join("journal.db"))
        .unwrap();
}

fn open_err(fixture: &Fixture, key: &[u8], create: bool) -> String {
    match Journal::open_with(&fixture.cipher, &fixture.directory, key, create) {
        Err(reason) => reason,
        Ok(_) => panic!("journal open succeeded"),
    }
}

fn wrlock_errno(file: &File) -> Option<i32> {
    let mut lock = libc::flock {
        l_type: libc::c_short::try_from(libc::F_WRLCK).unwrap(),
        l_whence: libc::c_short::try_from(libc::SEEK_SET).unwrap(),
        l_start: 0,
        l_len: 0,
        l_pid: 0,
    };
    // SAFETY: `file` stays open for the fcntl call.
    let got = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &mut lock) };
    if got == 0 {
        None
    } else {
        std::io::Error::last_os_error().raw_os_error()
    }
}

#[test]
fn exclusive_lock_fd_must_be_writable() {
    let path = std::env::temp_dir().join(format!(
        "fatfish-lock-oracle-{}",
        super::super::random_id().unwrap()
    ));
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    let ro = File::open(&path).unwrap();
    assert_eq!(wrlock_errno(&ro), Some(libc::EBADF));
    drop(ro);
    let rw = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    assert_eq!(wrlock_errno(&rw), None);
    drop(rw);
    let _ = fs::remove_file(&path);
}

#[test]
fn missing_wrong_and_unavailable_keys_never_replace_a_journal() {
    let fixture = Fixture::new();
    assert!(Journal::open_with(&fixture.cipher, &fixture.directory, &[], true).is_err());
    assert!(!fixture.directory.exists());
    assert_eq!(
        open_err(&fixture, fixture.key.as_ref(), false),
        "journal_missing_no_reset"
    );
    assert!(!fixture.directory.exists());

    let mut journal = fixture.create();
    let submission = submitted(&journal, CANARY, "personal", DATE, false);
    register(&mut journal, &submission);
    commit(&mut journal, submission);
    drop(journal);
    let before = fs::read(fixture.directory.join("journal.db")).unwrap();
    let mut wrong = Zeroizing::new(*fixture.key);
    wrong[0] ^= 1;
    assert!(
        Journal::open_with(&fixture.cipher, &fixture.directory, wrong.as_ref(), false).is_err()
    );
    assert!(Journal::open_with(&fixture.cipher, &fixture.directory, &[], false).is_err());
    assert_eq!(
        open_err(&fixture, fixture.key.as_ref(), true),
        "journal_directory_must_be_new"
    );
    assert_eq!(
        before,
        fs::read(fixture.directory.join("journal.db")).unwrap()
    );
    scan_encrypted(&fixture.directory, CANARY.as_bytes());
    assert_eq!(
        fixture
            .reopen()
            .search(&workspace(), CANARY, 10)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn interrupted_first_create_and_plaintext_never_initialize_a_replacement() {
    let fixture = Fixture::new();
    reserve_empty(&fixture.directory);
    assert_eq!(
        open_err(&fixture, fixture.key.as_ref(), false),
        "journal_missing_no_reset"
    );
    assert_eq!(
        fs::metadata(fixture.directory.join("journal.db"))
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        open_err(&fixture, fixture.key.as_ref(), true),
        "journal_directory_must_be_new"
    );
    assert_eq!(
        fs::metadata(fixture.directory.join("journal.db"))
            .unwrap()
            .len(),
        0
    );

    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(fixture.directory.join("writer.lock"))
        .unwrap();
    fs::write(
        fixture.directory.join("journal.db"),
        b"SQLite format 3\0plaintext-canary",
    )
    .unwrap();
    let before = fs::read(fixture.directory.join("journal.db")).unwrap();
    assert_eq!(
        open_err(&fixture, fixture.key.as_ref(), false),
        "journal_plaintext_refused"
    );
    assert_eq!(
        before,
        fs::read(fixture.directory.join("journal.db")).unwrap()
    );
}

#[test]
fn second_open_is_the_single_instance_contract() {
    let fixture = Fixture::new();
    let journal = fixture.create();
    assert_eq!(
        open_err(&fixture, fixture.key.as_ref(), false),
        "journal_writer_already_open"
    );
    assert_eq!(
        open_err(&fixture, fixture.key.as_ref(), true),
        "journal_directory_must_be_new"
    );
    drop(journal);
    let _ = fixture.reopen();
}

#[test]
fn drop_releases_writer_lock_despite_inherited_fd() {
    let fixture = Fixture::new();
    let journal = fixture.create();
    // Drop path only; a forked child holds this copy of the lock fd until its exec.
    let inherited = journal._lock.0.try_clone().unwrap();
    drop(journal);
    let _ = fixture.reopen();
    drop(inherited);
}

#[test]
fn rejected_reopen_preserves_live_writer_locks() {
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    let submission = submitted(&journal, CANARY, "personal", DATE, false);
    register(&mut journal, &submission);
    commit(&mut journal, submission);
    let db = fixture.directory.join("journal.db");
    fs::set_permissions(&db, fs::Permissions::from_mode(0o000)).unwrap();
    // Probe-before-lock would File::open the unreadable DB and return
    // journal_file_unavailable_no_reset. Lock-first must reject on writer.lock.
    assert_eq!(
        open_err(&fixture, fixture.key.as_ref(), false),
        "journal_writer_already_open"
    );
    assert_eq!(journal.search(&workspace(), CANARY, 10).unwrap().len(), 1);
    fs::set_permissions(&db, fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn rejected_reopen_does_not_probe_when_lock_file_unreadable() {
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    let submission = submitted(&journal, CANARY, "personal", DATE, false);
    register(&mut journal, &submission);
    commit(&mut journal, submission);
    let lock = fixture.directory.join("writer.lock");
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o000)).unwrap();
    // Probe-on-lock-open-fail would File::open journal.db and drop POSIX locks.
    assert_eq!(
        open_err(&fixture, fixture.key.as_ref(), false),
        "journal_file_unavailable_no_reset"
    );
    assert_eq!(journal.search(&workspace(), CANARY, 10).unwrap().len(), 1);
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn pause_inside_commit_rolls_back_every_row() {
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    let submission = submitted(&journal, CANARY, "personal", DATE, false);
    register(&mut journal, &submission);
    let id = submission.id.clone();
    assert!(matches!(
        journal.accept(submission, &allow),
        Acceptance::Accepted(_)
    ));
    let calls = Counter::new(0);
    let live = |_: &SourceId| {
        calls.set(calls.get() + 1);
        if calls.get() == 2 {
            Err(GapReason::Paused)
        } else {
            Ok(())
        }
    };
    assert_eq!(
        journal.commit_accepted(&id, &live),
        Some(Outcome::RevokedInFlight(GapReason::Paused))
    );
    assert_eq!(calls.get(), 2);
    assert_eq!(count(&journal, "observations"), 0);
    assert_eq!(count(&journal, "payloads"), 0);
    assert_eq!(count(&journal, "text_search"), 0);
    assert!(journal.commit_accepted(&id, &allow).is_none());
    scan_encrypted(&fixture.directory, CANARY.as_bytes());
}

#[test]
fn index_and_delete_faults_are_explicit_and_atomic() {
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    let submission = submitted(&journal, CANARY, "personal", DATE, false);
    register(&mut journal, &submission);
    let id = submission.id.clone();
    assert!(matches!(
        journal.accept(submission, &allow),
        Acceptance::Accepted(_)
    ));
    journal.fault = Some(Fault {
        point: "index",
        crash: false,
    });
    assert_eq!(
        journal.commit_accepted(&id, &allow),
        Some(Outcome::WriteFailed)
    );
    assert_eq!(count(&journal, "observations"), 0);
    assert_eq!(count(&journal, "payloads"), 0);
    assert_eq!(count(&journal, "text_search"), 0);

    let submission = submitted(&journal, CANARY, "personal", DATE, false);
    commit(&mut journal, submission);
    journal.fault = Some(Fault {
        point: "delete",
        crash: false,
    });
    assert!(journal.forget(&Forget::All, || Ok(())).is_err());
    assert_eq!(count(&journal, "observations"), 1);
    assert_eq!(journal.search(&workspace(), CANARY, 10).unwrap().len(), 1);
    assert_eq!(journal.forget(&Forget::All, || Ok(())).unwrap(), 1);
    assert!(journal.search(&workspace(), CANARY, 10).unwrap().is_empty());
}

#[test]
fn failed_open_releases_writer_lock_despite_inherited_fd() {
    let fixture = Fixture::new();
    drop(fixture.create());
    let mut wrong = Zeroizing::new(*fixture.key);
    wrong[0] ^= 1;
    arm_inherited_writer_lock();
    assert!(
        Journal::open_with(&fixture.cipher, &fixture.directory, wrong.as_ref(), false).is_err()
    );
    // A forked child still holds this copy of the lock fd until its exec.
    let inherited = take_inherited_writer_lock();
    let _ = fixture.reopen();
    drop(inherited);
}

#[test]
fn missing_or_invalid_control_state_refuses_open() {
    for missing in [false, true] {
        let fixture = Fixture::new();
        let journal = fixture.create();
        if missing {
            journal
                .db
                .execute("DELETE FROM control_state", &[])
                .unwrap();
        } else {
            journal
                .db
                .execute("PRAGMA ignore_check_constraints=ON", &[])
                .unwrap();
            journal
                .db
                .execute("UPDATE control_state SET paused=2", &[])
                .unwrap();
        }
        drop(journal);
        assert!(
            Journal::open_with(
                &fixture.cipher,
                &fixture.directory,
                fixture.key.as_ref(),
                false
            )
            .is_err()
        );
    }
}
