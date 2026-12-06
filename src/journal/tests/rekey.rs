use super::*;
use crate::policy::clock::ManualClock;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::ExitStatusExt;
use std::process::Stdio;
use std::time::SystemTime;

/// Synthetic key of tests/fixtures/journal-format2-passphrase.db, made by main
/// at c252deb4 (passphrase form, format 2): one committed CANARY observation.
const FIXTURE_KEY: [u8; 32] = [0x42; 32];
const DIGEST: &str = "SELECT (SELECT count(*) FROM observations) || ':' || (SELECT count(*) FROM text_search) || ':' || (SELECT count(*) || ':' || ifnull(sum(length(b)), 0) || ':' || ifnull(group_concat(hex(substr(b, 1, 8)), ''), '') FROM filler)";

thread_local! {
    static DISK: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    static FAIL_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FAIL_COPY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FAIL_RESTAMP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FAIL_UNLINK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static MARKER_SYNCS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static FAIL_EXPIRE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Test-only: restamping the copy fails after the store reached the current format.
pub(in crate::journal) fn restamp_fault() -> std::io::Result<()> {
    if FAIL_RESTAMP.get() {
        Err(std::io::ErrorKind::Other.into())
    } else {
        Ok(())
    }
}

/// Test-only: the expiry transaction fails after its first DELETE.
pub(in crate::journal) fn expire_fault() -> Result<(), String> {
    if FAIL_EXPIRE.get() {
        Err("expire_fault".into())
    } else {
        Ok(())
    }
}

/// Test-only: a marker unlink that fails, by unlinking a path that is not there.
pub(in crate::journal) fn unlink_target(marker: &Path) -> PathBuf {
    if FAIL_UNLINK.get() {
        marker.with_extension("missing")
    } else {
        marker.into()
    }
}

/// Test-only: counts directory syncs after the upgrade-pending marker is unlinked.
pub(in crate::journal) fn marker_synced() {
    MARKER_SYNCS.set(MARKER_SYNCS.get() + 1);
}

/// Test-only: the pre-upgrade copy fails once `.partial` is on disk.
pub(in crate::journal) fn copy_fault() -> std::io::Result<()> {
    if FAIL_COPY.get() {
        Err(std::io::ErrorKind::Other.into())
    } else {
        Ok(())
    }
}

/// Test-only: on a simulated disk of `DISK` bytes, free space is what the
/// journal directory leaves of it.
pub(in crate::journal) fn simulated_free(real: u64, directory: &Path) -> u64 {
    DISK.get().map_or(real, |disk| {
        disk.saturating_sub(directory_bytes(directory).unwrap())
    })
}

/// Test-only: a directory fsync that fails. On Linux the target opens and only the fsync fails
/// (procfs refuses it), so dropping a sync_all fails a test; elsewhere it is a path that is not
/// there.
pub(in crate::journal) fn sync_target(directory: &Path) -> PathBuf {
    match FAIL_SYNC.get() {
        true if cfg!(target_os = "linux") => "/proc".into(),
        true => directory.join("missing"),
        false => directory.into(),
    }
}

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
    never_expire(&j.db);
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

fn downgrade_format_3(db: &Connection) {
    db.execute("DROP TABLE IF EXISTS appshot_meta", &[])
        .unwrap();
    db.execute("DROP TABLE IF EXISTS embedding", &[]).unwrap();
    db.execute("DROP INDEX observations_by_workspace_sequence", &[])
        .unwrap();
    db.execute("DROP INDEX observations_by_source_locator", &[])
        .unwrap();
    db.execute("ALTER TABLE observations DROP COLUMN locator", &[])
        .unwrap();
    db.execute(
        "UPDATE schema_meta SET value='3' WHERE key='schema_version'",
        &[],
    )
    .unwrap();
}

/// Leaves a quiescent raw-key file at format 3. `broken` keeps `locator`, so format 4's
/// `ADD COLUMN` fails and the upgrade stops after the copy.
fn seal_format_3(j: &Journal, broken: bool) {
    if broken {
        j.db.execute("DROP TABLE IF EXISTS appshot_meta", &[])
            .unwrap();
        j.db.execute("DROP TABLE IF EXISTS embedding", &[]).unwrap();
        j.db.execute("DROP INDEX observations_by_workspace_sequence", &[])
            .unwrap();
        j.db.execute("DROP INDEX observations_by_source_locator", &[])
            .unwrap();
        j.db.execute(
            "UPDATE schema_meta SET value='3' WHERE key='schema_version'",
            &[],
        )
        .unwrap();
    } else {
        downgrade_format_3(&j.db);
    }
    assert!(super::super::checkpoint(&j.db).unwrap());
}

fn format3_journal(f: &Fixture, broken: bool) {
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    commit(&mut j, s);
    never_expire(&j.db);
    seal_format_3(&j, broken);
}

fn format3_rows(f: &Fixture, days: &[i64]) {
    let mut j = f.create();
    for (i, day) in days.iter().enumerate() {
        let s = submitted(&j, &format!("{CANARY}{i}"), "personal", DATE, false);
        register(&mut j, &s);
        let (id, _) = commit(&mut j, s);
        let at = format_utc(OffsetDateTime::now_utc() + Duration::days(*day));
        for table in ["observation_expiry", "observation_payloads"] {
            j.db.execute(
                &format!("UPDATE {table} SET expires_at_utc=?1 WHERE observation_id=?2"),
                &[Param::Text(&at), Param::Text(&id)],
            )
            .unwrap();
        }
    }
    seal_format_3(&j, false);
}

fn raw_open(f: &Fixture) -> Connection {
    f.cipher
        .open_as(&f.directory.join("journal.db"), f.key.as_ref(), false, true)
        .unwrap()
}

fn repair_format_3(db: &Connection) {
    db.execute("ALTER TABLE observations DROP COLUMN locator", &[])
        .unwrap();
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
/// Expire drops the copy whenever it deletes records, so fixtures that test the copy itself
/// keep their rows past any test clock.
fn never_expire(db: &Connection) {
    for table in ["observation_expiry", "observation_payloads"] {
        db.execute(
            &format!("UPDATE {table} SET expires_at_utc='2099-01-01T00:00:00.000000000Z'"),
            &[],
        )
        .unwrap();
    }
}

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
    let [_, Ok(db)] = forms(&f, f.key.as_ref()) else {
        panic!("not the passphrase form")
    };
    never_expire(&db);
    drop(db);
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
    if std::env::var("FATFISH_REKEY_CRASH").as_deref() == Ok("hot_wal") {
        let path = Path::new(&directory).join("journal.db");
        let db = cipher.open(&path, key.as_ref(), false).unwrap();
        db.execute("CREATE TABLE IF NOT EXISTS filler(b BLOB NOT NULL)", &[])
            .unwrap();
        db.execute("INSERT INTO filler VALUES(x'7761')", &[])
            .unwrap();
        kill_test_process();
    }
    // On the parent's day, when it passed one; otherwise on the cfg(test) system clock.
    let day = std::env::var("FATFISH_REKEY_DAY").map(|d| d.parse().unwrap());
    let _ = Journal::open_clocked(
        &cipher,
        Path::new(&directory),
        key.as_ref(),
        false,
        day.ok().and_then(days),
        None,
    );
    kill_test_process();
}

fn crash_upgrade_at(f: &Fixture, point: &str, window: std::time::Duration) {
    crash_upgrade_on(f, point, window, None);
}

/// Like `crash_upgrade_at`, with the child's journal on `days(day)`, the clock `open_on` uses.
fn crash_upgrade_on(f: &Fixture, point: &str, window: std::time::Duration, day: Option<u64>) {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    if let Some(day) = day {
        cmd.env("FATFISH_REKEY_DAY", day.to_string());
    }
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
    let points = ["partial", "copied", "rekey", "rekeyed", "verified"];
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
        let partial = f.directory.join("journal.pre-upgrade.db.partial");
        let [raw, legacy] = forms(&f, f.key.as_ref());
        assert!(raw.is_ok() != legacy.is_ok(), "point={point}");
        let raw_form = raw.is_ok();
        let db = raw.or(legacy).unwrap();
        assert_eq!(digest(&db), expected, "point={point}");
        drop(db);
        *tally.entry((point, raw_form)).or_insert(0) += 1;
        // The copy is renamed into place only once complete.
        if point == "partial" {
            assert!(!copy.exists() && partial.exists());
        } else {
            assert_eq!(fs::read(&copy).unwrap(), original, "point={point}");
        }
        match point {
            "partial" | "copied" => assert!(!raw_form && !pending.exists()),
            "rekey" => assert!(!raw_form && pending.exists()),
            "rekeyed" | "verified" => assert!(raw_form && pending.exists()),
            // A kill late in the window may land after verification.
            _ => assert!(raw_form || pending.exists()),
        }
        let marker = f.directory.join("journal.upgrade-pending");
        // A kill late in the window may land after the upgrade finished.
        if point != "mid_rekey" {
            assert_eq!(marker.exists(), point != "partial", "point={point}");
        }
        let j = f.reopen();
        assert!(
            !j.db.legacy_key() && !pending.exists() && !partial.exists() && !marker.exists(),
            "point={point}"
        );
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
        if legacy {
            legacy_journal(&f, 0);
        } else {
            drop(f.create());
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
    assert_eq!(scalar(&j.db, VERSION), Cell::Text(CURRENT_FORMAT.into()));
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

/// Main's store with an orphan row, so its schema step fails after the rekey.
fn orphan_fixture() -> Fixture {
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
    f
}

#[test]
fn failed_migration_exits_2_behind_a_restorable_copy() {
    let f = orphan_fixture();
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

/// `n` days from now, as an injected wall clock.
fn days(n: u64) -> Option<Box<dyn WallClock>> {
    let at = SystemTime::now() + std::time::Duration::from_secs(n * 86_400);
    let ns = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    Some(Box::new(ManualClock::new(ns as u64)))
}

fn open_on(f: &Fixture, day: u64) -> Result<Journal, String> {
    Journal::open_clocked(
        &f.cipher,
        &f.directory,
        f.key.as_ref(),
        false,
        days(day),
        None,
    )
}

#[test]
fn a_stuck_upgrade_keeps_its_copy_past_the_window() {
    // Stuck after the rekey commits: the schema step fails, a crash comes
    // first, or #130's build left a rekeyed format-2 store with no marker.
    for case in ["failed", "crash", "no_marker"] {
        let f = orphan_fixture();
        let original = fs::read(f.directory.join("journal.db")).unwrap();
        if case == "crash" {
            crash_upgrade_at(&f, "rekeyed", std::time::Duration::ZERO);
        }
        for n in [0, 8, 30] {
            if case == "no_marker" {
                let _ = fs::remove_file(f.directory.join("journal.upgrade-pending"));
            }
            let opened = open_on(&f, n);
            assert_eq!(opened.err().as_deref(), Some("journal_migration_failed"));
            assert_eq!(fs::read(copy(&f)).unwrap(), original, "{case} day={n}");
        }
        assert_eq!(scalar(&restore(&f), VERSION), Cell::Text("2".into()));
    }
}

#[test]
fn the_copy_window_restarts_when_the_upgrade_completes() {
    // With the marker, and without it as #130's build would leave the store.
    for marker in [true, false] {
        let f = Fixture::new();
        format3_journal(&f, true);
        let original = fs::read(f.directory.join("journal.db")).unwrap();
        assert!(open_on(&f, 0).is_err() && open_on(&f, 10).is_err());
        if !marker {
            fs::remove_file(f.directory.join("journal.upgrade-pending")).unwrap();
        }
        let db = raw_open(&f);
        repair_format_3(&db);
        drop(db);
        let mut j = open_on(&f, 10).unwrap();
        assert_eq!(fs::read(copy(&f)).unwrap(), original, "marker={marker}");
        let completed = j.clock.as_ref().unwrap().wall_ns();
        let at = |hours: u64| crate::runtime::sink::wall_utc(completed + hours * 3_600_000_000_000);
        j.expire(&at(7 * 24 - 1)).unwrap();
        assert!(copy(&f).exists(), "marker={marker}");
        j.expire(&at(7 * 24 + 1)).unwrap();
        assert!(!copy(&f).exists());
    }
    // Resumed with only the rekey verify left, and no step run on this open.
    let f = Fixture::new();
    legacy_journal(&f, 0);
    crash_upgrade_at(&f, "rekeyed", std::time::Duration::ZERO);
    drop(open_on(&f, 10).unwrap());
    assert!(copy(&f).exists());
}

#[test]
fn a_failed_restamp_after_the_upgrade_is_retried_on_the_next_open() {
    let f = Fixture::new();
    format3_journal(&f, true);
    let original = fs::read(f.directory.join("journal.db")).unwrap();
    let marker = f.directory.join("journal.upgrade-pending");
    assert!(open_on(&f, 0).is_err());
    let db = raw_open(&f);
    repair_format_3(&db);
    drop(db);
    let written = fs::metadata(copy(&f)).unwrap().modified().unwrap();
    // The store reaches format 4; only the restamp fails. That is no failed migration.
    FAIL_RESTAMP.set(true);
    let opened = open_on(&f, 10);
    FAIL_RESTAMP.set(false);
    let mut j = opened.unwrap();
    assert_eq!(scalar(&j.db, VERSION), Cell::Text(CURRENT_FORMAT.into()));
    assert!(marker.exists());
    assert_eq!(fs::metadata(copy(&f)).unwrap().modified().unwrap(), written);
    // The marker keeps the copy past its window until the restamp lands.
    let opened_at = j.clock.as_ref().unwrap().wall_ns();
    j.expire(&crate::runtime::sink::wall_utc(
        opened_at + 30 * 86_400_000_000_000,
    ))
    .unwrap();
    assert_eq!(fs::read(copy(&f)).unwrap(), original);
    drop(j);
    // The next open finishes: restamped from its clock, marker unlinked and synced.
    let syncs = MARKER_SYNCS.get();
    let mut j = open_on(&f, 11).unwrap();
    assert!(!marker.exists());
    assert_eq!(MARKER_SYNCS.get(), syncs + 1);
    let completed = j.clock.as_ref().unwrap().wall_ns();
    let stamped = fs::metadata(copy(&f))
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    assert!(
        completed.abs_diff(stamped) < 1_000_000_000,
        "{completed} {stamped}"
    );
    let at = |hours: u64| crate::runtime::sink::wall_utc(completed + hours * 3_600_000_000_000);
    j.expire(&at(7 * 24 - 1)).unwrap();
    assert!(copy(&f).exists());
    j.expire(&at(7 * 24 + 1)).unwrap();
    assert!(!copy(&f).exists());
}

#[test]
fn a_failed_marker_unlink_after_the_upgrade_is_retried_on_the_next_open() {
    let f = Fixture::new();
    format3_journal(&f, true);
    let original = fs::read(f.directory.join("journal.db")).unwrap();
    let marker = f.directory.join("journal.upgrade-pending");
    assert!(open_on(&f, 0).is_err());
    let db = raw_open(&f);
    repair_format_3(&db);
    drop(db);
    let inode = fs::metadata(copy(&f)).unwrap().ino();
    // The upgrade and the restamp land; only the marker unlink fails. The open succeeds.
    let syncs = MARKER_SYNCS.get();
    FAIL_UNLINK.set(true);
    let opened = open_on(&f, 10);
    FAIL_UNLINK.set(false);
    let j = opened.unwrap();
    assert_eq!(scalar(&j.db, VERSION), Cell::Text(CURRENT_FORMAT.into()));
    assert!(marker.exists());
    assert_eq!(MARKER_SYNCS.get(), syncs);
    assert!(j.inspect(&workspace()).unwrap().upgrade_marker_stuck);
    drop(j);
    // The next open verifies again and retries the unlink; the copy is never re-copied.
    let mut j = open_on(&f, 11).unwrap();
    assert_eq!(scalar(&j.db, VERSION), Cell::Text(CURRENT_FORMAT.into()));
    assert!(!marker.exists());
    assert!(!j.inspect(&workspace()).unwrap().upgrade_marker_stuck);
    assert_eq!(MARKER_SYNCS.get(), syncs + 1);
    assert_eq!(fs::metadata(copy(&f)).unwrap().ino(), inode);
    assert_eq!(fs::read(copy(&f)).unwrap(), original);
    // The copy's 7 days restart from the open that finished the upgrade.
    let completed = j.clock.as_ref().unwrap().wall_ns();
    let at = |hours: u64| crate::runtime::sink::wall_utc(completed + hours * 3_600_000_000_000);
    j.expire(&at(7 * 24 - 1)).unwrap();
    assert_eq!(fs::read(copy(&f)).unwrap(), original);
    j.expire(&at(7 * 24 + 1)).unwrap();
    assert!(!copy(&f).exists());
}

#[test]
fn the_marker_unlink_counts_only_once_the_directory_is_synced() {
    let f = Fixture::new();
    format3_journal(&f, true);
    let marker = f.directory.join("journal.upgrade-pending");
    assert!(open_on(&f, 0).is_err());
    let db = raw_open(&f);
    repair_format_3(&db);
    drop(db);
    let syncs = MARKER_SYNCS.get();
    FAIL_SYNC.set(true);
    let opened = open_on(&f, 10);
    FAIL_SYNC.set(false);
    drop(opened.unwrap());
    assert!(!marker.exists());
    assert_eq!(MARKER_SYNCS.get(), syncs);
}

#[test]
fn an_upgrade_before_the_rekey_replaces_an_older_copy() {
    let f = Fixture::new();
    legacy_journal(&f, 0);
    let path = f.directory.join("journal.db");
    let original = fs::read(&path).unwrap();
    drop(f.reopen());
    assert_eq!(fs::read(copy(&f)).unwrap(), original);
    assert!(!f.directory.join("journal.pre-upgrade.db.partial").exists());
    // Another passphrase-form store needing an upgrade, inside the first copy's 7 days.
    let db = f.cipher.open(&path, f.key.as_ref(), false).unwrap();
    db.rekey(f.key.as_ref(), false).unwrap();
    drop(db);
    let second = fs::read(&path).unwrap();
    assert!(second != original);
    // The older copy goes first, so a failed copy leaves none and no upgrade.
    FAIL_COPY.set(true);
    let failed = Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false);
    FAIL_COPY.set(false);
    assert_eq!(failed.err().as_deref(), Some("journal_migration_failed"));
    assert!(!copy(&f).exists());
    assert!(matches!(forms(&f, f.key.as_ref()), [Err(_), Ok(_)]));
    drop(f.reopen());
    assert_eq!(fs::read(copy(&f)).unwrap(), second);
    // A current store needs no upgrade and gets no copy.
    let fresh = Fixture::new();
    drop(fresh.create());
    drop(fresh.reopen());
    assert!(!copy(&fresh).exists());
}

#[test]
fn pre_upgrade_copy_expires_after_7_days_and_forget_removes_it() {
    let f = Fixture::new();
    format3_journal(&f, false);
    let mut j = f.reopen();
    let written = OffsetDateTime::parse("2026-09-15T00:00:00Z", &Rfc3339).unwrap();
    File::options()
        .write(true)
        .open(copy(&f))
        .unwrap()
        .set_modified(written.into())
        .unwrap();
    // A crash mid-copy leaves a `.partial`; expire drops it whatever the copy's age.
    let partial = f.directory.join("journal.pre-upgrade.db.partial");
    File::create(&partial).unwrap();
    j.expire("2026-09-21T23:59:59Z").unwrap();
    assert!(copy(&f).exists() && !partial.exists());
    // Never mid-upgrade, however old.
    for marker in ["journal.upgrade-pending", "journal.rekey-pending"] {
        File::create(f.directory.join(marker)).unwrap();
        j.expire("2026-10-30T00:00:00Z").unwrap();
        assert!(copy(&f).exists(), "{marker}");
        fs::remove_file(f.directory.join(marker)).unwrap();
    }
    j.expire("2026-09-22T00:00:00Z").unwrap();
    assert!(!copy(&f).exists());
    drop(j);

    let f = Fixture::new();
    format3_journal(&f, false);
    let mut j = f.reopen();
    let partial = f.directory.join("journal.pre-upgrade.db.partial");
    File::create(&partial).unwrap();
    assert!(copy(&f).exists());
    assert_eq!(j.forget(&Forget::All, || Ok(())), Ok(1));
    assert!(!copy(&f).exists() && !partial.exists());
}

#[test]
fn a_forget_that_matches_nothing_keeps_the_copy() {
    let f = Fixture::new();
    format3_journal(&f, false);
    let mut j = f.reopen();
    j.persist_resume().unwrap();
    let original = fs::read(copy(&f)).unwrap();
    let nowhere = Forget::Workspace(WorkspaceId::parse("nowhere").unwrap());
    assert_eq!(j.forget(&nowhere, || Ok(())), Ok(0));
    assert_eq!(fs::read(copy(&f)).unwrap(), original);
    // Nothing stored matches, but a pending submission does: the copy goes.
    let s = submitted(&j, CANARY, "personal", "2026-09-17T08:00:00Z", false);
    let id = s.id.clone();
    assert!(matches!(j.accept(s, &allow), Acceptance::Accepted(_)));
    let pending = Forget::Period {
        workspace: workspace(),
        start_utc: "2026-09-17T07:00:00Z".into(),
        end_utc: "2026-09-17T09:00:00Z".into(),
    };
    assert_eq!(j.forget(&pending, || Ok(())), Ok(0));
    assert!(!copy(&f).exists());
    assert_eq!(
        j.commit_accepted(&id, &allow),
        Some(Outcome::RevokedInFlight(GapReason::SourceChanged))
    );
    assert_eq!(count(&j, "observations"), 1);
}

#[test]
fn forget_all_with_only_gaps_drops_the_copy() {
    // George's #147 probe: no observation, one coverage gap. --all deletes the gap, so the copy
    // goes; a narrower forget leaves gaps alone and keeps it.
    let f = Fixture::new();
    format3_rows(&f, &[]);
    let db = raw_open(&f);
    assert_eq!(scalar(&db, VERSION), Cell::Text("3".into()));
    let wall = format_utc(OffsetDateTime::now_utc());
    db.execute(
        "INSERT INTO coverage_gaps VALUES('gap','d1',?1,?1,'paused','all',NULL)",
        &[Param::Text(&wall)],
    )
    .unwrap();
    drop(db);
    let mut j = open_on(&f, 0).unwrap();
    assert_eq!(copy_gaps(&f), Cell::Integer(1));
    let personal = Forget::Workspace(workspace());
    assert_eq!(j.forget(&personal, || Ok(())), Ok(0));
    assert_eq!(count(&j, "coverage_gaps"), 1);
    assert!(copy(&f).exists());
    assert_eq!(j.forget(&Forget::All, || Ok(())), Ok(0));
    assert_eq!(count(&j, "coverage_gaps"), 0);
    assert!(!copy(&f).exists());
}

#[test]
fn forget_fails_and_deletes_no_rows_while_the_copy_cannot_be_removed() {
    let f = Fixture::new();
    format3_journal(&f, false);
    let mut j = f.reopen();
    // A directory in the copy's place cannot be unlinked as a file, even by root.
    fs::remove_file(copy(&f)).unwrap();
    fs::create_dir(copy(&f)).unwrap();
    assert_eq!(
        j.forget(&Forget::All, || Ok(())),
        Err("journal_pre_upgrade_copy_not_removed".into())
    );
    assert_eq!(count(&j, "observations"), 1);
    fs::remove_dir(copy(&f)).unwrap();
    // An unlink counts only once the directory sync succeeds.
    File::create(copy(&f)).unwrap();
    FAIL_SYNC.set(true);
    let forgot = j.forget(&Forget::All, || Ok(()));
    FAIL_SYNC.set(false);
    assert_eq!(forgot, Err("journal_pre_upgrade_copy_not_removed".into()));
    assert_eq!(count(&j, "observations"), 1);
    assert_eq!(j.forget(&Forget::All, || Ok(())), Ok(1));
    assert_eq!(count(&j, "observations"), 0);
}

#[test]
fn pre_upgrade_copy_includes_rows_only_in_the_wal() {
    // Schema step only (raw-key format 2), and key plus schema (main's store).
    for raw in [true, false] {
        let f = if raw {
            let f = Fixture::new();
            format3_journal(&f, false);
            f
        } else {
            main_fixture()
        };
        // A writer commits one row and dies before any checkpoint.
        crash_upgrade_at(&f, "hot_wal", std::time::Duration::ZERO);
        let wal_row = |from: &Path| {
            let probe = f.directory.join("probe.db");
            fs::copy(from, &probe).unwrap();
            let db = f.cipher.open(&probe, f.key.as_ref(), false).unwrap();
            let found = scalar(
                &db,
                "SELECT count(*) FROM sqlite_schema WHERE name='filler'",
            );
            let found = (found == Cell::Integer(1))
                .then(|| scalar(&db, "SELECT count(*) FROM filler WHERE b=x'7761'"));
            drop(db);
            fs::remove_file(&probe).unwrap();
            found
        };
        assert!(
            fs::metadata(f.directory.join("journal.db-wal"))
                .unwrap()
                .len()
                > 0
        );
        assert_eq!(wal_row(&f.directory.join("journal.db")), None, "raw={raw}");
        let j = f.reopen();
        assert_eq!(wal_row(&copy(&f)), Some(Cell::Integer(1)), "raw={raw}");
        assert_eq!(scalar(&j.db, VERSION), Cell::Text(CURRENT_FORMAT.into()));
        assert_eq!(
            scalar(&j.db, "SELECT count(*) FROM filler WHERE b=x'7761'"),
            Cell::Integer(1)
        );
    }
}

#[test]
fn upgrade_without_space_for_the_copy_is_refused_and_writes_nothing() {
    let f = Fixture::new();
    format3_journal(&f, false);
    let before = snapshot(&f.directory);
    DISK.set(Some(0));
    let refused = Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false);
    DISK.set(None);
    let Err(code) = refused else {
        panic!("upgraded")
    };
    assert_eq!(
        (code.as_str(), exit_code(&code)),
        ("journal_upgrade_needs_space", Some(2))
    );
    assert_eq!(snapshot(&f.directory), before);
    let old = raw_open(&f);
    assert!(!old.legacy_key());
    assert_eq!(scalar(&old, VERSION), Cell::Text("3".into()));
    drop(old);
    // A crash mid-copy left a full `.partial`; a disk that fits one copy, not two, accepts.
    let len = fs::metadata(f.directory.join("journal.db")).unwrap().len();
    let partial = f.directory.join("journal.pre-upgrade.db.partial");
    fs::write(&partial, vec![0; len as usize]).unwrap();
    DISK.set(Some(FREE_RESERVE + 2 * len + len / 2));
    let opened = Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false);
    DISK.set(None);
    assert!(!opened.unwrap().db.legacy_key() && !partial.exists());
}

#[test]
fn a_failed_copy_leaves_no_partial_and_no_upgrade() {
    let f = Fixture::new();
    format3_journal(&f, false);
    FAIL_COPY.set(true);
    let failed = Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false);
    FAIL_COPY.set(false);
    let Err(code) = failed else {
        panic!("upgraded")
    };
    assert_eq!(code, "journal_migration_failed");
    assert!(!f.directory.join("journal.pre-upgrade.db.partial").exists());
    assert!(!copy(&f).exists());
    let stayed = raw_open(&f);
    assert_eq!(scalar(&stayed, VERSION), Cell::Text("3".into()));
    drop(stayed);
    // A leftover `.partial` that cannot be removed keeps its own code.
    File::create(f.directory.join("journal.pre-upgrade.db.partial")).unwrap();
    FAIL_SYNC.set(true);
    let failed = Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false);
    FAIL_SYNC.set(false);
    assert_eq!(
        failed.err().as_deref(),
        Some("journal_pre_upgrade_copy_not_removed")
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
    let before = snapshot(&f.directory);
    let Err(code) = Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false) else {
        panic!("opened")
    };
    assert_eq!(
        (code.as_str(), exit_code(&code)),
        ("journal_schema_version_blocked", Some(2))
    );
    let stored = stored_format_with(&f.cipher, &f.directory, f.key.as_ref()).unwrap();
    // Read-only through the snapshot: no -wal or -shm is created, nothing changes.
    assert_eq!(snapshot(&f.directory), before);
    assert_eq!(
        newer_format_line(&stored).as_deref(),
        Some("Journal format 7 is newer than this build. Upgrade fatfish")
    );
    for other in ["4", "3", "2", "04", "+4", "", "x"] {
        assert_eq!(newer_format_line(other), None, "{other}");
    }
    for code in ["rekey_failed", "journal_pre_upgrade_copy_not_removed"] {
        assert_eq!(exit_code(code), Some(2), "{code}");
    }
    assert_eq!(exit_code("journal_writer_already_open"), None);
}

