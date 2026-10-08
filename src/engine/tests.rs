use super::*;
use crate::policy::clock::ManualClock;
use crate::storage::VerifiedCipher;
use crate::storage::host::{TempDir, random_uuid};
use std::os::unix::fs::{PermissionsExt, symlink};

/// 2026-10-01T00:00:00Z in Unix nanoseconds.
const OCT_1: u64 = 1_790_812_800_000_000_000;

struct Home {
    _dir: TempDir,
    paths: Paths,
    clock: Rc<ManualClock>,
}

impl Home {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("fatfish-engine-{}", random_uuid().unwrap()));
        Self {
            paths: Paths::under(&dir).unwrap(),
            _dir: TempDir(dir),
            clock: Rc::new(ManualClock::new(OCT_1)),
        }
    }
    fn clock(&self) -> Rc<dyn WallClock> {
        self.clock.clone()
    }
    fn init(&self) -> Engine {
        let (engine, init) = Engine::init(&self.paths, self.clock(), Duration::ZERO).unwrap();
        assert!(matches!(init, Init::Created));
        engine
    }
    fn open(&self) -> Result<Engine, Error> {
        Engine::open(&self.paths, self.clock(), Duration::ZERO)
    }
    fn key(&self) -> Vec<u8> {
        fs::read(&self.paths.key).unwrap()
    }
}

fn code<T>(result: Result<T, Error>) -> &'static str {
    result.err().expect("refused").code
}

#[test]
fn init_creates_once_then_only_opens() {
    let home = Home::new();
    let mut engine = home.init();
    assert_eq!(engine.forget(&Selector::All), Ok(0));
    drop(engine);
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        (mode(&home.paths.key), mode(&home.paths.journal)),
        (0o600, 0o700)
    );
    let (_, init) = Engine::init(&home.paths, home.clock(), Duration::ZERO).unwrap();
    assert!(matches!(init, Init::AlreadyInitialized));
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
        "UPDATE schema_meta SET value='4' WHERE key='schema_version'",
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
        Some("Journal format 4 is newer than this build. Upgrade fatfish")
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
    let id = "fa7f1500-0000-4000-8000-000000000003";
    let approved = json!({"source_id": id, "kind": "agent", "identity_method": "agent_feeder",
        "agent": {"feeder": "note"}, "approved_label": null, "approved_locator": null});
    let personal = WorkspaceId::parse("personal").unwrap();
    journal
        .register_source(&personal, &SourceId::parse(id).unwrap(), &approved)
        .unwrap();
    drop(journal);
    assert_eq!(code(home.open()), "workspace_mismatch");
}

#[test]
fn every_code_has_its_exit_and_anything_else_is_internal() {
    assert_eq!(
        [INGEST, BLOCKED, OTHER].map(|list| codes(list).count()),
        [10, 14, 3]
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
        assert_eq!(error.retryable(), exit == 3);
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
        version.starts_with(r#"{"version":"0.1.0","git_sha":"#),
        "{version}"
    );
    let value: serde_json::Value = serde_json::from_str(&version).unwrap();
    assert_eq!(
        (
            value["journal_format"].as_u64(),
            value["self_check"].as_str()
        ),
        (Some(3), Some("ok"))
    );
    assert!(
        value["cipher_version"]
            .as_str()
            .unwrap()
            .starts_with("4.19.0")
    );
}

#[test]
fn the_engine_imports_nothing_personal_or_native() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = [
        root.join("src/engine/mod.rs"),
        root.join("src/engine/ingest.rs"),
        root.join("src/bin/fatfish.rs"),
    ];
    for path in files.iter().filter(|p| p.exists()) {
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
