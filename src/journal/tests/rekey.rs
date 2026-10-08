use super::*;
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::process::Stdio;

/// Synthetic key of tests/fixtures/journal-format2-passphrase.db, made by main
/// at c252deb4 (passphrase form, format 2): one committed CANARY observation.
const FIXTURE_KEY: [u8; 32] = [0x42; 32];
const DIGEST: &str = "SELECT (SELECT count(*) FROM observations) || ':' || (SELECT count(*) FROM text_search) || ':' || (SELECT count(*) || ':' || ifnull(sum(length(b)), 0) || ':' || ifnull(group_concat(hex(substr(b, 1, 8)), ''), '') FROM filler)";

/// Test-only crash hook in `upgrade_store`; inert unless a crash child set it.
pub(in crate::journal) fn crash_point(point: &str) {
    let Ok(want) = std::env::var("FATFISH_REKEY_CRASH") else {
        return;
    };
    if want == point {
        kill_test_process();
    }
    if want == "mid_rekey" && point == "rekey" {
        let window: u64 = std::env::var("FATFISH_REKEY_WINDOW_US")
            .unwrap()
            .parse()
            .unwrap();
        let random = crate::storage::host::random_key().unwrap();
        let delay = u64::from(u32::from_le_bytes([
            random[0], random[1], random[2], random[3],
        ])) % window;
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_micros(delay));
            kill_test_process();
        });
    }
}

fn digest(db: &Connection) -> Cell {
    db.scalar(DIGEST, &[]).unwrap()
}

/// A journal re-encrypted to the passphrase form main writes, with `rows` of 256 KiB
/// filler. Also returns how long a full-store raw rekey takes on this host.
fn legacy_journal(f: &Fixture, rows: i64) -> (Cell, std::time::Duration) {
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    commit(&mut j, s);
    j.db.execute("CREATE TABLE filler(b BLOB NOT NULL)", &[])
        .unwrap();
    j.db.execute(
        "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < ?1) INSERT INTO filler SELECT randomblob(262144) FROM n",
        &[Param::Integer(rows)],
    )
    .unwrap();
    let expected = digest(&j.db);
    drop(j);
    let path = f.directory.join("journal.db");
    let db = f.cipher.open(&path, f.key.as_ref(), false).unwrap();
    // Raw to raw costs what the upgrade costs, without a KDF for the new key.
    let start = Instant::now();
    db.rekey(f.key.as_ref(), true).unwrap();
    let took = start.elapsed();
    db.rekey(f.key.as_ref(), false).unwrap();
    drop(db);
    assert!(
        f.cipher
            .open(&path, f.key.as_ref(), false)
            .unwrap()
            .legacy_key()
    );
    (expected, took)
}

fn forms(f: &Fixture, key: &[u8]) -> [Result<Connection, String>; 2] {
    let path = f.directory.join("journal.db");
    [true, false].map(|raw| f.cipher.open_as(&path, key, false, raw))
}

fn snapshot(directory: &Path) -> BTreeMap<std::ffi::OsString, Vec<u8>> {
    fs::read_dir(directory)
        .unwrap()
        .map(|e| e.unwrap())
        .map(|e| (e.file_name(), fs::read(e.path()).unwrap()))
        .collect()
}

fn copy(f: &Fixture) -> PathBuf {
    f.directory.join("journal.pre-upgrade.db")
}

fn scalar(db: &Connection, sql: &str) -> Cell {
    db.scalar(sql, &[]).unwrap()
}

const VERSION: &str = "SELECT value FROM schema_meta WHERE key='schema_version'";

/// The frozen store main wrote, under its synthetic key.
fn main_fixture() -> Fixture {
    let mut f = Fixture::new();
    f.key = Zeroizing::new(FIXTURE_KEY);
    fs::create_dir(&f.directory).unwrap();
    fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/journal-format2-passphrase.db"
        ),
        f.directory.join("journal.db"),
    )
    .unwrap();
    File::create(f.directory.join("writer.lock")).unwrap();
    f
}