#[test]
fn format_5_upgrade_survives_a_kill_after_the_copy() {
    let f = Fixture::new();
    let journal = f.create();
    journal
        .db
        .execute("DROP TABLE IF EXISTS appshot_meta", &[])
        .unwrap();
    journal.db.execute("DROP TABLE embedding", &[]).unwrap();
    journal
        .db
        .execute(
            "UPDATE schema_meta SET value='4' WHERE key='schema_version'",
            &[],
        )
        .unwrap();
    assert!(super::super::checkpoint(&journal.db).unwrap());
    let before = fs::read(f.directory.join("journal.db")).unwrap();
    drop(journal);
    crash_upgrade_at(&f, "copied", std::time::Duration::ZERO);
    assert!(f.directory.join("journal.upgrade-pending").exists());
    assert_eq!(fs::read(copy(&f)).unwrap(), before);
    assert_eq!(fs::read(f.directory.join("journal.db")).unwrap(), before);
    let db = raw_open(&f);
    assert_eq!(scalar(&db, VERSION), Cell::Text("4".into()));
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) FROM sqlite_master WHERE name='embedding'"
        ),
        Cell::Integer(0)
    );
    drop(db);
    let journal = f.reopen();
    assert_eq!(
        scalar(&journal.db, VERSION),
        Cell::Text(CURRENT_FORMAT.into())
    );
    let fresh = Fixture::new().create();
    let catalog = |db: &Connection| {
        db.query(
            "SELECT type, name, ifnull(sql,'') FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY 1, 2",
            &[],
        )
        .unwrap()
    };
    assert_eq!(catalog(&journal.db), catalog(&fresh.db));
}

