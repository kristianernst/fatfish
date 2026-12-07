//! Format-6 snapshot, read-only dry-run, WAL recovery, newer-format blocking, and raw-key KDF tests.
use super::*;
use crate::clock::ManualClock;

fn snapshot_dir(directory: &Path) -> BTreeMap<std::ffi::OsString, Vec<u8>> {
    fs::read_dir(directory)
        .unwrap()
        .map(|e| e.unwrap())
        .map(|e| (e.file_name(), fs::read(e.path()).unwrap()))
        .collect()
}

fn scalar(db: &Connection, sql: &str) -> Cell {
    db.scalar(sql, &[]).unwrap()
}

fn never_expire(db: &Connection) {
    for table in ["observation_payloads", "observations"] {
        db.execute(
            &format!("UPDATE {table} SET expires_at_utc='2099-01-01T00:00:00.000000000Z'"),
            &[],
        )
        .unwrap();
    }
}

fn days(n: u64) -> Box<dyn WallClock> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    Box::new(ManualClock::new(now + n * 86_400 * 1_000_000_000))
}

fn open_on(f: &Fixture, day: u64) -> Result<Journal, String> {
    Journal::open_clocked(
        &f.cipher,
        &f.directory,
        f.key.as_ref(),
        false,
        Some(days(day)),
        None,
    )
}

fn store_state(f: &Fixture) -> Vec<Option<(u64, String)>> {
    use sha2::Digest;
    ["journal.db", "journal.db-wal", "journal.db-shm"]
        .iter()
        .map(|name| {
            fs::read(f.directory.join(name)).ok().map(|b| {
                let digest = Sha256::digest(&b);
                (
                    b.len() as u64,
                    digest.iter().map(|x| format!("{x:02x}")).collect(),
                )
            })
        })
        .collect()
}

#[test]
fn hot_wal_crash_child() {
    let Ok(directory) = std::env::var("FATFISH_SNAPSHOT_CRASH_DIRECTORY") else {
        return;
    };
    let mut key = Zeroizing::new([0u8; 32]);
    std::io::stdin().read_exact(key.as_mut_slice()).unwrap();
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let path = Path::new(&directory).join("journal.db");
    let db = cipher.open(&path, key.as_ref(), false).unwrap();
    db.execute("CREATE TABLE IF NOT EXISTS filler(b BLOB NOT NULL)", &[])
        .unwrap();
    db.execute("INSERT INTO filler VALUES(x'7761')", &[])
        .unwrap();
    kill_test_process();
}

fn leave_hot_wal(f: &Fixture) {
    let dir = f.directory.to_str().unwrap();
    spawn_crash_child(
        "journal::tests::snapshot::hot_wal_crash_child",
        &[("FATFISH_SNAPSHOT_CRASH_DIRECTORY", dir)],
        f.key.as_ref(),
    );
}

#[test]
fn newer_journal_is_blocked_with_the_upgrade_line() {
    let f = Fixture::new();
    f.create()
        .db
        .execute(
            "UPDATE schema_meta SET value='7' WHERE key='schema_version'",
            &[],
        )
        .unwrap();
    let before = snapshot_dir(&f.directory);
    let Err(code) = Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false) else {
        panic!("opened")
    };
    assert_eq!(
        (code.as_str(), exit_code(&code)),
        ("journal_schema_version_blocked", Some(2))
    );
    let stored = stored_format_with(&f.cipher, &f.directory, f.key.as_ref()).unwrap();
    // Read-only through the snapshot: no -wal or -shm is created, nothing changes.
    assert_eq!(snapshot_dir(&f.directory), before);
    assert_eq!(
        newer_format_line(&stored).as_deref(),
        Some("Journal format 7 is newer than this build. Upgrade fatfish")
    );
    for other in ["6", "5", "4", "3", "2", "07", "+7", "", "x"] {
        assert_eq!(newer_format_line(other), None, "{other}");
    }
    assert_eq!(exit_code("journal_snapshot_unavailable"), Some(2));
    assert_eq!(exit_code("journal_writer_already_open"), None);
}

/// `recover` (`fatfish init`) checks the format read-only first: a newer store with WAL
/// frames is refused and `journal.db`, `-wal` and `-shm` stay byte-identical. With its index
/// the format is read through the WAL (here it lives only there); without one, from the main
/// file (here format 7 is checkpointed, and later frames follow).
#[test]
fn recover_refuses_a_newer_format_before_any_wal_write() {
    for index in [true, false] {
        let live = Fixture::new();
        let mut j = live.create();
        let newer = "UPDATE schema_meta SET value='7' WHERE key='schema_version'";
        j.db.execute(newer, &[]).unwrap();
        if !index {
            assert!(j.checkpoint().unwrap());
            j.db.execute("CREATE TABLE filler(b BLOB NOT NULL)", &[])
                .unwrap();
        }
        // The live files, copied while the writer holds them, as a killed writer leaves them.
        let mut f = Fixture::new();
        f.key = live.key.clone();
        fs::create_dir(&f.directory).unwrap();
        File::create(f.directory.join("writer.lock")).unwrap();
        let names: &[&str] = if index {
            &["journal.db", "journal.db-wal", "journal.db-shm"]
        } else {
            &["journal.db", "journal.db-wal"]
        };
        for name in names {
            fs::copy(live.directory.join(name), f.directory.join(name)).unwrap();
        }
        drop(j);
        let wal = fs::metadata(f.directory.join("journal.db-wal")).unwrap();
        assert!(wal.len() > 0, "index={index}");
        let before = snapshot_dir(&f.directory);
        assert_eq!(
            recover(&f.directory, f.key.as_ref()).err().as_deref(),
            Some("journal_schema_version_blocked"),
            "index={index}"
        );
        assert_eq!(snapshot_dir(&f.directory), before, "index={index}");
    }
}

