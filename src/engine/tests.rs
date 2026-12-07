use super::*;
use crate::policy::clock::ManualClock;
use crate::runtime::sink::Item;
use crate::storage::host::{TempDir, random_uuid};
use crate::storage::{Cell, VerifiedCipher};
use std::cell::RefCell;
use std::os::unix::fs::{PermissionsExt, symlink};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// PR3b (BRA-187): context, status and the read path.
mod reads;
mod source_consent;

thread_local! {
    static INGEST_DIAG: RefCell<Vec<(usize, String)>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn record_ingest_diag(line: usize, kind: &str) {
    INGEST_DIAG.with(|d| d.borrow_mut().push((line, kind.to_owned())));
}

fn take_ingest_diag() -> Vec<(usize, String)> {
    INGEST_DIAG.with(|d| std::mem::take(&mut *d.borrow_mut()))
}

/// 2026-10-01T00:00:00Z in Unix nanoseconds.
const OCT_1: u64 = 1_790_812_800_000_000_000;
const HOUR: u64 = 3_600_000_000_000;

fn item_line(raw: &[u8]) -> Line {
    match Line::parse(raw).unwrap() {
        Ingested::Item(line) => line,
        Ingested::Gap(_) => panic!("gap line"),
    }
}

struct Home {
    _dir: TempDir,
    paths: Paths,
    clock: Rc<ManualClock>,
}

impl Home {
    fn new() -> Self {
        Self::at(OCT_1)
    }
    /// The clock starts at `wall_ns`.
    fn at(wall_ns: u64) -> Self {
        let dir = std::env::temp_dir().join(format!("fatfish-engine-{}", random_uuid().unwrap()));
        Self {
            paths: Paths::under(&dir).unwrap(),
            _dir: TempDir(dir),
            clock: Rc::new(ManualClock::new(wall_ns)),
        }
    }
    /// Moves the clock forward to an RFC 3339 time.
    fn set(&self, at: &str) {
        self.clock.advance(unix_ns(at) - self.clock.wall_ns());
    }
    fn clock(&self) -> Rc<dyn WallClock> {
        self.clock.clone()
    }
    /// Key and journal, with no source configured.
    fn created(&self) -> Engine {
        let init = Engine::init(&self.paths, self.clock(), Duration::ZERO).unwrap();
        assert!(matches!(init, Init::Created));
        self.open().unwrap()
    }
    fn init(&self) -> Engine {
        let mut engine = self.created();
        for feeder in [Feeder::Git, Feeder::Note, Feeder::Window] {
            engine.set_source(feeder, Ask::Enable).unwrap();
        }
        engine
    }
    fn open(&self) -> Result<Engine, Error> {
        Engine::open(&self.paths, self.clock(), Duration::ZERO)
    }
    fn key(&self) -> Vec<u8> {
        fs::read(&self.paths.key).unwrap()
    }
}

fn unix_ns(at: &str) -> u64 {
    let at = OffsetDateTime::parse(at, &Rfc3339).unwrap();
    u64::try_from(at.unix_timestamp_nanos()).unwrap()
}

/// A forget that left any pre-upgrade copy alone.
fn gone(items: u64, gaps: u64) -> Result<Forgot, Error> {
    Ok(Forgot {
        items,
        gaps,
        copy_deleted: false,
    })
}

fn code<T>(result: Result<T, Error>) -> &'static str {
    result.err().expect("refused").code
}

fn query(since: Option<&str>, feeders: &[Feeder]) -> Query {
    Query {
        since: since.map(str::to_owned),
        feeders: feeders.to_vec(),
        ..Query::default()
    }
}

#[test]
fn init_ingest_search_forget_round_trip() {
    let home = Home::new();
    let mut engine = home.init();
    let input = br#"{"v":1,"feeder":"git","text":"Fix footer links canary","ref":"75567e8","locator":"site"}
{"v":1,"feeder":"git","text":"Fix footer links canary","item":{"ref":"75567e8","locator":"site"}}
{"v":1,"feeder":"note","text":"Handoff: footer done"}
"#;
    let results = engine.ingest(input).unwrap();
    let Status::Ok(id) = &results[0] else {
        panic!("not stored")
    };
    assert_eq!(results[1], Status::Dup(Some(id.clone())));
    assert!(matches!(results[2], Status::Ok(_)));
    let hits = engine.search("footer canary", &Query::default()).unwrap();
    assert_eq!(
        serde_json::to_string(&hits).unwrap(),
        format!(
            r#"[{{"id":"{id}","feeder":"git","ref":"75567e8","locator":"site","at":"2026-10-01T00:00:00Z","snippet":"Fix footer links canary"}}]"#
        )
    );
    let recent = engine.recent(&Query::default()).unwrap();
    assert_eq!(
        (recent.len(), recent[0].feeder, &recent[0].reference),
        (2, Feeder::Note, &None)
    );
    assert_eq!(engine.forget(&Selector::Id(id.clone())), gone(1, 0));
    assert!(
        engine
            .search("footer canary", &Query::default())
            .unwrap()
            .is_empty()
    );
    assert_eq!(engine.forget(&Selector::Id(id.clone())), gone(0, 0));
    assert_eq!(engine.forget(&Selector::Feeder(Feeder::Note)), gone(1, 0));
    assert!(matches!(engine.ingest(input).unwrap()[0], Status::Ok(_)));
    assert_eq!(engine.forget(&Selector::All), gone(2, 0));
}

#[test]
fn init_creates_once_then_only_opens() {
    let home = Home::new();
    let mut engine = home.init();
    assert_eq!(engine.forget(&Selector::All), gone(0, 0));
    drop(engine);
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        (mode(&home.paths.key), mode(&home.paths.journal)),
        (0o600, 0o700)
    );
    let init = Engine::init(&home.paths, home.clock(), Duration::ZERO).unwrap();
    assert!(matches!(
        init,
        Init::AlreadyInitialized { recovered: false }
    ));
}