/// Guards against KDF stretching coming back. Wall-clock alone is flaky on a
/// loaded debug host, so this pins the form (new stores refuse the passphrase
/// form) and compares raw opens against one PBKDF2 open on the same host.
/// `recover` (`fatfish init`) checks the format read-only first: a newer store with WAL
/// frames is refused and `journal.db`, `-wal` and `-shm` stay byte-identical. With its index
/// the format is read through the WAL (here it lives only there); without one, from the main
/// file (here format 6 is checkpointed, and later frames follow).
#[test]
fn recover_refuses_a_newer_format_before_any_wal_write() {
    for index in [true, false] {
        let live = Fixture::new();
        let j = live.create();
        let newer = "UPDATE schema_meta SET value='7' WHERE key='schema_version'";
        j.db.execute(newer, &[]).unwrap();
        if !index {
            assert!(checkpoint(&j.db).unwrap());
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
        let before = snapshot(&f.directory);
        assert_eq!(
            recover(&f.directory, f.key.as_ref()).err().as_deref(),
            Some("journal_schema_version_blocked"),
            "index={index}"
        );
        assert_eq!(snapshot(&f.directory), before, "index={index}");
    }
}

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
    // Under the default-parallel suite a raw open is only ~4.5x faster; a stretched one is ~1x.
    assert!(
        fastest * 2 < stretched,
        "raw {fastest:?} vs passphrase {stretched:?}"
    );
}