/// Guards against KDF stretching coming back. Pins that new stores refuse the passphrase
/// form and compares raw opens against one PBKDF2 passphrase attempt on the same host.
#[test]
fn raw_key_opens_skip_kdf_stretching() {
    let f = Fixture::new();
    drop(f.create());
    let path = f.directory.join("journal.db");
    let start = Instant::now();
    let refused = f.cipher.open_passphrase_for_test(&path, f.key.as_ref());
    let stretched = start.elapsed();
    assert_eq!(refused.err().as_deref(), Some("sqlite_query_26"));
    let fastest = (0..3)
        .map(|_| {
            let start = Instant::now();
            assert!(f.cipher.open(&path, f.key.as_ref(), false).is_ok());
            start.elapsed()
        })
        .min()
        .unwrap();
    assert!(
        fastest * 2 < stretched,
        "raw {fastest:?} vs passphrase {stretched:?}"
    );
}

#[test]
fn a_dry_run_reads_without_writing() {
    let all = Forget::Workspace(workspace());
    let preview = |f: &Fixture| {
        let s = Snapshot::open_with(&f.cipher, &f.directory, f.key.as_ref(), days(0)).unwrap();
        s.preview_forget(&all).unwrap().0
    };
    // A closed, checkpointed Format 6 store, one of its two rows expired.
    let f = Fixture::new();
    let mut j = f.create();
    let mut ids = Vec::new();
    for i in 0..2 {
        let s = submitted(&j, &format!("{CANARY}{i}"), "personal", DATE, false);
        register(&mut j, &s);
        ids.push(commit(&mut j, s).0);
    }
    for table in ["observation_payloads", "observations"] {
        j.db.execute(
            &format!("UPDATE {table} SET expires_at_utc='2026-01-01T00:00:00.000000000Z' WHERE observation_id=?1"),
            &[Param::Text(&ids[0])],
        )
        .unwrap();
        // The other row's 30 days from DATE ran out on 2026-10-15; keep it past days(0).
        j.db.execute(
            &format!("UPDATE {table} SET expires_at_utc='2099-01-01T00:00:00.000000000Z' WHERE observation_id=?1"),
            &[Param::Text(&ids[1])],
        )
        .unwrap();
    }
    drop(j);
    let (before, dir) = (store_state(&f), snapshot_dir(&f.directory));
    assert_eq!(before[1..], [None, None], "closed and checkpointed");
    assert_eq!(preview(&f), 1);
    assert_eq!(store_state(&f), before);
    assert_eq!(snapshot_dir(&f.directory), dir);
    // A live WAL, left by a writer killed after a commit.
    leave_hot_wal(&f);
    let (before, dir) = (store_state(&f), snapshot_dir(&f.directory));
    assert!(
        before[1].as_ref().is_some_and(|(len, _)| *len > 0),
        "live WAL"
    );
    let s = Snapshot::open_with(&f.cipher, &f.directory, f.key.as_ref(), days(0)).unwrap();
    assert_eq!(s.preview_forget(&all).unwrap().0, 1);
    // The WAL's frames are read: the table the killed writer made lives only there.
    assert_eq!(
        scalar(&s.db, "SELECT count(*) FROM filler"),
        Cell::Integer(1)
    );
    drop(s);
    assert_eq!(store_state(&f), before);
    assert_eq!(snapshot_dir(&f.directory), dir);
    // The same WAL without its -shm: readonly_shm can't rebuild the index, so the view is
    // refused by name and nothing is written. A writer's open recovers it.
    fs::remove_file(f.directory.join("journal.db-shm")).unwrap();
    let (before, dir) = (store_state(&f), snapshot_dir(&f.directory));
    let refused = Snapshot::open_with(&f.cipher, &f.directory, f.key.as_ref(), days(0)).err();
    assert_eq!(refused.as_deref(), Some("journal_snapshot_unavailable"));
    assert_eq!(refused.as_deref().and_then(exit_code), Some(2));
    assert_eq!(store_state(&f), before);
    assert_eq!(snapshot_dir(&f.directory), dir);
    drop(f.reopen());
    assert_eq!(preview(&f), 1);
}