/// The documented restore: move the journal aside, rename the copy into place.
/// Returns the restored store, which opens only in the passphrase form.
fn restore(f: &Fixture) -> Connection {
    let path = f.directory.join("journal.db");
    fs::rename(&path, f.directory.join("journal.db.aside")).unwrap();
    fs::rename(copy(f), &path).unwrap();
    let [Err(e), Ok(old)] = forms(f, f.key.as_ref()) else {
        panic!("restored store is not in the passphrase form")
    };
    assert_eq!(e, "sqlite_query_26");
    assert_eq!(scalar(&old, "PRAGMA quick_check"), Cell::Text("ok".into()));
    old
}

#[test]
fn rekey_crash_child() {
    let Ok(directory) = std::env::var("FATFISH_REKEY_DIRECTORY") else {
        return;
    };
    let mut key = Zeroizing::new([0u8; 32]);
    std::io::stdin().read_exact(key.as_mut_slice()).unwrap();
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let _ = Journal::open_with(&cipher, Path::new(&directory), key.as_ref(), false);
    kill_test_process();
}

fn crash_upgrade_at(f: &Fixture, point: &str, window: std::time::Duration) {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "--exact",
        "journal::tests::rekey::rekey_crash_child",
        "--nocapture",
        "--test-threads=1",
    ])
    .env("FATFISH_REKEY_DIRECTORY", &f.directory)
    .env("FATFISH_REKEY_CRASH", point)
    .env(
        "FATFISH_REKEY_WINDOW_US",
        (window.as_micros() + 1).to_string(),
    )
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
}

#[test]
fn crash_mid_rekey_opens_in_exactly_one_form_with_data_intact() {
    let points = ["copied", "rekeyed", "verified"];
    let mut tally = BTreeMap::new();
    for point in points
        .into_iter()
        .chain(std::iter::repeat_n("mid_rekey", 8))
    {
        let f = Fixture::new();
        let (expected, took) = legacy_journal(&f, 8);
        let original = fs::read(f.directory.join("journal.db")).unwrap();
        // Kill anywhere from mid-rekey to after its commit.
        crash_upgrade_at(&f, point, took * 2);
        let (copy, pending) = (copy(&f), f.directory.join("journal.rekey-pending"));
        let [raw, legacy] = forms(&f, f.key.as_ref());
        assert!(raw.is_ok() != legacy.is_ok(), "point={point}");
        let raw_form = raw.is_ok();
        let db = raw.or(legacy).unwrap();
        assert_eq!(digest(&db), expected, "point={point}");
        drop(db);
        *tally.entry((point, raw_form)).or_insert(0) += 1;
        assert_eq!(fs::read(&copy).unwrap(), original, "point={point}");
        match point {
            "copied" => assert!(!raw_form && !pending.exists()),
            "rekeyed" | "verified" => assert!(raw_form && pending.exists()),
            // A kill late in the window may land after verification.
            _ => assert!(raw_form || pending.exists()),
        }
        let j = f.reopen();
        assert!(!j.db.legacy_key() && !pending.exists(), "point={point}");
        assert_eq!(digest(&j.db), expected);
        drop(j);
        assert_eq!(fs::read(&copy).unwrap(), original, "point={point}");
        assert!(matches!(forms(&f, f.key.as_ref()), [Ok(_), Err(e)] if e == "sqlite_query_26"));
        scan_encrypted(&f.directory, CANARY.as_bytes());
    }
    eprintln!("rekey crash outcomes (point, raw_form): {tally:?}");
}