#[test]
fn expiry_that_deletes_records_drops_the_copy() {
    // A stuck upgrade marker at the current format does not keep the copy here. A genuine
    // mid-upgrade (store below the current format) never reaches expire: open upgrades first.
    for stuck in [false, true] {
        let f = Fixture::new();
        format3_journal(&f, false);
        let mut j = f.reopen();
        let original = fs::read(copy(&f)).unwrap();
        for table in ["observation_expiry", "observation_payloads"] {
            j.db.execute(
                &format!("UPDATE {table} SET expires_at_utc='2026-11-02T00:00:00.000000000Z'"),
                &[],
            )
            .unwrap();
        }
        // The copy is a day old when the records expire, well inside its 7 days.
        let written = OffsetDateTime::parse("2026-11-01T00:00:00Z", &Rfc3339).unwrap();
        File::options()
            .write(true)
            .open(copy(&f))
            .unwrap()
            .set_modified(written.into())
            .unwrap();
        if stuck {
            File::create(f.directory.join("journal.upgrade-pending")).unwrap();
        }
        // Nothing due: the copy keeps its own expiry.
        j.expire("2026-11-01T23:59:59Z").unwrap();
        assert_eq!(fs::read(copy(&f)).unwrap(), original, "stuck={stuck}");
        j.expire("2026-11-02T00:00:00Z").unwrap();
        assert!(!copy(&f).exists(), "stuck={stuck}");
        assert_eq!(count(&j, "observations"), 0);
    }
    // The copy goes first: if it cannot be removed, expire deletes nothing and fails.
    let f = Fixture::new();
    format3_journal(&f, false);
    let mut j = f.reopen();
    j.db.execute(
        "UPDATE observation_expiry SET expires_at_utc='2026-11-02T00:00:00.000000000Z'",
        &[],
    )
    .unwrap();
    fs::remove_file(copy(&f)).unwrap();
    fs::create_dir(copy(&f)).unwrap();
    assert_eq!(
        j.expire("2026-11-02T00:00:00Z"),
        Err("journal_pre_upgrade_copy_not_removed".into())
    );
    assert_eq!(count(&j, "observations"), 1);
    fs::remove_dir(copy(&f)).unwrap();
    j.expire("2026-11-02T00:00:00Z").unwrap();
    assert_eq!(count(&j, "observations"), 0);
}

#[test]
fn expiry_that_deletes_only_gaps_drops_the_copy() {
    // George's #147 probe: no record is due, but a coverage gap that ended 5 days ago is due
    // on day 3 (gaps go 7 days after they end).
    let f = Fixture::new();
    format3_rows(&f, &[30]);
    let db = raw_open(&f);
    let wall = format_utc(OffsetDateTime::now_utc() - Duration::days(5));
    db.execute(
        "INSERT INTO coverage_gaps VALUES('gap','d1',?1,?1,'paused','all',NULL)",
        &[Param::Text(&wall)],
    )
    .unwrap();
    drop(db);
    let mut j = open_on(&f, 0).unwrap();
    assert_eq!(copy_gaps(&f), Cell::Integer(1));
    j.expire(&format_utc(OffsetDateTime::now_utc() + Duration::days(3)))
        .unwrap();
    assert_eq!(count(&j, "coverage_gaps"), 0);
    assert_eq!(count(&j, "observations"), 1);
    assert!(!copy(&f).exists());
}

/// A passphrase-form store (current format) with one observation per entry of `days`,
/// each expiring that many days from now.
fn legacy_rows(f: &Fixture, days: &[i64]) {
    let mut j = f.create();
    for (i, day) in days.iter().enumerate() {
        let s = submitted(&j, &format!("{CANARY}{i}"), "personal", DATE, false);
        register(&mut j, &s);
        let (id, _) = commit(&mut j, s);
        let at = format_utc(OffsetDateTime::now_utc() + Duration::days(*day));
        for table in ["observation_expiry", "observation_payloads"] {
            j.db.execute(
                &format!("UPDATE {table} SET expires_at_utc=?1 WHERE observation_id=?2"),
                &[Param::Text(&at), Param::Text(&id)],
            )
            .unwrap();
        }
    }
    drop(j);
    let db = f
        .cipher
        .open(&f.directory.join("journal.db"), f.key.as_ref(), false)
        .unwrap();
    db.rekey(f.key.as_ref(), false).unwrap();
}

