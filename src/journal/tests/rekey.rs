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
        // Kill anywhere from mid-rekey to after its commit.
        crash_upgrade_at(&f, point, took * 2);
        let backup = f.directory.join("journal.db.pre-rekey");
        let [raw, legacy] = forms(&f, f.key.as_ref());
        assert!(raw.is_ok() != legacy.is_ok(), "point={point}");
        let raw_form = raw.is_ok();
        let db = raw.or(legacy).unwrap();
        assert_eq!(digest(&db), expected, "point={point}");
        drop(db);
        *tally.entry((point, raw_form)).or_insert(0) += 1;
        match point {
            "copied" => assert!(!raw_form && backup.exists()),
            "rekeyed" | "verified" => assert!(raw_form && backup.exists()),
            // Still the passphrase form: the copy must be there.
            _ => assert!(raw_form || backup.exists()),
        }
        let j = f.reopen();
        assert!(!j.db.legacy_key() && !backup.exists(), "point={point}");
        assert_eq!(digest(&j.db), expected);
        drop(j);
        assert!(matches!(forms(&f, f.key.as_ref()), [Ok(_), Err(e)] if e == "sqlite_query_26"));
        scan_encrypted(&f.directory, CANARY.as_bytes());
    }
    eprintln!("rekey crash outcomes (point, raw_form): {tally:?}");
}

#[test]
fn pre_rekey_copy_is_kept_until_a_verified_raw_reopen() {
    let f = Fixture::new();
    let (expected, _) = legacy_journal(&f, 2);
    crash_upgrade_at(&f, "rekeyed", std::time::Duration::ZERO);
    let backup = f.directory.join("journal.db.pre-rekey");
    assert_eq!(
        fs::metadata(&backup).unwrap().permissions().mode() & 0o777,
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
    assert!(backup.exists());
    drop(reader);
    // The copy is the pre-rekey store, still in the passphrase form.
    let probe = f.directory.join("probe.db");
    fs::copy(&backup, &probe).unwrap();
    let old = f
        .cipher
        .open_as(&probe, f.key.as_ref(), false, false)
        .unwrap();
    assert_eq!(digest(&old), expected);
    drop(old);
    let j = f.reopen();
    assert!(!backup.exists() && !j.db.legacy_key());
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
fn main_passphrase_fixture_upgrades_key_then_schema() {
    let f = Fixture::new();
    fs::create_dir(&f.directory).unwrap();
    let path = f.directory.join("journal.db");
    fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/journal-format2-passphrase.db"
        ),
        &path,
    )
    .unwrap();
    File::create(f.directory.join("writer.lock")).unwrap();
    let key = Zeroizing::new(FIXTURE_KEY);
    assert!(
        matches!(f.cipher.open_as(&path, key.as_ref(), false, true), Err(e) if e == "sqlite_query_26")
    );
    let j = Journal::open_with(&f.cipher, &f.directory, key.as_ref(), false).unwrap();
    assert!(!j.db.legacy_key());
    assert_eq!(
        j.db.scalar(
            "SELECT value FROM schema_meta WHERE key='schema_version'",
            &[]
        )
        .unwrap(),
        Cell::Text("3".into())
    );
    assert_eq!(
        (count(&j, "observations"), count(&j, "text_search")),
        (1, 1)
    );
    drop(j);
    assert!(!f.directory.join("journal.db.pre-rekey").exists());
    assert!(matches!(forms(&f, key.as_ref()), [Ok(_), Err(e)] if e == "sqlite_query_26"));
    scan_encrypted(&f.directory, CANARY.as_bytes());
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