#[test]
fn rekey_is_verified_before_success_and_the_copy_is_kept() {
    let f = Fixture::new();
    let (expected, _) = legacy_journal(&f, 2);
    crash_upgrade_at(&f, "rekeyed", std::time::Duration::ZERO);
    let pending = f.directory.join("journal.rekey-pending");
    assert_eq!(
        fs::metadata(copy(&f)).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // A live reader blocks the TRUNCATE checkpoint, so verification cannot finish.
    let [Ok(reader), Err(_)] = forms(&f, f.key.as_ref()) else {
        panic!("not raw")
    };
    // Closing the rekey connection already folded its WAL in; put a frame back.
    reader.execute("PRAGMA user_version=7", &[]).unwrap();
    reader.execute("BEGIN", &[]).unwrap();
    digest(&reader);
    assert!(
        matches!(Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false), Err(e) if e == "rekey_failed")
    );
    assert!(pending.exists());
    drop(reader);
    // The copy is the pre-upgrade store, still in the passphrase form.
    let probe = f.directory.join("probe.db");
    fs::copy(copy(&f), &probe).unwrap();
    let old = f
        .cipher
        .open_as(&probe, f.key.as_ref(), false, false)
        .unwrap();
    assert_eq!(digest(&old), expected);
    drop(old);
    let j = f.reopen();
    assert!(!pending.exists() && copy(&f).exists() && !j.db.legacy_key());
    assert_eq!(digest(&j.db), expected);
}

#[test]
fn wrong_raw_key_and_wrong_passphrase_fail_closed() {
    for legacy in [true, false] {
        let f = Fixture::new();
        legacy_journal(&f, 0);
        if !legacy {
            drop(f.reopen());
        }
        let mut wrong = Zeroizing::new(*f.key);
        wrong[0] ^= 1;
        let before = snapshot(&f.directory);
        assert!(
            matches!(forms(&f, wrong.as_ref()), [Err(a), Err(b)] if a == "sqlite_query_26" && b == "sqlite_query_26")
        );
        assert!(
            matches!(Journal::open_with(&f.cipher, &f.directory, wrong.as_ref(), false), Err(e) if e == "sqlite_query_26")
        );
        assert_eq!(snapshot(&f.directory), before, "legacy={legacy}");
        assert!(!f.reopen().db.legacy_key());
    }
}

#[test]
fn main_passphrase_fixture_upgrades_key_then_schema_and_restores() {
    let f = main_fixture();
    let path = f.directory.join("journal.db");
    let original = fs::read(&path).unwrap();
    assert!(
        matches!(f.cipher.open_as(&path, f.key.as_ref(), false, true), Err(e) if e == "sqlite_query_26")
    );
    let j = f.reopen();
    assert!(!j.db.legacy_key());
    assert_eq!(scalar(&j.db, VERSION), Cell::Text("3".into()));
    assert_eq!(
        (count(&j, "observations"), count(&j, "text_search")),
        (1, 1)
    );
    drop(j);
    assert!(matches!(forms(&f, f.key.as_ref()), [Ok(_), Err(e)] if e == "sqlite_query_26"));
    scan_encrypted(&f.directory, CANARY.as_bytes());
    // One copy before both steps; restoring it gives main's store back.
    assert_eq!(fs::read(copy(&f)).unwrap(), original);
    let old = restore(&f);
    assert_eq!(scalar(&old, VERSION), Cell::Text("2".into()));
    assert_eq!(
        scalar(&old, "SELECT count(*) FROM observations"),
        Cell::Integer(1)
    );
}

#[test]
fn failed_migration_exits_2_behind_a_restorable_copy() {
    let f = main_fixture();
    let [_, Ok(db)] = forms(&f, f.key.as_ref()) else {
        panic!("not the passphrase form")
    };
    db.execute("PRAGMA foreign_keys=OFF", &[]).unwrap();
    db.execute(
        "INSERT INTO sources VALUES('orphan','nowhere','native','{}')",
        &[],
    )
    .unwrap();
    drop(db);
    let original = fs::read(f.directory.join("journal.db")).unwrap();
    let Err(code) = Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false) else {
        panic!("migrated")
    };
    assert_eq!(
        (code.as_str(), exit_code(&code)),
        ("journal_migration_failed", Some(2))
    );
    // The key step committed, so only the copy still opens in the old build.
    assert_eq!(fs::read(copy(&f)).unwrap(), original);
    assert_eq!(scalar(&restore(&f), VERSION), Cell::Text("2".into()));
}