/// Path for a temp duplicate of the pre-upgrade copy. Kept *inside* the fixture
/// directory so Fixture::drop removes any leftover -wal/-shm if a helper panics.
fn copy_check_path(f: &Fixture) -> PathBuf {
    f.directory.join("copy-check.db")
}

/// Close is not enough: a WAL-mode open can leave -wal/-shm beside the .db. Remove all three.
fn remove_copy_check(duplicate: &Path) {
    let _ = fs::remove_file(duplicate);
    for suffix in ["-wal", "-shm"] {
        let mut side = duplicate.as_os_str().to_owned();
        side.push(suffix);
        let _ = fs::remove_file(PathBuf::from(side));
    }
}

/// Coverage gaps in the pre-upgrade copy, read from a duplicate like `copy_rows`.
fn copy_gaps(f: &Fixture) -> Cell {
    let duplicate = copy_check_path(f);
    fs::copy(copy(f), &duplicate).unwrap();
    // Snapshot open (BRA-206): immutable/readonly_shm creates no -wal/-shm beside the file.
    let db = f.cipher.open_snapshot(&duplicate, f.key.as_ref()).unwrap();
    let gaps = scalar(&db, "SELECT count(*) FROM coverage_gaps");
    drop(db);
    remove_copy_check(&duplicate);
    gaps
}

/// Rows in the pre-upgrade copy, read from a duplicate so the copy itself is never opened:
/// (observations, observation_payloads, payloads, text_search).
fn copy_rows(f: &Fixture) -> [Cell; 4] {
    let duplicate = copy_check_path(f);
    fs::copy(copy(f), &duplicate).unwrap();
    let db = f.cipher.open_snapshot(&duplicate, f.key.as_ref()).unwrap();
    let rows = [
        "observations",
        "observation_payloads",
        "payloads",
        "text_search",
    ]
    .map(|table| scalar(&db, &format!("SELECT count(*) FROM {table}")));
    drop(db);
    remove_copy_check(&duplicate);
    rows
}

fn past_expiry(db: &Connection) {
    for table in ["observation_expiry", "observation_payloads"] {
        db.execute(
            &format!("UPDATE {table} SET expires_at_utc='2026-01-01T00:00:00.000000000Z'"),
            &[],
        )
        .unwrap();
    }
}

const NONE: [Cell; 4] = [
    Cell::Integer(0),
    Cell::Integer(0),
    Cell::Integer(0),
    Cell::Integer(0),
];

#[test]
fn expired_rows_never_reach_the_copy() {
    // The expiry runs on the old store and the WAL is folded in and truncated before the copy.
    let f = Fixture::new();
    format3_journal(&f, false);
    let db = raw_open(&f);
    past_expiry(&db);
    assert_eq!(
        scalar(&db, "SELECT count(*) FROM observations"),
        Cell::Integer(1)
    );
    drop(db);
    crash_upgrade_at(&f, "copied", std::time::Duration::ZERO);
    let wal = f.directory.join("journal.db-wal");
    assert!(fs::metadata(&wal).map_or(true, |m| m.len() == 0));
    let copied = fs::read(copy(&f)).unwrap();
    assert_eq!(fs::read(f.directory.join("journal.db")).unwrap(), copied);
    assert_eq!(copy_rows(&f), NONE);
    // Nothing is due when the retry opens the same day, so its fresh copy is the same store.
    let j = open_on(&f, 0).unwrap();
    assert_eq!(scalar(&j.db, VERSION), Cell::Text(CURRENT_FORMAT.into()));
    assert_eq!(count(&j, "observations"), 0);
    assert_eq!(fs::read(copy(&f)).unwrap(), copied);
}

#[test]
fn only_the_open_that_took_the_copy_keeps_it() {
    // Rows due at -1, +2 and +4 days. The open that takes the copy expires first, so the copy
    // never holds the first row and that open keeps it.
    let f = Fixture::new();
    format3_rows(&f, &[-1, 2, 4]);
    let j = open_on(&f, 0).unwrap();
    assert!(!j.db.legacy_key() && !marker_of(&f).exists());
    assert_eq!(count(&j, "observations"), 2);
    drop(j);
    let two = Cell::Integer(2);
    assert_eq!(copy_rows(&f)[..2], [two.clone(), two.clone()]);
    // Any later open whose expiry deletes records drops it.
    let j = open_on(&f, 3).unwrap();
    assert_eq!(count(&j, "observations"), 1);
    assert!(!copy(&f).exists());
    drop(j);
    // A stuck marker: day 0 takes the copy but its unlink fails. The day-3 open retries the
    // marker; the copy predates the row that expired on day 2, so that open drops it too,
    // whether its unlink now succeeds or fails again.
    for stuck in [false, true] {
        let f = Fixture::new();
        format3_rows(&f, &[-1, 2, 4]);
        FAIL_UNLINK.set(true);
        let opened = open_on(&f, 0);
        FAIL_UNLINK.set(false);
        let j = opened.unwrap();
        assert!(!j.db.legacy_key() && marker_of(&f).exists());
        assert_eq!(count(&j, "observations"), 2);
        drop(j);
        assert_eq!(copy_rows(&f)[..2], [two.clone(), two.clone()]);
        FAIL_UNLINK.set(stuck);
        let opened = open_on(&f, 3);
        FAIL_UNLINK.set(false);
        let j = opened.unwrap();
        assert_eq!(marker_of(&f).exists(), stuck);
        assert_eq!(count(&j, "observations"), 1);
        assert!(!copy(&f).exists(), "stuck={stuck}");
    }
}

fn marker_of(f: &Fixture) -> PathBuf {
    f.directory.join("journal.upgrade-pending")
}

#[test]
fn a_retry_before_the_rekey_replaces_the_older_copy() {
    // George's #147 probe, and the same after a rekey_failed. The first open expires what is
    // due on its day and takes the copy; the retry, later, expires one more row. The older copy
    // still holds that row, so the retry drops it before its expiry and takes a fresh one.
    for case in ["copied", "rekey_failed"] {
        let f = Fixture::new();
        let retry = if case == "copied" {
            // Rows and both opens on one clock: the crash child on day 0, the retry on day 5.
            format3_rows(&f, &[-30, 4, 10]);
            crash_upgrade_on(&f, "copied", std::time::Duration::ZERO, Some(0));
            5
        } else {
            legacy_rows(&f, &[-30, 4, 10]);
            // A directory in the rekey marker's place cannot be created as a file.
            let pending = f.directory.join("journal.rekey-pending");
            fs::create_dir(&pending).unwrap();
            assert_eq!(open_on(&f, 0).err().as_deref(), Some("rekey_failed"));
            fs::remove_dir(&pending).unwrap();
            5
        };
        assert!(marker_of(&f).exists(), "{case}");
        let (one, two) = (Cell::Integer(1), Cell::Integer(2));
        assert_eq!(copy_rows(&f)[..2], [two.clone(), two], "{case}");
        let j = open_on(&f, retry).unwrap();
        assert!(!j.db.legacy_key() && !marker_of(&f).exists(), "{case}");
        assert_eq!(count(&j, "observations"), 1, "{case}");
        assert_eq!(copy_rows(&f)[..2], [one.clone(), one], "{case}");
        // Its 7 days count from this open.
        let completed = j.clock.as_ref().unwrap().wall_ns();
        let stamped = fs::metadata(copy(&f))
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos() as u64;
        assert!(completed.abs_diff(stamped) < 1_000_000_000, "{case}");
    }
}

#[test]
fn an_older_copy_that_cannot_be_removed_stops_the_upgrade() {
    let f = Fixture::new();
    format3_rows(&f, &[-1, 4]);
    let rows = || {
        let db = raw_open(&f);
        scalar(&db, "SELECT count(*) FROM observations")
    };
    // A directory in the copy's place cannot be unlinked; an unlink counts only once synced.
    for sync in [false, true] {
        if sync {
            File::create(copy(&f)).unwrap();
        } else {
            fs::create_dir(copy(&f)).unwrap();
        }
        FAIL_SYNC.set(sync);
        let opened = open_on(&f, 0);
        FAIL_SYNC.set(false);
        assert_eq!(
            opened.err().as_deref(),
            Some("journal_pre_upgrade_copy_not_removed")
        );
        // Nothing expired, copied or marked.
        assert_eq!(rows(), Cell::Integer(2), "sync={sync}");
        assert!(!marker_of(&f).exists(), "sync={sync}");
        if !sync {
            fs::remove_dir(copy(&f)).unwrap();
        }
    }
    let j = open_on(&f, 0).unwrap();
    assert_eq!(count(&j, "observations"), 1);
    assert_eq!(copy_rows(&f)[..2], [Cell::Integer(1), Cell::Integer(1)]);
}

