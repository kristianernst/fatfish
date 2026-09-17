use super::*;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::process::{Command, Stdio};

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

fn child_exclusive_code(directory: &Path) -> i32 {
    let mut cmd = Command::new("python3");
    cmd.args([
        "-c",
        "import fcntl,os,sys\nfd=os.open(sys.argv[1],os.O_RDWR)\ntry:\n fcntl.lockf(fd,fcntl.LOCK_EX|fcntl.LOCK_NB)\n sys.exit(0)\nexcept BlockingIOError:\n sys.exit(2)\nexcept OSError as e:\n sys.exit(3 if e.errno==9 else 2)",
        directory.join("journal.db").to_str().unwrap(),
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    super::cloexec_inherited(&mut cmd);
    cmd.status().unwrap().code().unwrap_or(-1)
}

fn child_took_exclusive(directory: &Path) -> bool {
    child_exclusive_code(directory) == 0
}

fn assert_exclusive_blocked(directory: &Path) {
    let code = child_exclusive_code(directory);
    assert_ne!(code, 0, "child took exclusive");
    assert_ne!(code, 3, "F_WRLCK EBADF — oracle fd is not writable");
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
    assert!(
        Journal::create(
            Path::new("/workspace/no-sqlcipher-bra62.so"),
            &fixture.directory,
            fixture.key.as_ref()
        )
        .is_err()
    );
    assert!(!fixture.directory.exists());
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
    assert!(fixture.reopen().is_paused());
}

#[test]
fn rejected_reopen_preserves_live_writer_locks() {
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    let submission = submitted(&journal, CANARY, "personal", DATE, false);
    register(&mut journal, &submission);
    commit(&mut journal, submission);
    assert_exclusive_blocked(&fixture.directory);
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
    assert_exclusive_blocked(&fixture.directory);
}

#[test]
fn unlocked_journal_allows_writable_exclusive_lock() {
    let fixture = Fixture::new();
    drop(fixture.create());
    assert!(
        child_took_exclusive(&fixture.directory),
        "writable exclusive lock must succeed on an unlocked journal"
    );
}

#[test]
fn rejected_reopen_does_not_probe_when_lock_file_unreadable() {
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    let submission = submitted(&journal, CANARY, "personal", DATE, false);
    register(&mut journal, &submission);
    commit(&mut journal, submission);
    assert_exclusive_blocked(&fixture.directory);
    let lock = fixture.directory.join("writer.lock");
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o000)).unwrap();
    // Probe-on-lock-open-fail would File::open journal.db and drop POSIX locks.
    assert_eq!(
        open_err(&fixture, fixture.key.as_ref(), false),
        "journal_file_unavailable_no_reset"
    );
    assert_exclusive_blocked(&fixture.directory);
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
    let live = |_: &SourceId, _: Epochs| {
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