#[test]
fn a_ref_still_in_flight_is_a_dup_and_keeps_its_first_copy() {
    let home = Home::new();
    let mut engine = home.init();
    let id = engine.runtime.sink().ref_submission_id(Feeder::Git, "abc");
    let identity = SourceIdentity::Agent {
        feeder: Feeder::Git,
    };
    let first = || {
        let item = Item::new(Some("abc"), None).unwrap();
        Ok(Candidate::agent_text(identity.clone(), "firstcopy", item))
    };
    let source = source(Feeder::Git);
    let outcome = engine
        .runtime
        .capture_authorized_as(&source, &identity, Some(id.clone()), first);
    assert!(matches!(outcome, CaptureOutcome::Accepted(ref a) if *a == id));
    let line = item_line(br#"{"v":1,"feeder":"git","text":"second","ref":"abc"}"#);
    assert_eq!(engine.store(&line).unwrap(), Status::Dup(None));
    let done = engine.runtime.complete_accepted(&id);
    assert!(matches!(done, CaptureOutcome::Submitted(_)));
    assert!(matches!(engine.store(&line).unwrap(), Status::Dup(Some(_))));
    let hits = engine.recent(&Query::default()).unwrap();
    assert_eq!(
        hits.iter().map(|h| h.snippet.as_str()).collect::<Vec<_>>(),
        ["firstcopy"]
    );
}

/// BRA-251: a mid-batch storage error is a per-line `write_failed`; neighbours still commit.
#[test]
fn a_mid_batch_storage_error_is_a_per_line_write_failed() {
    let home = Home::new();
    let mut engine = home.init();
    let note = |text: &str| format!(r#"{{"v":1,"feeder":"note","text":"{text}"}}"#);
    // Pre-store so line 1 reuses its payload and the fault hits line 2's new text.
    assert!(matches!(
        engine.ingest(note("beforeline").as_bytes()).unwrap()[..],
        [Status::Ok(_)]
    ));
    engine.runtime.sink_mut().inject_storage_fault("index");
    let _ = take_ingest_diag();
    let batch = [note("beforeline"), note("faultline"), note("afterline")].join("\n");
    let statuses = engine.ingest(batch.as_bytes()).unwrap();
    assert!(
        matches!(
            statuses[..],
            [
                Status::Ok(_),
                Status::Rejected(Reject {
                    code: "write_failed",
                    field: None
                }),
                Status::Ok(_),
            ]
        ),
        "{statuses:?}"
    );
    let diag = take_ingest_diag();
    assert_eq!(diag, [(2, "injected_storage_fault".into())], "{diag:?}");
    assert!(
        diag.iter().all(|(_, kind)| !kind.contains("faultline")),
        "diagnostic must not carry line text: {diag:?}"
    );
    let snippets: Vec<_> = engine
        .recent(&Query::default())
        .unwrap()
        .into_iter()
        .map(|h| h.snippet)
        .collect();
    assert_eq!(snippets, ["afterline", "beforeline", "beforeline"]);
    assert_eq!(engine.runtime.sink().page_hits("faultline"), 0);
    drop(engine);
    let engine = home.open().unwrap();
    let snippets: Vec<_> = engine
        .recent(&Query::default())
        .unwrap()
        .into_iter()
        .map(|h| h.snippet)
        .collect();
    assert_eq!(snippets, ["afterline", "beforeline", "beforeline"]);
    assert_eq!(engine.runtime.sink().page_hits("faultline"), 0);
}

/// BRA-251 P2: an admit (consent-read) fault mid-batch is a per-line
/// `source_state_unreadable`; neighbours still commit. Disk matches statuses.
#[test]
fn a_mid_batch_admit_fault_is_a_per_line_source_state_unreadable() {
    let home = Home::new();
    let mut engine = home.init();
    let note = |text: &str| format!(r#"{{"v":1,"feeder":"note","text":"{text}"}}"#);
    // Line 1: outer admit + store's inner admit = 2 consent reads. Fail on the 3rd
    // (line 2's outer admit), after the batch is already open.
    engine.runtime.sink().inject_consent_read_fault_on(3);
    let _ = take_ingest_diag();
    let batch = [note("keep_a"), note("drop_b"), note("keep_c")].join("\n");
    let statuses = engine.ingest(batch.as_bytes()).unwrap();
    assert!(
        matches!(
            statuses[..],
            [
                Status::Ok(_),
                Status::Rejected(Reject {
                    code: "source_state_unreadable",
                    field: None
                }),
                Status::Ok(_),
            ]
        ),
        "{statuses:?}"
    );
    let diag = take_ingest_diag();
    assert_eq!(
        diag,
        [(2, "injected_consent_read_fault".into())],
        "{diag:?}"
    );
    assert!(
        diag.iter().all(|(_, kind)| !kind.contains("drop_b")),
        "diagnostic must not carry line text: {diag:?}"
    );
    let snippets: Vec<_> = engine
        .recent(&Query::default())
        .unwrap()
        .into_iter()
        .map(|h| h.snippet)
        .collect();
    assert_eq!(snippets, ["keep_c", "keep_a"]);
    assert_eq!(engine.runtime.sink().page_hits("drop_b"), 0);
    drop(engine);
    let engine = home.open().unwrap();
    let snippets: Vec<_> = engine
        .recent(&Query::default())
        .unwrap()
        .into_iter()
        .map(|h| h.snippet)
        .collect();
    assert_eq!(snippets, ["keep_c", "keep_a"]);
    assert_eq!(engine.runtime.sink().page_hits("drop_b"), 0);
}

/// BRA-221 + BRA-251: a line that fails to store mid-batch rolls back alone; the lines
/// around it commit, and the failed line is `write_failed` (not a whole-call `internal`).
#[test]
fn a_line_that_fails_to_store_rolls_back_alone() {
    let home = Home::new();
    let mut engine = home.init();
    let note = |text: &str| format!(r#"{{"v":1,"feeder":"note","text":"{text}"}}"#);
    assert!(matches!(
        engine.ingest(note("batchalpha").as_bytes()).unwrap()[..],
        [Status::Ok(_)]
    ));
    // Fires at the first new text payload's FTS write: line 1 reuses its stored payload, so
    // it stores, and line 2 fails with its payload and FTS rows already written.
    engine.runtime.sink_mut().inject_storage_fault("index");
    let batch = [note("batchalpha"), note("batchbeta"), note("batchgamma")].join("\n");
    let statuses = engine.ingest(batch.as_bytes()).unwrap();
    assert!(
        matches!(
            statuses[..],
            [
                Status::Ok(_),
                Status::Rejected(Reject {
                    code: "write_failed",
                    field: None
                }),
                Status::Ok(_),
            ]
        ),
        "{statuses:?}"
    );
    let snippets = |engine: &Engine| -> Vec<String> {
        let hits = engine.recent(&Query::default()).unwrap();
        hits.into_iter().map(|hit| hit.snippet).collect()
    };
    assert_eq!(
        snippets(&engine),
        ["batchgamma", "batchalpha", "batchalpha"]
    );
    assert_eq!(engine.runtime.sink().page_hits("batchbeta"), 0);
    drop(engine);
    let engine = home.open().unwrap();
    assert_eq!(
        snippets(&engine),
        ["batchgamma", "batchalpha", "batchalpha"]
    );
    assert_eq!(engine.runtime.sink().page_hits("batchbeta"), 0);
    assert!(
        engine.runtime.sink().page_hits("batchgamma") > 0,
        "the scan sees text"
    );
}

/// BRA-221: nothing is acked before the batch commits, and a failed COMMIT stores none of it.
#[test]
fn no_line_is_acked_before_its_batch_commits() {
    let home = Home::new();
    let mut engine = home.init();
    let batch = br#"{"v":1,"feeder":"git","text":"batchone","ref":"a1"}
{"v":1,"feeder":"note","text":"batchtwo"}
"#;
    engine
        .runtime
        .sink_mut()
        .inject_storage_fault("batch_commit");
    assert_eq!(code(engine.ingest(batch)), "internal");
    assert!(engine.recent(&Query::default()).unwrap().is_empty());
    assert!(matches!(
        engine.ingest(batch).unwrap()[..],
        [Status::Ok(_), Status::Ok(_)]
    ));
}

/// BRA-221: when SQLite rolls the batch back by itself after line 2's rows, the call stops at
/// once, acks nothing and stores nothing; no later line commits on its own.
#[test]
fn a_batch_sqlite_rolled_back_stops_and_stores_nothing() {
    let home = Home::new();
    let mut engine = home.init();
    let batch = br#"{"v":1,"feeder":"git","text":"rolledone","ref":"r1"}
{"v":1,"feeder":"git","text":"rolledtwo","ref":"r2"}
{"v":1,"feeder":"git","text":"rolledthree","ref":"r3"}
"#;
    engine
        .runtime
        .sink_mut()
        .inject_sqlite_rollback("before_commit", 2);
    let error = engine.ingest(batch).unwrap_err();
    assert_eq!((error.code, error.exit_code()), ("internal", 2));
    assert_eq!(
        engine.runtime.sink().write_failed_count(),
        1,
        "line 3 never ran"
    );
    let nothing = |engine: &Engine| {
        assert!(engine.recent(&Query::default()).unwrap().is_empty());
        for marker in ["rolledone", "rolledtwo", "rolledthree"] {
            assert_eq!(engine.runtime.sink().page_hits(marker), 0, "{marker}");
        }
    };
    nothing(&engine);
    drop(engine);
    let mut engine = home.open().unwrap();
    nothing(&engine);
    assert!(matches!(
        engine.ingest(batch).unwrap()[..],
        [Status::Ok(_), Status::Ok(_), Status::Ok(_)]
    ));
    let records = engine.runtime.sink().timeline(&agents(), 10).unwrap();
    let sequences: Vec<_> = records
        .iter()
        .map(|r| r.envelope["device_sequence"].as_str().unwrap())
        .collect();
    assert_eq!(sequences, ["3", "2", "1"], "no sequence gap");
}

#[test]
fn forget_all_counts_the_coverage_gaps_it_deletes() {
    let home = Home::new();
    let mut engine = home.init();
    let id = engine.runtime.sink().ref_submission_id(Feeder::Git, "abc");
    let identity = SourceIdentity::Agent {
        feeder: Feeder::Git,
    };
    let capture = || {
        let item = Item::new(Some("abc"), None).unwrap();
        Ok(Candidate::agent_text(identity.clone(), "inflight", item))
    };
    let outcome = engine.runtime.capture_authorized_as(
        &source(Feeder::Git),
        &identity,
        Some(id.clone()),
        capture,
    );
    assert!(matches!(outcome, CaptureOutcome::Accepted(_)));
    // Forgetting the feeder cancels the capture in flight, which leaves a coverage gap; the
    // next line stored writes it.
    assert_eq!(engine.forget(&Selector::Feeder(Feeder::Git)), gone(0, 0));
    let line = item_line(br#"{"v":1,"feeder":"note","text":"kept"}"#);
    assert!(matches!(engine.store(&line).unwrap(), Status::Ok(_)));
    assert_eq!(engine.forget(&Selector::Feeder(Feeder::Note)), gone(1, 0));
    drop(engine);
    // Only the gap is left: the dry run counts it and, once a copy exists, names the copy.
    let dry = || {
        let p = Engine::preview_forget(&home.paths, home.clock(), Duration::ZERO, &Selector::All)
            .unwrap();
        (p.count, p.gaps, p.pre_upgrade_copy)
    };
    assert_eq!(dry(), (0, 1, false));
    let copy = home.paths.journal.join("journal.pre-upgrade.db");
    fs::write(&copy, b"copy").unwrap();
    assert_eq!(dry(), (0, 1, true));
    let mut engine = home.open().unwrap();
    assert_eq!(
        engine.forget(&Selector::All),
        Ok(Forgot {
            copy_deleted: true,
            ..gone(0, 1).unwrap()
        })
    );
    assert!(!copy.exists());
    assert_eq!(engine.forget(&Selector::All), gone(0, 0));
}

/// George's #149 gate: `copy_deleted` is true exactly when this engine deleted the copy, by its
/// open's expiry or by the forget, judged under the writer lock, and reported once.
#[test]
fn forget_reports_the_copy_only_when_this_engine_deleted_it() {
    let home = Home::new();
    let mut engine = home.init();
    let line = item_line(br#"{"v":1,"feeder":"note","text":"kept"}"#);
    assert!(matches!(engine.store(&line).unwrap(), Status::Ok(_)));
    drop(engine);
    let copy = home.paths.journal.join("journal.pre-upgrade.db");
    // A copy written `days` before the clock's now.
    let plant = |days: u64| {
        fs::write(&copy, b"copy").unwrap();
        let at = std::time::UNIX_EPOCH + Duration::from_nanos(OCT_1 - days * 24 * HOUR);
        let file = fs::File::options().write(true).open(&copy).unwrap();
        file.set_modified(at).unwrap();
    };
    let deleted = |items, gaps| {
        Ok(Forgot {
            copy_deleted: true,
            ..gone(items, gaps).unwrap()
        })
    };
    // No copy, nothing to report.
    let mut engine = home.open().unwrap();
    assert_eq!(engine.forget(&Selector::Feeder(Feeder::Git)), gone(0, 0));
    drop(engine);
    // A copy in its window stays through a forget that matches nothing and goes with one that
    // matches, reported by that forget only.
    plant(1);
    let mut engine = home.open().unwrap();
    assert_eq!(engine.forget(&Selector::Feeder(Feeder::Git)), gone(0, 0));
    assert!(copy.exists());
    assert_eq!(
        engine.forget(&Selector::Feeder(Feeder::Note)),
        deleted(1, 0)
    );
    assert!(!copy.exists());
    assert_eq!(engine.forget(&Selector::All), gone(0, 0));
    drop(engine);
    // A copy past its window goes with the open's expiry: the forget, matching nothing, says so.
    plant(8);
    let mut engine = home.open().unwrap();
    assert!(!copy.exists());
    assert_eq!(engine.forget(&Selector::All), deleted(0, 0));
    assert_eq!(engine.forget(&Selector::All), gone(0, 0));
}

/// FAT-1: `init` makes the key 0600 in a 0700 folder, and refuses
/// a folder or file that is opened up later without changing either.
#[test]
fn the_key_and_its_folder_stay_owner_only() {
    let home = Home::new();
    drop(home.init());
    let key = &home.paths.key;
    let dir = key.parent().unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o7777;
    assert_eq!((mode(key), mode(dir)), (0o600, 0o700));
    for loose in [0o755, 0o750, 0o705, 0o770, 0o711] {
        fs::set_permissions(dir, fs::Permissions::from_mode(loose)).unwrap();
        assert_eq!(code(home.open()), "key_permissions_too_open", "{loose:o}");
        let again = Engine::init(&home.paths, home.clock(), Duration::ZERO);
        assert_eq!(code(again), "key_permissions_too_open", "{loose:o}");
        assert_eq!(mode(dir), loose, "never chmodded");
    }
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    for loose in [0o644, 0o640, 0o604, 0o620, 0o602] {
        fs::set_permissions(key, fs::Permissions::from_mode(loose)).unwrap();
        assert_eq!(code(home.open()), "key_permissions_too_open", "{loose:o}");
        assert_eq!(mode(key), loose, "never chmodded");
    }
    fs::set_permissions(key, fs::Permissions::from_mode(0o400)).unwrap();
    assert!(home.open().is_ok(), "owner read-only is fine");
}

/// FAT-1: the key is published whole by link(2) from an O_EXCL temp file: one link,
/// no temp file left behind, and a second write never replaces the first key.
#[test]
fn the_key_is_published_whole_and_never_replaced() {
    let home = Home::new();
    let dir = home.paths.key.parent().unwrap();
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .unwrap();
    write_key(&home.paths.key, &[7u8; 32]).unwrap();
    let meta = fs::symlink_metadata(&home.paths.key).unwrap();
    assert_eq!(
        (
            meta.is_file(),
            meta.len(),
            meta.mode() & 0o7777,
            meta.nlink()
        ),
        (true, 32, 0o600, 1)
    );
    let names = || -> Vec<_> {
        fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect()
    };
    assert_eq!(names(), ["agents.key"]);
    assert_eq!(
        write_key(&home.paths.key, &[9u8; 32]).unwrap(),
        KeyPublish::LostRace,
        "a second write loses the race instead of failing or replacing"
    );
    assert_eq!(fs::read(&home.paths.key).unwrap(), [7u8; 32]);
    assert_eq!(
        names(),
        ["agents.key"],
        "temp file removed on a lost race too"
    );
}

/// A pid that has exited and been waited for, so `kill(pid, 0)` finds nothing.
/// Linux hands pids out in increasing order, so it is not reused at once.
fn dead_pid() -> u32 {
    let mut child = std::process::Command::new("true")
        .spawn()
        .expect("spawn true");
    let pid = child.id();
    child.wait().expect("wait for true");
    pid
}

fn plant_key_temp(dir: &Path, pid: u32, nonce: u64, bytes: &[u8], mode: u32) -> PathBuf {
    let path = dir.join(format!(".agents.key.{pid}.{nonce}"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
    drop(file);
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    path
}

/// FAT-1 follow-up: a temp left by a crashed publish (dead pid) is reaped by the
/// next successful open; a live racer's temp, a symlink and a loose or oversized
/// namesake are all left alone, and the key itself is never touched.
#[test]
fn stale_key_temps_are_reaped_and_live_ones_kept() {
    let home = Home::new();
    drop(home.init());
    let dir = home.paths.key.parent().unwrap().to_path_buf();
    let dead = dead_pid();
    let stale = plant_key_temp(&dir, dead, 41, &[3u8; 32], 0o600);
    let short = plant_key_temp(&dir, dead, 42, &[], 0o600);
    // The crash-between-link-and-unlink case: a second name for the key itself.
    let linked = dir.join(format!(".agents.key.{dead}.43"));
    fs::hard_link(&home.paths.key, &linked).unwrap();
    let live = plant_key_temp(&dir, std::process::id(), 44, &[4u8; 32], 0o600);
    let loose = plant_key_temp(&dir, dead, 45, &[5u8; 32], 0o640);
    let big = plant_key_temp(&dir, dead, 46, &[6u8; 33], 0o600);
    let target = dir.join("elsewhere");
    fs::write(&target, b"not a key temp").unwrap();
    let link = dir.join(format!(".agents.key.{dead}.47"));
    symlink(&target, &link).unwrap();
    let key_before = home.key();

    drop(home.open().unwrap());

    for reaped in [&stale, &short, &linked] {
        assert!(!reaped.exists(), "reaped: {}", reaped.display());
    }
    for kept in [&live, &loose, &big, &link, &target] {
        assert!(kept.exists(), "kept: {}", kept.display());
    }
    assert_eq!(home.key(), key_before, "key bytes unchanged");
    let meta = fs::symlink_metadata(&home.paths.key).unwrap();
    assert_eq!(meta.nlink(), 1, "reaping the hard link leaves one name");
}

/// FAT-1 follow-up: a temp left before any key exists (crash before the link)
/// is reaped by the next `init`, which then publishes its own key whole.
#[test]
fn an_orphaned_key_temp_is_reaped_by_the_next_init() {
    let home = Home::new();
    let dir = home.paths.key.parent().unwrap().to_path_buf();
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .unwrap();
    let stale = plant_key_temp(&dir, dead_pid(), 51, &[8u8; 32], 0o600);
    let live = plant_key_temp(&dir, std::process::id(), 52, &[9u8; 32], 0o600);

    let init = Engine::init(&home.paths, home.clock(), Duration::ZERO).unwrap();

    assert!(matches!(init, Init::Created));
    assert!(!stale.exists(), "orphan reaped before publishing");
    assert!(live.exists(), "a live pid's temp is never reaped");
    assert_eq!(fs::read(&home.paths.key).unwrap().len(), 32);
    fs::remove_file(&live).unwrap();
}

/// FAT-1: an existing open folder is refused before the key is written.
#[test]
fn init_refuses_an_open_folder_before_writing_the_key() {
    let home = Home::new();
    let dir = home.paths.key.parent().unwrap();
    DirBuilder::new().mode(0o755).create(dir).unwrap();
    fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
    let init = Engine::init(&home.paths, home.clock(), Duration::ZERO);
    assert_eq!(code(init), "key_permissions_too_open");
    assert_eq!(fs::read_dir(dir).unwrap().count(), 0, "no key, no journal");
}

/// FAT-1: a key folder reached through a symlink is judged by the folder it names
/// (dotfile managers link `~/.config`); the key file itself may not be a symlink.
#[test]
fn a_symlinked_key_folder_is_judged_by_its_target() {
    let home = Home::new();
    drop(home.init());
    let dir = home.paths.key.parent().unwrap().to_path_buf();
    let real = dir.with_extension("real");
    fs::rename(&dir, &real).unwrap();
    symlink(&real, &dir).unwrap();
    assert!(home.open().is_ok());
    fs::set_permissions(&real, fs::Permissions::from_mode(0o750)).unwrap();
    assert_eq!(code(home.open()), "key_permissions_too_open");
    fs::set_permissions(&real, fs::Permissions::from_mode(0o700)).unwrap();
    fs::remove_file(&dir).unwrap();
    fs::rename(&real, &dir).unwrap();
}

/// FAT-1: a key folder owned by someone else is refused. `/root` (root, 0700) stands in
/// for it when this runs unprivileged; a foreign-owned key file needs root to make.
#[test]
fn a_key_folder_owned_by_another_user_is_refused() {
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    let foreign = Path::new("/root");
    let Ok(meta) = fs::metadata(foreign) else {
        return;
    };
    if euid == 0 || meta.uid() == euid || meta.mode() & 0o077 != 0 {
        return;
    }
    let home = Home::new();
    let paths = Paths {
        key: foreign.join("agents.key"),
        journal: home.paths.journal.clone(),
        views: home.paths.views.clone(),
    };
    let init = Engine::init(&paths, home.clock(), Duration::ZERO);
    assert_eq!(code(init), "key_permissions_too_open");
    assert!(!home.paths.journal.exists());
}

/// FAT-1: the Time Machine exclusion value is the binary plist `tmutil addexclusion`
/// writes for the string `com.apple.backupd`.
#[test]
fn backup_exclusion_value_is_the_tmutil_plist() {
    let v = &BACKUP_EXCLUDE_VALUE;
    assert_eq!(&v[..8], b"bplist00");
    assert_eq!(&v[8..11], &[0x5f, 0x10, 17]);
    assert_eq!(&v[11..28], b"com.apple.backupd");
    assert_eq!(v[28], 8, "offset table: object 0 at byte 8");
    assert_eq!(&v[29..35], &[0; 6]);
    assert_eq!((v[35], v[36]), (1, 1), "offset and ref sizes");
    assert_eq!(
        u64::from_be_bytes(v[37..45].try_into().unwrap()),
        1,
        "objects"
    );
    assert_eq!(u64::from_be_bytes(v[45..53].try_into().unwrap()), 0, "top");
    assert_eq!(
        u64::from_be_bytes(v[53..61].try_into().unwrap()),
        28,
        "table offset"
    );
}

#[test]
fn key_and_journal_states_refuse_with_their_codes() {
    let home = Home::new();
    assert_eq!(code(home.open()), "not_initialized");
    drop(home.init());
    let (key, bytes) = (&home.paths.key, home.key());
    let write = |content: &[u8], mode| {
        fs::write(key, content).unwrap();
        fs::set_permissions(key, fs::Permissions::from_mode(mode)).unwrap();
    };
    for mode in [0o640, 0o604] {
        write(&bytes, mode);
        assert_eq!(code(home.open()), "key_permissions_too_open");
    }
    let moved = key.with_extension("moved");
    fs::rename(key, &moved).unwrap();
    assert_eq!(code(home.open()), "key_missing");
    let init = Engine::init(&home.paths, home.clock(), Duration::ZERO);
    assert_eq!((code(init), key.exists()), ("key_missing", false));
    symlink(&moved, key).unwrap();
    assert_eq!(code(home.open()), "key_invalid");
    fs::remove_file(key).unwrap();
    write(&[&bytes[..], &[0]].concat(), 0o600);
    assert_eq!(code(home.open()), "key_invalid");
    write(&[7; 32], 0o600);
    assert_eq!(code(home.open()), "wrong_key");
    write(&bytes, 0o600);
    assert!(home.open().is_ok());
    let aside = home.paths.journal.with_extension("aside");
    fs::rename(&home.paths.journal, &aside).unwrap();
    assert_eq!(code(home.open()), "journal_missing");
    let init = Engine::init(&home.paths, home.clock(), Duration::ZERO);
    assert_eq!(code(init), "journal_missing");
    assert!(!home.paths.journal.exists());
    assert_eq!(home.key(), bytes);
}

#[test]
fn a_second_writer_is_busy_and_only_that_is_retryable() {
    let home = Home::new();
    let _first = home.init();
    let busy = home.open().err().unwrap();
    assert_eq!(
        (busy.code, busy.exit_code(), busy.retryable()),
        ("journal_writer_already_open", 3, true)
    );
    let started = Instant::now();
    assert_eq!(
        code(Engine::open(
            &home.paths,
            home.clock(),
            Duration::from_millis(300)
        )),
        "journal_writer_already_open"
    );
    assert!(started.elapsed() >= Duration::from_millis(150));
    let wait = Engine::open(&home.paths, home.clock(), Duration::from_secs(61));
    assert_eq!(code(wait), "usage");
    // The format probe takes the writer lock too, so it can't race an upgrade.
    let probe = journal::stored_format(&home.paths.journal, &home.key());
    assert_eq!(probe, Err("journal_writer_already_open".into()));
}

#[test]
fn a_newer_or_foreign_journal_is_refused() {
    let home = Home::new();
    drop(home.init());
    let path = home.paths.journal.join("journal.db");
    let cipher = VerifiedCipher::linked().unwrap();
    let db = cipher.open(&path, &home.key(), false).unwrap();
    db.execute(
        "UPDATE schema_meta SET value='7' WHERE key='schema_version'",
        &[],
    )
    .unwrap();
    drop(db);
    let newer = home.open().err().unwrap();
    assert_eq!(
        (newer.code, newer.exit_code()),
        ("journal_schema_version_blocked", 2)
    );
    assert_eq!(
        newer.newer_format.as_deref(),
        Some("Journal format 7 is newer than this build. Upgrade fatfish")
    );
    let read = Reader::open(&home.paths, home.clock(), Duration::ZERO);
    assert_eq!(
        read.err().map(|e| (e.code, e.newer_format)),
        Some((newer.code, newer.newer_format))
    );

    let home = Home::new();
    drop(home.init());
    let mut journal = Journal::open_at(
        &home.paths.journal,
        &home.key(),
        false,
        Box::new(home.clock()),
    )
    .unwrap();
    let id = "fa7f1500-0000-4000-8000-0000000000ff";
    let approved = json!({"source_id": id, "kind": "agent", "identity_method": "agent_feeder",
        "agent": {"feeder": "note"}, "approved_label": null, "approved_locator": null});
    let personal = WorkspaceId::parse("personal").unwrap();
    journal
        .register_source(&personal, &SourceId::parse(id).unwrap(), &approved)
        .unwrap();
    drop(journal);
    assert_eq!(code(home.open()), "workspace_mismatch");
    let read = Reader::open(&home.paths, home.clock(), Duration::ZERO);
    assert_eq!(code(read), "workspace_mismatch");
}

#[test]
fn ingest_rejects_lines_by_code_and_stores_no_secret() {
    let home = Home::new();
    let mut engine = home.init();
    let note = |rest: &str| format!(r#"{{"v":1,"feeder":"note","text":"x"{rest}}}"#);
    let long = |n| "a".repeat(n);
    let text = |t: &str| note("").replace(r#""x""#, &format!("\"{t}\""));
    let cases = [
        (note(",").replace(",}", ","), "invalid_json"),
        ("[1]".to_owned(), "invalid_json"),
        (note(r#","ref":7"#), "invalid_json"),
        (note(r#","agent":"ryan""#), "unknown_field"),
        (
            note(r#","ref":"a","item":{"locator":"b"}"#),
            "unknown_field",
        ),
        (note(r#","item":{"ref":"a","path":"b"}"#), "unknown_field"),
        (
            note(r#","v":2"#).replacen(r#""v":1,"#, "", 1),
            "unsupported_version",
        ),
        (note("").replace("note", "mail"), "unknown_feeder"),
        (note("").replace(r#""x""#, r#""""#), "empty_text"),
        (text(&long(32769)), "text_too_large"),
        (
            note(&format!(r#","item":{{"ref":"{}"}}"#, long(201))),
            "field_too_long",
        ),
        (note(r#","locator":"example/fatfish""#), "field_invalid"),
        (note(r#","item":{"ref":""}"#), "field_invalid"),
        (note(r#","item":{}"#), "field_invalid"),
        (note(r#","locator":"..""#), "field_invalid"),
        (note(r#","ref":"a\u001bb""#), "field_invalid"),
        (note(r#","ref":"secretcanaryq ghs_x""#), "secret_detected"),
        (
            note(r#","item":{"locator":"secretcanaryq-gho_x"}"#),
            "secret_detected",
        ),
    ];
    let secrets = [
        "-----BEGIN RSA PRIVATE KEY-----".to_owned(),
        "ghp_x".into(),
        "github_pat_x".into(),
        format!("sk-{}", long(20)),
        "sk-ant-x".into(),
        format!("AKIA{}", "A".repeat(16)),
        "xoxa-1".into(),
        "xoxb-1".into(),
        "xoxp-1".into(),
        "xoxr-1".into(),
        "xoxs-1".into(),
        format!("AIza{}", long(35)),
    ];
    let mut input = String::new();
    for (line, _) in &cases {
        input += &(line.clone() + "\n");
    }
    for secret in &secrets {
        input += &text(&format!("secretcanaryq {secret}"));
        input += "\n";
    }
    for plain in [
        "sk-short",
        "AKIAshort",
        "-----BEGIN PUBLIC KEY-----",
        "risk-taking",
    ] {
        input += &text(&format!("storedcanaryq {plain}"));
        input += "\n";
    }
    let results = engine.ingest(input.as_bytes()).unwrap();
    let expected = cases
        .iter()
        .map(|(_, c)| *c)
        .chain(secrets.iter().map(|_| "secret_detected"));
    for (result, code) in results.iter().zip(expected) {
        assert!(
            matches!(result, Status::Rejected(r) if r.code == code),
            "{code}"
        );
    }
    assert!(
        results[cases.len() + secrets.len()..]
            .iter()
            .all(|r| matches!(r, Status::Ok(_)))
    );
    let journal = engine.runtime.sink();
    assert_eq!(journal.page_hits("secretcanaryq"), 0);
    assert!(journal.page_hits("storedcanaryq") > 0);
    let lines = "[1]\n".repeat(500);
    assert_eq!(engine.ingest(lines.as_bytes()).unwrap().len(), 500);
    let lines = lines + "[1]";
    assert_eq!(code(engine.ingest(lines.as_bytes())), "batch_too_large");
    let big = text(&long(32000)) + "\n";
    assert_eq!(
        code(engine.ingest(big.repeat(263).as_bytes())),
        "batch_too_large"
    );
    assert_eq!(engine.recent(&Query::default()).unwrap().len(), 4);
}

#[test]
fn reads_filter_and_refuse_out_of_range_values() {
    let home = Home::new();
    let mut engine = home.init();
    let text = format!("alpha {}", "é".repeat(40));
    let lines = format!(
        "{}\n{}\n",
        json!({"v": 1, "feeder": "git", "text": text}),
        json!({"v": 1, "feeder": "note", "text": "alpha two"})
    );
    for line in lines.lines() {
        assert!(matches!(
            engine.ingest(line.as_bytes()).unwrap()[0],
            Status::Ok(_)
        ));
        home.clock.advance(2 * HOUR);
    }
    let count = |q: Query| engine.recent(&q).unwrap().len();
    assert_eq!(count(query(Some("3h"), &[])), 1);
    assert_eq!(count(query(Some("1d"), &[])), 2);
    assert_eq!(count(query(Some("2026-10-01T01:00:00Z"), &[])), 1);
    assert_eq!(count(query(None, &[Feeder::Git])), 1);
    let found = engine
        .search("alpha", &query(None, &[Feeder::Note]))
        .unwrap();
    assert_eq!(
        (found.len(), found[0].at.as_str()),
        (1, "2026-10-01T02:00:00Z")
    );
    let short = Query {
        snippet_bytes: 40,
        limit: 1,
        ..query(None, &[Feeder::Git])
    };
    let snippet = &engine.recent(&short).unwrap()[0].snippet;
    assert!(snippet.len() <= 40 && snippet.ends_with("..."));
    let bad = [
        Query {
            limit: 0,
            ..Query::default()
        },
        Query {
            limit: 51,
            ..Query::default()
        },
        Query {
            snippet_bytes: 39,
            ..Query::default()
        },
        Query {
            snippet_bytes: 2001,
            ..Query::default()
        },
        query(Some("yesterday"), &[]),
        query(Some("h"), &[]),
        query(Some("999999999999d"), &[]),
    ];
    for q in bad {
        assert_eq!(engine.recent(&q).err().map(|e| e.exit_code()), Some(64));
    }
    let edges = Query {
        limit: 50,
        snippet_bytes: 2000,
        ..Query::default()
    };
    assert_eq!(engine.recent(&edges).unwrap().len(), 2);
    for terms in ["a b c d e f g h i", "", &"a".repeat(513)] {
        assert_eq!(code(engine.search(terms, &Query::default())), "usage");
    }
}

#[test]
fn every_code_has_its_exit_and_anything_else_is_internal() {
    assert_eq!(
        [INGEST, BLOCKED, OTHER].map(|list| codes(list).count()),
        [20, 16, 3]
    );
    let exits = codes(INGEST)
        .map(|c| (c, 1))
        .chain(codes(BLOCKED).map(|c| (c, 2)));
    let other = [
        ("journal_writer_already_open", 3),
        ("usage", 64),
        ("budget_invalid", 64),
    ];
    for (code, exit) in exits.chain(other) {
        let error = Error::of(code);
        assert_eq!((error.code, error.exit_code()), (code, exit));
        let recover = code == "journal_snapshot_unavailable";
        assert_eq!(error.retryable(), exit == 3 || recover, "{code}");
        if let Some(journal) = journal::exit_code(code) {
            assert_eq!(journal, exit);
        }
    }
    for code in [
        "journal_migration_failed",
        "rekey_failed",
        "journal_upgrade_needs_space",
    ] {
        assert_eq!(journal::exit_code(code), Some(Error::of(code).exit_code()));
    }
    for (internal, code) in [
        ("sqlite_query_26", "wrong_key"),
        ("journal_missing_no_reset", "journal_missing"),
        ("inspector_query_invalid", "usage"),
        ("journal_scope_mismatch", "internal"),
    ] {
        assert_eq!(Error::of(internal).code, code);
    }
}

#[test]
fn version_reports_the_build_and_journal_format() {
    let version = serde_json::to_string(&Engine::version().unwrap()).unwrap();
    assert!(
        version.starts_with(concat!(
            r#"{"version":""#,
            env!("CARGO_PKG_VERSION"),
            r#"","git_sha":"#
        )),
        "{version}"
    );
    let value: serde_json::Value = serde_json::from_str(&version).unwrap();
    assert_eq!(
        (
            value["journal_format"].as_u64(),
            value["self_check"].as_str()
        ),
        (Some(6), Some("ok"))
    );
    assert!(
        value["cipher_version"]
            .as_str()
            .unwrap()
            .starts_with("4.19.0")
    );
}

fn push_rust_sources(dir: &Path, files: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|_| panic!("missing {}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        let meta =
            fs::symlink_metadata(&path).unwrap_or_else(|_| panic!("missing {}", path.display()));
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            push_rust_sources(&path, files);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
}

#[test]
fn the_engine_imports_nothing_personal_or_native() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![
        root.join("src/engine/mod.rs"),
        root.join("src/engine/ingest.rs"),
    ];
    let cli = root.join("src/bin/fatfish");
    let mut cli_files = Vec::new();
    push_rust_sources(&cli, &mut cli_files);
    assert!(
        !cli_files.is_empty(),
        "no Rust sources under {}",
        cli.display()
    );
    files.append(&mut cli_files);
    for path in &files {
        assert!(path.is_file(), "missing {}", path.display());
        let source = fs::read_to_string(path).unwrap();
        for banned in [
            "crate::owner",
            "owner_ui",
            "runtime::ax",
            "live_ax",
            "native_text",
            "enrolled_app",
            "\"personal\"",
        ] {
            assert!(!source.contains(banned), "{} uses {banned}", path.display());
        }
    }
}

/// The committed schema is Ive's BRA-188 v1.6 file plus BRA-238's `captured` and the shell,
/// transcript, codex and cursor feeders, with the title naming this file, and the reject goldens are Ive's v1.6
/// files, byte for byte
/// (pinned here: SHA256SUMS.txt lists frozen files only), and `Line::parse` accepts exactly
/// the lines the schema accepts. (The schema can't see byte caps or secrets, so no case
/// here turns on those.)
#[test]
fn the_parser_matches_the_ingest_schema() {
    use sha2::{Digest, Sha256};
    let raw = include_bytes!("../../schemas/ingest-line.v1.schema.json");
    let ive: [(&[u8], &str); 3] = [
        (
            raw,
            "2afdba1d26e0f8ca926c124bb16ea27ed88878a30b62f9e44279298248fd839d",
        ),
        (
            include_bytes!("../../tests/fixtures/bra188/ingest-reject.v1.jsonl"),
            "24518e223c607809d57f875957c1c32f84e395c7d3e8d1b5176dfb7935b4b09a",
        ),
        (
            include_bytes!("../../tests/fixtures/bra188/ingest-reject.v1.expected.json"),
            "3f869d061f7c51cbd53c2da3bc8c874476c27adf15c0fa19ebdb94b5c6ed2262",
        ),
    ];
    for (bytes, want) in ive {
        let digest: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(digest, want);
    }
    let schema = jsonschema::draft202012::new(&serde_json::from_slice(raw).unwrap()).unwrap();
    let rejects = include_str!("../../tests/fixtures/bra188/ingest-reject.v1.jsonl");
    let (long_ref, long_locator) = ("r".repeat(201), "l".repeat(513));
    let fields = [
        r#""ref":"a1b2""#,
        r#""locator":"fatfish""#,
        r#""ref":"a1b2","locator":"fat fish.rs""#,
        r#""item":{"ref":"a1b2"}"#,
        r#""item":{"locator":"...x"}"#,
        r#""ref":"..""#,
        r#""item":{"ref":"a1b2","locator":"fatfish"}"#,
        r#""ref":"ünï","item":{"locator":"fatfish"}"#,
        r#""item":{"ref":"a1b2","agent":"x"}"#,
        r#""agent":"x""#,
        r#""item":"a1b2""#,
        r#""ref":7"#,
        r#""ref":"""#,
        r#""item":{"ref":""}"#,
        r#""locator":"a/b""#,
        r#""item":{"locator":"a\\b"}"#,
        r#""locator":"..""#,
        r#""ref":"a\u0000""#,
        r#""ref":"a\u009f""#,
        &format!(r#""ref":"{long_ref}""#),
        &format!(r#""item":{{"locator":"{long_locator}"}}"#),
        r#""captured":"2026-10-01T09:12:00Z""#,
        r#""captured":"2026-10-01T09:12:00.5Z""#,
        r#""item":{"ref":"a1b2"},"captured":"2026-10-01T09:12:00Z""#,
        r#""captured":"2026-10-01T11:12:00+02:00""#,
        r#""captured":"2026-10-01t09:12:00Z""#,
        r#""captured":"2026-10-01""#,
        r#""captured":7"#,
        r#""item":{"ref":"a1b2","captured":"2026-10-01T09:12:00Z"}"#,
    ];
    let mut lines: Vec<String> = fields
        .iter()
        .map(|f| format!(r#"{{"v":1,"feeder":"git","text":"Fix the footer",{f}}}"#))
        .chain(rejects.lines().map(str::to_owned))
        .collect();
    lines.extend(
        [
            r#"{"v":1,"feeder":"note","text":"Plain note"}"#,
            r#"{"v":1,"feeder":"note","text":"Plain note","captured":"2026-10-01T09:12:00Z"}"#,
            r#"{"v":2,"feeder":"note","text":"Plain note"}"#,
            r#"{"v":1,"feeder":"mail","text":"Plain note"}"#,
            r#"{"v":1,"feeder":"note","text":""}"#,
            r#"{"v":1,"feeder":"note"}"#,
            r#"["v",1]"#,
            r#"{"v":1,"feeder":"git","gap":true}"#,
            r#"{"v":1,"feeder":"note","gap":true}"#,
            r#"{"v":1,"feeder":"mail","gap":true}"#,
            r#"{"v":1,"feeder":"git","gap":false}"#,
            r#"{"v":1,"feeder":"git","gap":true,"text":"x"}"#,
            r#"{"v":1,"gap":true}"#,
            r#"{"v":1,"feeder":"git","gap":1}"#,
            r#"{"v":1,"feeder":"shell","text":"make","captured":"2026-10-01T09:12:00Z"}"#,
            r#"{"v":1,"feeder":"transcript","text":"Fix it","captured":"2026-10-01T09:12:00Z"}"#,
            r#"{"v":1,"feeder":"transcript","text":"Fix it"}"#,
            r#"{"v":1,"feeder":"codex","text":"Fix it","captured":"2026-10-01T09:12:00Z"}"#,
            r#"{"v":1,"feeder":"codex","gap":true}"#,
            r#"{"v":1,"feeder":"window","text":"x","captured":"2026-10-01T09:12:00Z"}"#,
            r#"{"v":1,"feeder":"shell","gap":true}"#,
        ]
        .map(str::to_owned),
    );
    let mut rejected = 0;
    for line in &lines {
        let value: serde_json::Value = serde_json::from_str(line).unwrap();
        let parsed = Line::parse(line.as_bytes());
        rejected += usize::from(parsed.is_err());
        assert_eq!(schema.is_valid(&value), parsed.is_ok(), "{line}");
    }
    assert_eq!(rejected, 42);
}

/// A refused ref, locator or item names its field the way the copy does, so
/// the bin can print Ive's lines (BRA-188 v1.6 cases, plus the size caps).
#[test]
fn a_refused_field_is_named() {
    let expected: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/bra188/ingest-reject.v1.expected.json"
    ))
    .unwrap();
    let rejects = include_str!("../../tests/fixtures/bra188/ingest-reject.v1.jsonl");
    let issues = [
        Issue::Control,
        Issue::Dots,
        Issue::Empty,
        Issue::Dots,
        Issue::Control,
        Issue::Control,
        Issue::Control,
        Issue::Control,
        Issue::Control,
    ];
    for ((line, case), issue) in rejects
        .lines()
        .zip(expected["cases"].as_array().unwrap())
        .zip(issues)
    {
        let reject = Line::parse(line.as_bytes()).err().unwrap();
        assert_eq!(reject.code, case["code"]);
        assert_eq!(reject.field.map(|(name, _)| name), case["field"].as_str());
        assert_eq!(reject.field.map(|(_, i)| i), Some(issue), "{line}");
    }
    let long = |field: &str| {
        let line = format!(r#"{{"v":1,"feeder":"git","text":"x",{field}}}"#);
        Line::parse(line.as_bytes()).err().unwrap()
    };
    let ref_201 = format!(r#""item":{{"ref":"{}","locator":"a/b"}}"#, "r".repeat(201));
    let reject = long(&ref_201);
    assert_eq!(
        (reject.code, reject.field),
        ("field_too_long", Some(("item.ref", Issue::TooLong)))
    );
    let locator = long(r#""ref":"","locator":"a\\b""#);
    assert_eq!(locator.field, Some(("ref", Issue::Empty)));
    let over = format!(r#""ref":"","locator":"{}""#, "l".repeat(513));
    assert_eq!(long(&over).field, Some(("locator", Issue::TooLong)));
    let path = long(r#""ref":"a1","locator":"a\\b""#);
    assert_eq!(path.field, Some(("locator", Issue::Path)));
    let note = Line::new(
        Feeder::Note,
        Zeroizing::new("x".into()),
        None,
        Some(&"l".repeat(513)),
    );
    assert_eq!(note.err().unwrap().field, Some(("locator", Issue::TooLong)));
    assert_eq!(long(r#""ref":7"#), Reject::from("invalid_json"));
}

/// Every file in the journal directory: its name, length, mode and SHA-256.
fn journal_files(paths: &Paths) -> Vec<(String, u64, u32, String)> {
    use sha2::{Digest, Sha256};
    let mut files: Vec<_> = fs::read_dir(&paths.journal)
        .unwrap()
        .map(|e| e.unwrap())
        .map(|e| {
            let bytes = fs::read(e.path()).unwrap();
            let digest = Sha256::digest(&bytes);
            (
                e.file_name().into_string().unwrap(),
                bytes.len() as u64,
                e.metadata().unwrap().permissions().mode() & 0o777,
                digest.iter().map(|x| format!("{x:02x}")).collect(),
            )
        })
        .collect();
    files.sort();
    files
}

fn has(paths: &Paths, name: &str) -> bool {
    paths.journal.join(name).exists()
}

const NEWER: &str = "Journal format 7 is newer than this build. Upgrade fatfish";

/// A home whose journal says format 7 (newer than this build), with one note in it.
fn newer_home() -> Home {
    let home = Home::new();
    let mut engine = home.init();
    engine
        .ingest(br#"{"v":1,"feeder":"note","text":"Swapped the sleep"}"#)
        .unwrap();
    drop(engine);
    bump_to_seven(&home);
    home
}

fn bump_to_seven(home: &Home) {
    let cipher = VerifiedCipher::linked().unwrap();
    let db = cipher
        .open(&home.paths.journal.join("journal.db"), &home.key(), false)
        .unwrap();
    db.execute(
        "UPDATE schema_meta SET value='7' WHERE key='schema_version'",
        &[],
    )
    .unwrap();
}

/// A fresh home holding `from`'s key and the named journal files, copied while a writer
/// holds them open, so the WAL keeps its frames.
fn copied_home(from: &Home, names: &[&str]) -> Home {
    let home = Home::new();
    DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(&home.paths.journal)
        .unwrap();
    fs::copy(&from.paths.key, &home.paths.key).unwrap();
    for name in names {
        fs::copy(from.paths.journal.join(name), home.paths.journal.join(name)).unwrap();
    }
    home
}

fn blocked_with_line(result: Result<impl Sized, Error>) {
    let refused = result.err().expect("refused");
    assert_eq!(
        (
            refused.code,
            refused.exit_code(),
            refused.newer_format.as_deref()
        ),
        ("journal_schema_version_blocked", 2, Some(NEWER))
    );
}

/// The newer-format refusal reads the stored format through the snapshot view (BRA-206):
/// neither the dry run nor the open writes a byte or a file beside the journal, and the
/// upgrade line still comes through.
#[test]
fn newer_format_refusal_writes_nothing() {
    // Closed and checkpointed: no -wal or -shm (the immutable=1 view).
    let home = newer_home();
    let before = journal_files(&home.paths);
    assert!(!has(&home.paths, "journal.db-wal") && !has(&home.paths, "journal.db-shm"));
    blocked_with_line(Engine::preview_forget(
        &home.paths,
        home.clock(),
        Duration::ZERO,
        &Selector::All,
    ));
    assert_eq!(journal_files(&home.paths), before);
    blocked_with_line(home.open());
    assert_eq!(journal_files(&home.paths), before);
    let probe = journal::stored_format(&home.paths.journal, &home.key());
    assert_eq!(probe.as_deref(), Ok("7"));
    assert_eq!(journal_files(&home.paths), before);

    // A live WAL and its index, copied while the writer holds them (the readonly_shm=1 view).
    let live = Home::new();
    let mut engine = live.init();
    engine
        .ingest(br#"{"v":1,"feeder":"note","text":"Swapped the sleep"}"#)
        .unwrap();
    bump_to_seven(&live);
    let names = [
        "journal.db",
        "journal.db-wal",
        "journal.db-shm",
        "writer.lock",
    ];
    let home = copied_home(&live, &names);
    drop(engine);
    let before = journal_files(&home.paths);
    let wal = before.iter().find(|f| f.0 == "journal.db-wal").unwrap();
    assert!(wal.1 > 0, "live WAL");
    blocked_with_line(Engine::preview_forget(
        &home.paths,
        home.clock(),
        Duration::ZERO,
        &Selector::All,
    ));
    assert_eq!(journal_files(&home.paths), before);
    let probe = journal::stored_format(&home.paths.journal, &home.key());
    assert_eq!(probe.as_deref(), Ok("7"));
    assert_eq!(journal_files(&home.paths), before);
    // The open is a writer: its read-write open folds the WAL in and removes both files, as
    // before. The probe after it adds nothing.
    blocked_with_line(home.open());
    assert!(!has(&home.paths, "journal.db-wal") && !has(&home.paths, "journal.db-shm"));
}

/// WAL frames with no -shm (a killed writer whose index was removed): the snapshot view
/// refuses it, so the format probe falls back to the main file alone (`open_main_file`) and
/// still reads a format, and the open still recovers the journal and gives the newer-format
/// line. Neither returns journal_snapshot_unavailable.
#[test]
fn a_wal_without_its_index_is_still_probed_and_recovered() {
    let live = Home::new();
    let mut engine = live.init();
    engine
        .ingest(br#"{"v":1,"feeder":"note","text":"Swapped the sleep"}"#)
        .unwrap();
    bump_to_seven(&live);
    let names = ["journal.db", "journal.db-wal", "writer.lock"];
    let probed = copied_home(&live, &names);
    let opened = copied_home(&live, &names);
    let previewed = copied_home(&live, &names);
    drop(engine);
    for home in [&probed, &opened, &previewed] {
        assert!(
            fs::metadata(home.paths.journal.join("journal.db-wal"))
                .unwrap()
                .len()
                > 0
        );
        assert!(!has(&home.paths, "journal.db-shm"));
    }
    // The dry run alone refuses by name and writes nothing (BRA-199).
    let before = journal_files(&previewed.paths);
    let preview = Engine::preview_forget(
        &previewed.paths,
        previewed.clock(),
        Duration::ZERO,
        &Selector::All,
    );
    assert_eq!(code(preview), "journal_snapshot_unavailable");
    assert_eq!(journal_files(&previewed.paths), before);
    // With WAL frames but no -shm, the read-only fallback reads only the main file
    // (immutable=1), so a format bump that lives only in the WAL isn't visible. The open
    // path still folds the WAL in and refuses with the newer-format line.
    let before = journal_files(&probed.paths);
    let probe = journal::stored_format(&probed.paths.journal, &probed.key());
    assert_eq!(probe.as_deref(), Ok("6"));
    assert_eq!(journal_files(&probed.paths), before);
    // The open recovers the WAL; the newer-format line still comes through.
    blocked_with_line(opened.open());
    assert!(!has(&opened.paths, "journal.db-wal") && !has(&opened.paths, "journal.db-shm"));

    // At this build's format the same copy opens and keeps the WAL's rows.
    let live = Home::new();
    let mut engine = live.init();
    engine
        .ingest(br#"{"v":1,"feeder":"note","text":"Swapped the sleep"}"#)
        .unwrap();
    let home = copied_home(&live, &names);
    drop(engine);
    assert!(
        fs::metadata(home.paths.journal.join("journal.db-wal"))
            .unwrap()
            .len()
            > 0
    );
    let mut engine = home.open().unwrap();
    assert_eq!(engine.recent(&Query::default()).unwrap().len(), 1);
    assert_eq!(engine.forget(&Selector::All), gone(1, 0));
}

/// Restores the snapshot probe hook this guard replaced, including when the test panics.
#[must_use]
struct SnapshotProbeHook {
    previous: Option<&'static str>,
}

impl SnapshotProbeHook {
    fn set(reason: &'static str) -> Self {
        Self {
            previous: journal::force_snapshot_probe_error(Some(reason)),
        }
    }
}

impl Drop for SnapshotProbeHook {
    fn drop(&mut self) {
        journal::force_snapshot_probe_error(self.previous);
    }
}

/// A snapshot error other than journal_snapshot_unavailable must stay fail-closed: the probe
/// must not fall back to the main-file open. Kills the "fallback on any error" mutation of
/// the BRA-206 match arm.
#[test]
fn a_non_unavailable_snapshot_error_does_not_fall_back() {
    let home = newer_home();
    let before = journal_files(&home.paths);
    assert!(!has(&home.paths, "journal.db-wal") && !has(&home.paths, "journal.db-shm"));
    let probe = {
        let _hook = SnapshotProbeHook::set("injected_snapshot_error");
        journal::stored_format(&home.paths.journal, &home.key())
    };
    assert_eq!(probe, Err("injected_snapshot_error".into()));
    // No fallback: directory byte-identical, still no -wal/-shm.
    assert_eq!(journal_files(&home.paths), before);
    assert!(!has(&home.paths, "journal.db-wal") && !has(&home.paths, "journal.db-shm"));
}

/// A panic while the hook is set must not leave it set for the next test on this thread.
#[test]
fn a_panic_while_the_snapshot_probe_hook_is_set_clears_it() {
    let home = newer_home();
    let panicked = std::panic::catch_unwind(|| {
        let _hook = SnapshotProbeHook::set("injected_snapshot_error");
        panic!("snapshot probe hook");
    });
    assert!(panicked.is_err());
    assert_eq!(
        journal::stored_format(&home.paths.journal, &home.key()).as_deref(),
        Ok("7")
    );
}

/// An inner guard must put the outer reason back. Clearing to None would hide the outer hook.
#[test]
fn a_nested_snapshot_probe_hook_restores_the_outer_reason() {
    let home = newer_home();
    let _outer = SnapshotProbeHook::set("injected_snapshot_error");
    {
        let _inner = SnapshotProbeHook::set("other_snapshot_error");
        assert_eq!(
            journal::stored_format(&home.paths.journal, &home.key()),
            Err("other_snapshot_error".into())
        );
    }
    assert_eq!(
        journal::stored_format(&home.paths.journal, &home.key()),
        Err("injected_snapshot_error".into())
    );
}

fn git_captured(reference: &str, at: &str) -> String {
    format!(
        r#"{{"v":1,"feeder":"git","text":"Backfilled commit {reference}","ref":"{reference}","locator":"site","captured":"{at}"}}"#
    )
}

/// BRA-238: a git line's `captured` is its capture time, so `at`, `--since` and expiry use it.
/// recent orders by that time (BRA-241). A line without one is stamped now, as before, and a
/// ref is still its identity: re-sent, with or without `captured`, it is a dup.
#[test]
fn captured_is_the_capture_time() {
    let home = Home::new();
    let mut engine = home.init();
    let input = [
        git_captured("c2", "2026-09-28T00:00:00Z"),
        git_captured("c1", "2026-09-30T22:00:00Z"),
        r#"{"v":1,"feeder":"note","text":"Plain note, fed now","ref":"n1"}"#.into(),
    ]
    .join("\n");
    let results = engine.ingest(input.as_bytes()).unwrap();
    assert!(
        matches!(results[..], [Status::Ok(_), Status::Ok(_), Status::Ok(_)]),
        "{results:?}"
    );
    let shown = |engine: &Engine| -> Vec<(String, String)> {
        let hits = engine.recent(&Query::default()).unwrap();
        hits.into_iter()
            .map(|h| (h.reference.unwrap(), h.at))
            .collect()
    };
    let at = |r: &str, at: &str| (r.to_owned(), at.to_owned());
    assert_eq!(
        shown(&engine),
        [
            at("n1", "2026-10-01T00:00:00Z"),
            at("c1", "2026-09-30T22:00:00Z"),
            at("c2", "2026-09-28T00:00:00Z"),
        ]
    );
    let day = Brief {
        budget: 800,
        since: Some("1d".into()),
        ..Brief::default()
    };
    let brief = engine.context("", &day).unwrap();
    assert!(
        brief.contains("\n- [git c1] Backfilled commit c1"),
        "{brief}"
    );
    assert!(!brief.contains("[git c2]"), "{brief}");

    let again = [
        git_captured("c1", "2026-09-30T22:00:00Z"),
        git_captured("c2", "2026-09-29T00:00:00Z"),
        r#"{"v":1,"feeder":"git","text":"Backfilled commit c1","ref":"c1"}"#.into(),
    ]
    .join("\n");
    let results = engine.ingest(again.as_bytes()).unwrap();
    assert!(
        matches!(
            results[..],
            [Status::Dup(_), Status::Dup(_), Status::Dup(_)]
        ),
        "{results:?}"
    );

    // c2 expires 30 days after its commit time, not 30 days after it was fed.
    home.set("2026-10-28T00:00:00Z");
    assert_eq!(
        shown(&engine),
        [
            at("n1", "2026-10-01T00:00:00Z"),
            at("c1", "2026-09-30T22:00:00Z")
        ]
    );
}

/// BRA-241: recent and the context newest-first fallback order by captured time, not store
/// order. A note fed before a git backfill stays above those older commits.
#[test]
fn recent_and_context_order_by_captured_time() {
    let home = Home::new();
    let mut engine = home.init();
    let note = br#"{"v":1,"feeder":"note","text":"Note before backfill","ref":"n1"}"#;
    assert!(matches!(engine.ingest(note).unwrap()[..], [Status::Ok(_)]));
    // Oldest commits first, as feed-git sends them; both older than the note's wall time.
    let backfill = [
        git_captured("c_old", "2026-09-20T00:00:00Z"),
        git_captured("c_mid", "2026-09-28T00:00:00Z"),
    ]
    .join("\n");
    let results = engine.ingest(backfill.as_bytes()).unwrap();
    assert!(
        results.iter().all(|r| matches!(r, Status::Ok(_))),
        "{results:?}"
    );
    let refs = |engine: &Engine| -> Vec<String> {
        engine
            .recent(&Query::default())
            .unwrap()
            .into_iter()
            .map(|h| h.reference.unwrap())
            .collect()
    };
    assert_eq!(
        refs(&engine),
        vec!["n1".to_owned(), "c_mid".to_owned(), "c_old".to_owned()],
        "recent must be newest captured first, not last-ingested first"
    );
    let day = Brief {
        budget: 800,
        since: Some("30d".into()),
        ..Brief::default()
    };
    let brief = engine.context("", &day).unwrap();
    let at = |needle: &str| brief.find(needle).expect(needle);
    assert!(
        at("Note before backfill") < at("Backfilled commit c_mid")
            && at("Backfilled commit c_mid") < at("Backfilled commit c_old"),
        "{brief}"
    );
}

/// A future-dated git commit is refused at intake (BRA-238 Issue::Future), so under BRA-241's
/// captured-time order it cannot outrank a fresh note in recent or the context fallback.
#[test]
fn a_future_dated_commit_cannot_outrank_a_fresh_note() {
    let home = Home::new();
    let mut engine = home.init();
    let note = br#"{"v":1,"feeder":"note","text":"Fresh note","ref":"n1"}"#;
    assert!(matches!(engine.ingest(note).unwrap()[..], [Status::Ok(_)]));
    let results = engine
        .ingest(git_captured("c_future", "2099-01-01T00:00:00Z").as_bytes())
        .unwrap();
    assert_eq!(
        results,
        [Status::Rejected(Reject {
            code: "field_invalid",
            field: Some(("captured", Issue::Future)),
        })]
    );
    let recent = engine.recent(&Query::default()).unwrap();
    assert_eq!(recent[0].reference.as_deref(), Some("n1"));
    let refs: Vec<_> = recent.iter().map(|h| h.reference.as_deref()).collect();
    assert_eq!(refs, [Some("n1")]);
    assert!(
        recent
            .iter()
            .all(|h| !h.snippet.contains("Backfilled commit c_future"))
    );
    let day = Brief {
        budget: 800,
        since: Some("30d".into()),
        ..Brief::default()
    };
    let brief = engine.context("", &day).unwrap();
    assert!(brief.contains("Fresh note"), "{brief}");
    assert!(
        !brief.contains("c_future") && !brief.contains("Backfilled commit c_future"),
        "{brief}"
    );
}

/// BRA-238: `captured` in the future or already past the 30-day retention, by the engine's
/// clock, is `field_invalid`, and so is one not in UTC; on a note it is an unknown field.
/// Nothing of a refused line is stored.
#[test]
fn captured_out_of_window_or_off_git_is_rejected() {
    let home = Home::new();
    let mut engine = home.init();
    let refused = |issue| {
        Status::Rejected(Reject {
            code: "field_invalid",
            field: Some(("captured", issue)),
        })
    };
    let note = r#"{"v":1,"feeder":"note","text":"x","captured":"2026-09-30T00:00:00Z"}"#;
    let input = [
        git_captured("future", "2026-10-01T00:00:00.000000001Z"),
        git_captured("now", "2026-10-01T00:00:00Z"),
        git_captured("expired", "2026-09-01T00:00:00Z"),
        git_captured("inside", "2026-09-01T00:00:01Z"),
        git_captured("offset", "2026-09-30T02:00:00+02:00"),
        note.into(),
    ]
    .join("\n");
    let results = engine.ingest(input.as_bytes()).unwrap();
    assert_eq!(results[0], refused(Issue::Future));
    assert!(matches!(results[1], Status::Ok(_)), "{results:?}");
    assert_eq!(results[2], refused(Issue::Expired));
    assert!(matches!(results[3], Status::Ok(_)), "{results:?}");
    assert_eq!(results[4], refused(Issue::Time));
    assert_eq!(results[5], Status::Rejected(Reject::from("unknown_field")));
    let stored: Vec<_> = engine.recent(&Query::default()).unwrap();
    let stored: Vec<_> = stored
        .iter()
        .map(|h| h.reference.as_deref().unwrap())
        .collect();
    // BRA-241: newest captured first ("now" is Oct 1; "inside" is Sep 1).
    assert_eq!(stored, ["now", "inside"]);
}

/// George P2-1 (BRA-242): the window check comes before the dup check, so an already-stored
/// ref re-sent with a `captured` past retention or in the future is `field_invalid`, not a
/// `dup`, and the stored copy is left as it was.
#[test]
fn a_stored_ref_resent_with_captured_out_of_window_is_refused_not_dup() {
    let home = Home::new();
    let mut engine = home.init();
    let first = engine
        .ingest(git_captured("c1", "2026-09-30T22:00:00Z").as_bytes())
        .unwrap();
    assert!(matches!(first[..], [Status::Ok(_)]), "{first:?}");
    let refused = |issue| {
        Status::Rejected(Reject {
            code: "field_invalid",
            field: Some(("captured", issue)),
        })
    };
    let again = [
        git_captured("c1", "2026-09-01T00:00:00Z"),
        git_captured("c1", "2026-10-01T00:00:01Z"),
    ]
    .join("\n");
    let results = engine.ingest(again.as_bytes()).unwrap();
    assert_eq!(results, [refused(Issue::Expired), refused(Issue::Future)]);
    let hits = engine.recent(&Query::default()).unwrap();
    let stored: Vec<_> = hits
        .iter()
        .map(|h| (h.reference.as_deref().unwrap(), h.at.as_str()))
        .collect();
    assert_eq!(stored, [("c1", "2026-09-30T22:00:00Z")]);
}

/// George P3-1 (BRA-242): a `captured` that isn't a real UTC time is `field_invalid`
/// (`Issue::Time`) and stores nothing: month 13, February 30 (and September 31, which is
/// inside the window) and a lowercase `z`.
#[test]
fn captured_that_is_not_a_real_utc_time_is_refused() {
    let home = Home::new();
    let mut engine = home.init();
    let input = [
        git_captured("month13", "2026-13-01T00:00:00Z"),
        git_captured("feb30", "2026-02-30T00:00:00Z"),
        git_captured("sep31", "2026-09-31T00:00:00Z"),
        git_captured("lowerz", "2026-09-30T00:00:00z"),
    ]
    .join("\n");
    let results = engine.ingest(input.as_bytes()).unwrap();
    let time = || {
        Status::Rejected(Reject {
            code: "field_invalid",
            field: Some(("captured", Issue::Time)),
        })
    };
    assert_eq!(results, [time(), time(), time(), time()]);
    assert!(engine.recent(&Query::default()).unwrap().is_empty());
}