#[test]
fn after_the_rekey_an_expiry_that_deletes_only_gaps_drops_the_older_copy() {
    // George's #147 probe: a coverage gap that ends 5 days ago falls due on day 3 (gaps go 7
    // days after they end). The retry's expiry deletes only that gap, so the copy goes too.
    let f = orphan_fixture();
    let [_, Ok(db)] = forms(&f, f.key.as_ref()) else {
        panic!("not the passphrase form")
    };
    let wall = format_utc(OffsetDateTime::now_utc() - Duration::days(5));
    db.execute(
        "INSERT INTO coverage_gaps VALUES('gap','d1',?1,?1,'paused','all')",
        &[Param::Text(&wall)],
    )
    .unwrap();
    drop(db);
    let original = fs::read(f.directory.join("journal.db")).unwrap();
    assert!(open_on(&f, 0).is_err());
    assert_eq!(fs::read(copy(&f)).unwrap(), original);
    assert_eq!(copy_gaps(&f), Cell::Integer(1));
    assert_eq!(
        open_on(&f, 3).err().as_deref(),
        Some("journal_migration_failed")
    );
    let [Ok(db), _] = forms(&f, f.key.as_ref()) else {
        panic!("not rekeyed")
    };
    assert_eq!(
        scalar(&db, "SELECT count(*) FROM coverage_gaps"),
        Cell::Integer(0)
    );
    drop(db);
    assert_eq!(copy_gaps(&f), Cell::Integer(0));
}

#[test]
fn after_the_rekey_an_expiry_that_deletes_records_drops_the_older_copy() {
    // The schema step fails after the rekey commits, so the copy is the only store the previous
    // build opens. A retry keeps it (a_stuck_upgrade_keeps_its_copy_past_the_window) until its
    // expiry deletes records: then privacy wins over that restore point.
    let f = orphan_fixture();
    let original = fs::read(f.directory.join("journal.db")).unwrap();
    assert!(open_on(&f, 0).is_err());
    let [Ok(db), _] = forms(&f, f.key.as_ref()) else {
        panic!("not rekeyed")
    };
    past_expiry(&db);
    drop(db);
    assert_eq!(
        open_on(&f, 0).err().as_deref(),
        Some("journal_migration_failed")
    );
    assert!(fs::read(copy(&f)).unwrap() != original);
    assert_eq!(copy_rows(&f), NONE);
}

#[test]
fn a_failed_expiry_before_the_copy_aborts_the_upgrade() {
    let f = Fixture::new();
    format3_journal(&f, false);
    let db = raw_open(&f);
    past_expiry(&db);
    drop(db);
    let before = snapshot(&f.directory);
    FAIL_EXPIRE.set(true);
    let opened = open_on(&f, 0);
    FAIL_EXPIRE.set(false);
    let code = opened.err().unwrap();
    assert_eq!(
        (code.as_str(), exit_code(&code)),
        ("journal_migration_failed", Some(2))
    );
    // No copy, no marker, and the old store as it was, expired row included.
    assert_eq!(snapshot(&f.directory), before);
    let old = raw_open(&f);
    assert!(!old.legacy_key());
    assert_eq!(scalar(&old, VERSION), Cell::Text("3".into()));
    assert_eq!(
        scalar(&old, "SELECT count(*) FROM observations"),
        Cell::Integer(1)
    );
    drop(old);
    let j = open_on(&f, 0).unwrap();
    assert_eq!(count(&j, "observations"), 0);
    assert_eq!(copy_rows(&f), NONE);
}

/// journal.db and its WAL state: each file absent, or its length and SHA-256.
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
fn a_dry_run_reads_without_writing() {
    let all = Forget::Workspace(workspace());
    let preview = |f: &Fixture| {
        let s =
            Snapshot::open_with(&f.cipher, &f.directory, f.key.as_ref(), days(0).unwrap()).unwrap();
        s.preview_forget(&all).unwrap().0
    };
    // A closed, checkpointed store at the current format, one of its two rows expired.
    let f = Fixture::new();
    let mut j = f.create();
    let mut ids = Vec::new();
    for i in 0..2 {
        let s = submitted(&j, &format!("{CANARY}{i}"), "personal", DATE, false);
        register(&mut j, &s);
        ids.push(commit(&mut j, s).0);
    }
    for table in ["observation_expiry", "observation_payloads"] {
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
    let (before, dir) = (store_state(&f), snapshot(&f.directory));
    assert_eq!(before[1..], [None, None], "closed and checkpointed");
    assert_eq!(preview(&f), 1);
    assert_eq!(store_state(&f), before);
    assert_eq!(snapshot(&f.directory), dir);
    // A live WAL, left by a writer killed after a commit.
    crash_upgrade_at(&f, "hot_wal", std::time::Duration::ZERO);
    let (before, dir) = (store_state(&f), snapshot(&f.directory));
    assert!(
        before[1].as_ref().is_some_and(|(len, _)| *len > 0),
        "live WAL"
    );
    let s = Snapshot::open_with(&f.cipher, &f.directory, f.key.as_ref(), days(0).unwrap()).unwrap();
    assert_eq!(s.preview_forget(&all).unwrap().0, 1);
    // The WAL's frames are read: the table the killed writer made lives only there.
    assert_eq!(
        scalar(&s.db, "SELECT count(*) FROM filler"),
        Cell::Integer(1)
    );
    drop(s);
    assert_eq!(store_state(&f), before);
    assert_eq!(snapshot(&f.directory), dir);
    // The same WAL without its -shm: readonly_shm can't rebuild the index, so the view is
    // refused by name and nothing is written. A writer's open recovers it.
    fs::remove_file(f.directory.join("journal.db-shm")).unwrap();
    let (before, dir) = (store_state(&f), snapshot(&f.directory));
    let refused =
        Snapshot::open_with(&f.cipher, &f.directory, f.key.as_ref(), days(0).unwrap()).err();
    assert_eq!(refused.as_deref(), Some("journal_snapshot_unavailable"));
    assert_eq!(refused.as_deref().and_then(exit_code), Some(2));
    assert_eq!(store_state(&f), before);
    assert_eq!(snapshot(&f.directory), dir);
    drop(f.reopen());
    assert_eq!(preview(&f), 1);
    // A store that still needs an upgrade (format 2, passphrase form) is read as it is.
    let f = main_fixture();
    let [_, Ok(db)] = forms(&f, f.key.as_ref()) else {
        panic!("not the passphrase form")
    };
    assert_eq!(scalar(&db, VERSION), Cell::Text("2".into()));
    drop(db);
    let dir = snapshot(&f.directory);
    assert_eq!(preview(&f), 1);
    assert_eq!(snapshot(&f.directory), dir);
    let [_, Ok(db)] = forms(&f, f.key.as_ref()) else {
        panic!("not the passphrase form")
    };
    past_expiry(&db);
    drop(db);
    let dir = snapshot(&f.directory);
    assert_eq!(preview(&f), 0);
    assert_eq!(snapshot(&f.directory), dir);
}

#[test]
fn a_dry_run_matches_as_the_forget_does() {
    // (case, item expiry days, gap end days, the store, day of the dry run and the forget, what
    // the forget deletes, whether the copy goes). The dry run and the forget --all run on the
    // same store and must agree on both. "current" is upgraded, with its fresh copy; "marker"
    // also has a leftover upgrade marker; "legacy" still needs the upgrade, beside an old copy.
    type Case = (
        &'static str,
        &'static [i64],
        &'static [i64],
        &'static str,
        u64,
        (u64, u64),
        bool,
    );
    let cases: [Case; 10] = [
        ("gaps only", &[], &[0], "current", 0, (0, 1), true),
        ("item only", &[30], &[], "current", 0, (1, 0), true),
        ("a due item only", &[2], &[], "current", 3, (0, 0), true),
        ("a due gap only", &[], &[-6], "current", 1, (0, 0), true),
        ("mixed", &[30, 2], &[0, -6], "current", 3, (1, 1), true),
        ("an expired copy", &[], &[], "current", 8, (0, 0), true),
        ("nothing", &[], &[], "current", 0, (0, 0), false),
        (
            "an expired copy and a marker",
            &[],
            &[],
            "marker",
            8,
            (0, 0),
            false,
        ),
        (
            "an expired copy before an upgrade",
            &[],
            &[],
            "legacy",
            8,
            (0, 0),
            false,
        ),
        (
            "an item before an upgrade",
            &[30],
            &[],
            "legacy",
            0,
            (1, 0),
            true,
        ),
    ];
    for (case, items, gaps, store, day, forgot, goes) in cases {
        let f = Fixture::new();
        let db = if store == "legacy" {
            legacy_rows(&f, items);
            let [_, Ok(db)] = forms(&f, f.key.as_ref()) else {
                panic!("not the passphrase form")
            };
            db
        } else {
            format3_rows(&f, items);
            raw_open(&f)
        };
        for (i, end) in gaps.iter().enumerate() {
            let at = format_utc(OffsetDateTime::now_utc() + Duration::days(*end));
            db.execute(
                "INSERT INTO coverage_gaps VALUES(?1,'d1',?2,?2,'paused','all',NULL)",
                &[Param::Text(&format!("gap{i}")), Param::Text(&at)],
            )
            .unwrap();
        }
        drop(db);
        match store {
            "legacy" => fs::write(copy(&f), b"older copy").unwrap(),
            _ => drop(open_on(&f, 0).unwrap()),
        }
        if store == "marker" {
            fs::write(f.directory.join("journal.upgrade-pending"), b"").unwrap();
        }
        assert!(copy(&f).exists(), "{case}");
        let s = Snapshot::open_with(&f.cipher, &f.directory, f.key.as_ref(), days(day).unwrap())
            .unwrap();
        let (n, g, _, _) = s.preview_forget(&Forget::All).unwrap();
        let drops = s.forget_drops_copy(n, g).unwrap();
        drop(s);
        let mut j = open_on(&f, day).unwrap();
        let g_real = j.preview_forget_gaps(&Forget::All).unwrap();
        let n_real = j.forget(&Forget::All, || Ok(())).unwrap();
        assert_eq!(((n, g), drops), (forgot, goes), "{case}: dry run");
        assert_eq!(
            ((n_real, g_real), !copy(&f).exists()),
            (forgot, goes),
            "{case}"
        );
    }
    // No dry run sees a submission in flight: one lives only inside a writer, and the dry run
    // takes the writer lock (the CLI's engine has none between lines anyway). The forget's own
    // rule matches it, so the copy goes.
    let f = Fixture::new();
    format3_rows(&f, &[]);
    drop(open_on(&f, 0).unwrap());
    let mut j = f.reopen();
    j.persist_resume().unwrap();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    assert!(matches!(j.accept(s, &allow), Acceptance::Accepted(_)));
    let dry = Snapshot::open_with(&f.cipher, &f.directory, f.key.as_ref(), days(0).unwrap());
    assert_eq!(dry.err().as_deref(), Some("journal_writer_already_open"));
    assert!(copy(&f).exists());
    assert_eq!(j.forget(&Forget::All, || Ok(())), Ok(0));
    assert!(!copy(&f).exists());
    // No copy: even when the forget matches, the dry run must not claim one would go.
    let f = Fixture::new();
    format3_rows(&f, &[30]);
    drop(open_on(&f, 0).unwrap());
    fs::remove_file(copy(&f)).unwrap();
    let s = Snapshot::open_with(&f.cipher, &f.directory, f.key.as_ref(), days(0).unwrap()).unwrap();
    let (n, g, _, _) = s.preview_forget(&Forget::All).unwrap();
    assert_eq!((n, g), (1, 0));
    assert!(!s.forget_drops_copy(n, g).unwrap());
}

#[test]
fn a_dry_run_and_a_writer_exclude_each_other() {
    // immutable=1 is safe only because no writer can run beside the view: both take the
    // writer lock.
    let f = Fixture::new();
    drop(f.create());
    let view = || Snapshot::open_with(&f.cipher, &f.directory, f.key.as_ref(), days(0).unwrap());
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
            crash_upgrade_at(&f, "hot_wal", std::time::Duration::ZERO);
        }
        let (before, dir, beside) = (store_state(&f), snapshot(&f.directory), names());
        assert_eq!(before[1].is_some(), hot, "{before:?}");
        let s =
            Snapshot::open_with(&f.cipher, &f.directory, f.key.as_ref(), days(0).unwrap()).unwrap();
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
        assert_eq!(snapshot(&f.directory), dir, "hot={hot}");
        // Nothing beside the journal directory either.
        assert_eq!(names(), beside, "hot={hot}");
    }
}