#[test]
fn pre_upgrade_copy_is_written_once_and_never_overwritten() {
    let f = Fixture::new();
    legacy_journal(&f, 0);
    let path = f.directory.join("journal.db");
    let original = fs::read(&path).unwrap();
    drop(f.reopen());
    // Another passphrase-form store needing an upgrade keeps the first copy.
    f.cipher
        .open(&path, f.key.as_ref(), false)
        .unwrap()
        .rekey(f.key.as_ref(), false)
        .unwrap();
    assert!(fs::read(&path).unwrap() != original);
    assert!(!f.reopen().db.legacy_key());
    assert_eq!(fs::read(copy(&f)).unwrap(), original);
    assert!(!f.directory.join("journal.pre-upgrade.db.partial").exists());
    // A current store needs no upgrade and gets no copy.
    let fresh = Fixture::new();
    drop(fresh.create());
    drop(fresh.reopen());
    assert!(!copy(&fresh).exists());
}

#[test]
fn pre_upgrade_copy_expires_after_30_days_and_forget_removes_it() {
    let f = Fixture::new();
    legacy_journal(&f, 0);
    let mut j = f.reopen();
    let written = OffsetDateTime::parse("2026-09-15T00:00:00Z", &Rfc3339).unwrap();
    File::options()
        .write(true)
        .open(copy(&f))
        .unwrap()
        .set_modified(written.into())
        .unwrap();
    j.expire("2026-10-14T23:59:59Z").unwrap();
    assert!(copy(&f).exists());
    j.expire("2026-10-15T00:00:00Z").unwrap();
    assert!(!copy(&f).exists());
    drop(j);

    let f = Fixture::new();
    legacy_journal(&f, 0);
    let mut j = f.reopen();
    assert!(copy(&f).exists());
    j.forget(
        &Forget::Workspace(WorkspaceId::parse("nowhere").unwrap()),
        || Ok(()),
    )
    .unwrap();
    assert!(!copy(&f).exists());
}

#[test]
fn newer_journal_is_blocked_with_the_upgrade_line() {
    let f = Fixture::new();
    f.create()
        .db
        .execute(
            "UPDATE schema_meta SET value='4' WHERE key='schema_version'",
            &[],
        )
        .unwrap();
    let before = snapshot(&f.directory);
    let Err(code) = Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false) else {
        panic!("opened")
    };
    assert_eq!(
        (code.as_str(), exit_code(&code)),
        ("journal_schema_version_blocked", Some(2))
    );
    let stored = stored_format_with(&f.cipher, &f.directory, f.key.as_ref()).unwrap();
    assert_eq!(snapshot(&f.directory), before);
    assert_eq!(
        newer_format_line(&stored).as_deref(),
        Some("Journal format 4 is newer than this build. Upgrade fatfish")
    );
    for other in ["3", "2", "04", "+4", "", "x"] {
        assert_eq!(newer_format_line(other), None, "{other}");
    }
    assert_eq!(exit_code("rekey_failed"), None);
}

/// Guards against KDF stretching coming back. Wall-clock alone is flaky on a
/// loaded debug host, so this pins the form (new stores refuse the passphrase
/// form) and compares raw opens against one PBKDF2 open on the same host.
#[test]
fn raw_key_opens_skip_kdf_stretching() {
    let f = Fixture::new();
    drop(f.create());
    let path = f.directory.join("journal.db");
    let time = |raw| {
        let start = Instant::now();
        let opened = f.cipher.open_as(&path, f.key.as_ref(), false, raw);
        (start.elapsed(), opened.map(|db| db.legacy_key()))
    };
    let (stretched, refused) = time(false);
    assert_eq!(refused, Err("sqlite_query_26".into()));
    let fastest = (0..3)
        .map(|_| time(true))
        .map(|(t, opened)| {
            assert_eq!(opened, Ok(false));
            t
        })
        .min()
        .unwrap();
    assert!(
        fastest * 5 < stretched,
        "raw {fastest:?} vs passphrase {stretched:?}"
    );
}