#[test]
fn a_dry_run_matches_as_the_forget_does() {
    type Case = (
        &'static str,
        &'static [i64],
        &'static [i64],
        u64,
        (u64, u64),
    );
    let cases: [Case; 6] = [
        ("gaps only", &[], &[0], 0, (0, 1)),
        ("item only", &[30], &[], 0, (1, 0)),
        ("a due item only", &[2], &[], 3, (0, 0)),
        ("a due gap only", &[], &[-6], 1, (0, 0)),
        ("mixed", &[30, 2], &[0, -6], 3, (1, 1)),
        ("nothing", &[], &[], 0, (0, 0)),
    ];
    for (case, items, gaps, day, forgot) in cases {
        let f = Fixture::new();
        let mut j = f.create();
        for (i, item_days) in items.iter().enumerate() {
            let s = submitted(&j, &format!("{CANARY}{i}"), "personal", DATE, false);
            register(&mut j, &s);
            let (id, _) = commit(&mut j, s);
            let at = format_utc(OffsetDateTime::now_utc() + Duration::days(*item_days));
            for table in ["observation_payloads", "observations"] {
                j.db.execute(
                    &format!("UPDATE {table} SET expires_at_utc=?1 WHERE observation_id=?2"),
                    &[Param::Text(&at), Param::Text(&id)],
                )
                .unwrap();
            }
        }
        for (i, end) in gaps.iter().enumerate() {
            let at = format_utc(OffsetDateTime::now_utc() + Duration::days(*end));
            j.db.execute(
                "INSERT INTO coverage_gaps VALUES(?1,'d1',?2,?2,'paused','all',NULL)",
                &[Param::Text(&format!("gap{i}")), Param::Text(&at)],
            )
            .unwrap();
        }
        drop(j);
        let s = Snapshot::open_with(&f.cipher, &f.directory, f.key.as_ref(), days(day)).unwrap();
        let (n, g, _, _) = s.preview_forget(&Forget::All).unwrap();
        drop(s);
        let mut j = open_on(&f, day).unwrap();
        let (n_real, g_real) = j.forget_counted(&Forget::All, || Ok(())).unwrap();
        assert_eq!((n, g), forgot, "{case}: dry run");
        assert_eq!((n_real, g_real), forgot, "{case}");
    }
}

#[test]
fn a_dry_run_and_a_writer_exclude_each_other() {
    // immutable=1 is safe only because no writer can run beside the view: both take the
    // writer lock.
    let f = Fixture::new();
    drop(f.create());
    let view = || Snapshot::open_with(&f.cipher, &f.directory, f.key.as_ref(), days(0));
    let s = view().unwrap();
    let busy = Some("journal_writer_already_open");
    assert_eq!(open_on(&f, 0).err().as_deref(), busy);
    drop(s);
    let j = open_on(&f, 0).unwrap();
    assert_eq!(view().err().as_deref(), busy);
    drop(j);
    assert!(view().is_ok());
}

#[test]
fn a_dry_run_reads_a_journal_under_an_odd_path() {
    // Only %, ? and # must be percent-encoded in the file: URI, or SQLite reads them as an
    // escape, the query or the fragment and opens another path or none. Space and non-ASCII
    // pass through as they are; encoding them too is harmless.
    let parent = Fixture::new();
    fs::create_dir(&parent.directory).unwrap();
    let f = Fixture {
        directory: parent.directory.join("a b%25?#é"),
        cipher: VerifiedCipher::test_fixture().unwrap(),
        key: crate::storage::host::random_key().unwrap(),
    };
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    commit(&mut j, s);
    // Its 30 days from DATE ran out on 2026-10-15; the views below read on days(0).
    never_expire(&j.db);
    drop(j);
    let all = Forget::Workspace(workspace());
    let main = f.directory.join("journal.db").to_str().unwrap().to_owned();
    let names = || -> Vec<_> {
        let entries = fs::read_dir(&parent.directory).unwrap();
        entries.map(|e| e.unwrap().file_name()).collect()
    };
    // Closed and checkpointed (immutable=1), then a live WAL (readonly_shm=1).
    for hot in [false, true] {
        if hot {
            leave_hot_wal(&f);
        }
        let (before, dir, beside) = (store_state(&f), snapshot_dir(&f.directory), names());
        assert_eq!(before[1].is_some(), hot, "{before:?}");
        let s = Snapshot::open_with(&f.cipher, &f.directory, f.key.as_ref(), days(0)).unwrap();
        assert_eq!(s.preview_forget(&all).unwrap().0, 1, "hot={hot}");
        let file = "SELECT file FROM pragma_database_list WHERE name='main'";
        assert_eq!(scalar(&s.db, file), Cell::Text(main.clone()));
        if hot {
            // The WAL's frames are read: the killed writer's table lives only there.
            let filler = scalar(&s.db, "SELECT count(*) FROM filler");
            assert_eq!(filler, Cell::Integer(1));
        }
        drop(s);
        assert_eq!(store_state(&f), before, "hot={hot}");
        assert_eq!(snapshot_dir(&f.directory), dir, "hot={hot}");
        // Nothing beside the journal directory either.
        assert_eq!(names(), beside, "hot={hot}");
    }
}