#[test]
fn copy_check_helpers_leave_no_sidecars() {
    // BRA-222: copy_rows / copy_gaps used to open a sibling `*.copy-check.db` in WAL mode and
    // only unlink the .db, leaving empty -wal and 32 KiB -shm under TMPDIR forever.
    let f = Fixture::new();
    format3_journal(&f, false);
    let db = raw_open(&f);
    past_expiry(&db);
    drop(db);
    crash_upgrade_at(&f, "copied", std::time::Duration::ZERO);
    assert!(copy(&f).exists());
    assert_eq!(copy_rows(&f), NONE);
    assert_eq!(copy_gaps(&f), Cell::Integer(0));
    for name in ["copy-check.db", "copy-check.db-wal", "copy-check.db-shm"] {
        assert!(!f.directory.join(name).exists(), "in-dir leftover {name}");
    }
    let sibling = f.directory.with_extension("copy-check.db");
    assert!(!sibling.exists(), "sibling .db");
    for suffix in ["-wal", "-shm"] {
        let mut side = sibling.as_os_str().to_owned();
        side.push(suffix);
        assert!(!PathBuf::from(&side).exists(), "sibling {suffix}");
    }
}

/// BRA-190: SIGKILL at every schema step (2→3, 3→4, 4→5) and every seam leaves the
/// store at the pre-step format or that step's target, never a half-applied schema;
/// reopen finishes at CURRENT_FORMAT with data and foreign_keys intact.
#[test]
fn sigkill_during_each_schema_step_is_safe() {
    /// One kill case: start at `from`, crash at `point` (optional mid-rebuild after stmt `n`).
    struct Case {
        from: &'static str,
        to: &'static str,
        point: &'static str,
        after: Option<&'static str>,
    }
    // mid_rebuild N is 1-based over statements after comment-stripping / `;`-split.
    // Include after DROP and before the version bump where those exist.
    const CASES: &[Case] = &[
        // 2 → 3 (6 stmts: CREATE, INSERT, DROP, RENAME, ALTER gaps, version)
        Case {
            from: "2",
            to: "3",
            point: "fk_off",
            after: None,
        },
        Case {
            from: "2",
            to: "3",
            point: "before_script",
            after: None,
        },
        Case {
            from: "2",
            to: "3",
            point: "mid_rebuild",
            after: Some("3"),
        }, // after DROP
        Case {
            from: "2",
            to: "3",
            point: "mid_rebuild",
            after: Some("5"),
        }, // before version
        Case {
            from: "2",
            to: "3",
            point: "after_commit",
            after: None,
        },
        // 3 → 4 (5 stmts: ADD COLUMN, UPDATE, INDEX, INDEX, version)
        Case {
            from: "3",
            to: "4",
            point: "fk_off",
            after: None,
        },
        Case {
            from: "3",
            to: "4",
            point: "before_script",
            after: None,
        },
        Case {
            from: "3",
            to: "4",
            point: "mid_rebuild",
            after: Some("1"),
        }, // after ADD COLUMN
        Case {
            from: "3",
            to: "4",
            point: "mid_rebuild",
            after: Some("4"),
        }, // before version
        Case {
            from: "3",
            to: "4",
            point: "after_commit",
            after: None,
        },
        // 4 → 5 (2 stmts: CREATE embedding, version)
        Case {
            from: "4",
            to: "5",
            point: "fk_off",
            after: None,
        },
        Case {
            from: "4",
            to: "5",
            point: "before_script",
            after: None,
        },
        Case {
            from: "4",
            to: "5",
            point: "mid_rebuild",
            after: Some("1"),
        }, // before version
        Case {
            from: "4",
            to: "5",
            point: "after_commit",
            after: None,
        },
        // 5 → 6 (6 stmts: CREATE payloads_v6, INSERT, DROP, RENAME, CREATE appshot_meta, version)
        Case {
            from: "5",
            to: "6",
            point: "fk_off",
            after: None,
        },
        Case {
            from: "5",
            to: "6",
            point: "before_script",
            after: None,
        },
        Case {
            from: "5",
            to: "6",
            point: "mid_rebuild",
            after: Some("3"),
        }, // after DROP payloads
        Case {
            from: "5",
            to: "6",
            point: "mid_rebuild",
            after: Some("5"),
        }, // before version
        Case {
            from: "5",
            to: "6",
            point: "after_commit",
            after: None,
        },
    ];

    let content = |db: &Connection| {
        db.scalar(
            "SELECT (SELECT count(*) FROM observations) || ':' || (SELECT count(*) FROM text_search) || ':' || (SELECT ifnull(group_concat(hex(substr(data,1,16)),''),'') FROM payloads)",
            &[],
        )
        .unwrap()
    };
    let fmt = |db: &Connection| match scalar(db, VERSION) {
        Cell::Text(t) => t,
        other => panic!("format cell {other:?}"),
    };

    let mut table = Vec::new();
    for case in CASES {
        let (f, expected) = seal_at(case.from);
        let original = fs::read(f.directory.join("journal.db")).unwrap();
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "journal::tests::rekey::rekey_crash_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("FATFISH_REKEY_DIRECTORY", &f.directory)
        .env("FATFISH_REKEY_CRASH", case.point)
        .env("FATFISH_REKEY_WINDOW_US", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
        if let Some(n) = case.after {
            cmd.env("FATFISH_MIGRATE_AFTER", n);
        }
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
            "from={} point={} after={:?} stderr={}",
            case.from,
            case.point,
            case.after,
            String::from_utf8_lossy(&output.stderr)
        );

        // On-disk format at death: pre-step or this step's target — never a half-applied
        // schema (wrong version with partial DDL). Fully current is also fine if the kill
        // landed after the whole upgrade (should not for these seams).
        let path = f.directory.join("journal.db");
        let at_death = f
            .cipher
            .open_as(&path, f.key.as_ref(), false, true)
            .unwrap();
        let death_fmt = fmt(&at_death);
        assert!(
            death_fmt == case.from || death_fmt == case.to || death_fmt == CURRENT_FORMAT,
            "from={} point={} after={:?}: death format {death_fmt} not in {{{}, {}, {}}}",
            case.from,
            case.point,
            case.after,
            case.from,
            case.to,
            CURRENT_FORMAT
        );
        // Mid-rebuild / before commit must not have advanced the version.
        if case.point != "after_commit" {
            assert_eq!(
                death_fmt, case.from,
                "from={} point={} after={:?}: expected still {}",
                case.from, case.point, case.after, case.from
            );
            assert_eq!(content(&at_death), expected);
        } else {
            assert_eq!(
                death_fmt, case.to,
                "from={} point={}: after_commit should leave step target {}",
                case.from, case.point, case.to
            );
        }
        drop(at_death);

        let marker = f.directory.join("journal.upgrade-pending");
        let partial = f.directory.join("journal.pre-upgrade.db.partial");
        // Schema upgrade always copies first; kill after that leaves the marker.
        assert!(marker.exists(), "from={} point={}", case.from, case.point);
        assert!(!partial.exists(), "from={} point={}", case.from, case.point);
        assert_eq!(
            fs::read(copy(&f)).unwrap(),
            original,
            "from={} point={}",
            case.from,
            case.point
        );

        let j = f.reopen();
        assert_eq!(fmt(&j.db), CURRENT_FORMAT);
        assert_eq!(content(&j.db), expected);
        assert_eq!(scalar(&j.db, "PRAGMA foreign_keys"), Cell::Integer(1));
        assert!(!j.db.legacy_key());
        assert!(
            !marker.exists() && !partial.exists(),
            "from={} point={}: marker/partial must clear on reopen",
            case.from,
            case.point
        );
        // Pre-upgrade copy is kept (same as rekey kill tests).
        assert_eq!(
            fs::read(copy(&f)).unwrap(),
            original,
            "from={} point={}",
            case.from,
            case.point
        );
        table.push(format!(
            "{}→{}  {:<14} after={:<4}  death={}  reopen={}",
            case.from,
            case.to,
            case.point,
            case.after.unwrap_or("-"),
            death_fmt,
            CURRENT_FORMAT
        ));
        drop(j);
    }
    let report = table.join("\n");
    eprintln!("BRA-190 proof table:\n{report}");
    std::fs::write("/tmp/bra190-proof-table.txt", format!("{report}\n")).unwrap();
}

/// Quiescent raw-key store at `from` ("2", "3", or "4") with one CANARY observation.
fn seal_at(from: &str) -> (Fixture, Cell) {
    let content = |db: &Connection| {
        db.scalar(
            "SELECT (SELECT count(*) FROM observations) || ':' || (SELECT count(*) FROM text_search) || ':' || (SELECT ifnull(group_concat(hex(substr(data,1,16)),''),'') FROM payloads)",
            &[],
        )
        .unwrap()
    };
    match from {
        "2" => {
            let frozen = Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/journal-format2-passphrase.db"
            ));
            let mut f = Fixture::new();
            f.key = Zeroizing::new([0x42; 32]);
            fs::create_dir(&f.directory).unwrap();
            File::create(f.directory.join("writer.lock")).unwrap();
            let path = f.directory.join("journal.db");
            fs::copy(frozen, &path).unwrap();
            let db = f.cipher.open(&path, f.key.as_ref(), false).unwrap();
            assert!(db.legacy_key());
            assert_eq!(scalar(&db, VERSION), Cell::Text("2".into()));
            // Pin expiry so the upgrade's pre-copy expire does not delete the canary.
            for sql in [
                "UPDATE observation_expiry SET expires_at_utc='2099-01-01T00:00:00.000000000Z'",
                "UPDATE observation_payloads SET expires_at_utc='2099-01-01T00:00:00.000000000Z'",
            ] {
                db.execute(sql, &[]).unwrap();
            }
            let expected = content(&db);
            db.rekey(f.key.as_ref(), true).unwrap();
            assert!(super::super::checkpoint(&db).unwrap());
            drop(db);
            let db = raw_open(&f);
            assert!(!db.legacy_key());
            assert_eq!(scalar(&db, VERSION), Cell::Text("2".into()));
            assert_eq!(content(&db), expected);
            drop(db);
            (f, expected)
        }
        "3" => {
            let f = Fixture::new();
            format3_journal(&f, false);
            let db = raw_open(&f);
            assert!(!db.legacy_key());
            assert_eq!(scalar(&db, VERSION), Cell::Text("3".into()));
            let expected = content(&db);
            drop(db);
            (f, expected)
        }
        "4" => {
            let f = Fixture::new();
            let mut j = f.create();
            let s = submitted(&j, CANARY, "personal", DATE, false);
            register(&mut j, &s);
            commit(&mut j, s);
            never_expire(&j.db);
            j.db.execute("DROP TABLE IF EXISTS appshot_meta", &[])
                .unwrap();
            j.db.execute("DROP TABLE IF EXISTS embedding", &[]).unwrap();
            j.db.execute(
                "UPDATE schema_meta SET value='4' WHERE key='schema_version'",
                &[],
            )
            .unwrap();
            assert!(super::super::checkpoint(&j.db).unwrap());
            let expected = content(&j.db);
            drop(j);
            let db = raw_open(&f);
            assert_eq!(scalar(&db, VERSION), Cell::Text("4".into()));
            assert_eq!(content(&db), expected);
            drop(db);
            (f, expected)
        }
        "5" => {
            let f = Fixture::new();
            let mut j = f.create();
            let s = submitted(&j, CANARY, "personal", DATE, false);
            register(&mut j, &s);
            commit(&mut j, s);
            never_expire(&j.db);
            j.db.execute("DROP TABLE IF EXISTS appshot_meta", &[])
                .unwrap();
            j.db.execute("PRAGMA foreign_keys = OFF", &[]).unwrap();
            for stmt in [
                "CREATE TEMP TABLE payloads_v5_bak AS SELECT rowid AS rid, * FROM payloads",
                "DROP TABLE payloads",
                "CREATE TABLE payloads (\
                   payload_id TEXT PRIMARY KEY,\
                   workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id),\
                   modality TEXT NOT NULL CHECK(modality IN ('text','image')),\
                   projection_version TEXT NOT NULL,\
                   encoding TEXT NOT NULL CHECK(encoding IN ('approved-text-json','image/png')),\
                   digest_scheme_version INTEGER NOT NULL CHECK(digest_scheme_version>=1),\
                   keyed_digest BLOB NOT NULL CHECK(length(keyed_digest)=32),\
                   data BLOB NOT NULL,\
                   encoded_bytes INTEGER NOT NULL CHECK(encoded_bytes=length(data)),\
                   created_at_utc TEXT NOT NULL,\
                   CHECK((modality='text' AND encoding='approved-text-json' AND encoded_bytes BETWEEN 1 AND 524288)\
                      OR (modality='image' AND encoding='image/png' AND encoded_bytes BETWEEN 1 AND 4194304)),\
                   UNIQUE(workspace_id, modality, projection_version, encoding, digest_scheme_version, keyed_digest),\
                   UNIQUE(payload_id, workspace_id, modality)\
                 ) STRICT",
                "INSERT INTO payloads(rowid,payload_id,workspace_id,modality,projection_version,encoding,digest_scheme_version,keyed_digest,data,encoded_bytes,created_at_utc)\
                   SELECT rid,payload_id,workspace_id,modality,projection_version,encoding,digest_scheme_version,keyed_digest,data,encoded_bytes,created_at_utc FROM payloads_v5_bak",
                "DROP TABLE payloads_v5_bak",
            ] {
                j.db.execute(stmt, &[]).unwrap();
            }
            j.db.execute("PRAGMA foreign_keys = ON", &[]).unwrap();
            j.db.execute(
                "UPDATE schema_meta SET value='5' WHERE key='schema_version'",
                &[],
            )
            .unwrap();
            assert!(super::super::checkpoint(&j.db).unwrap());
            let expected = content(&j.db);
            drop(j);
            let db = raw_open(&f);
            assert_eq!(scalar(&db, VERSION), Cell::Text("5".into()));
            assert_eq!(content(&db), expected);
            drop(db);
            (f, expected)
        }
        other => panic!("unknown format {other}"),
    }
}
