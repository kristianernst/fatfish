use super::*;
use crate::policy::clock::ManualClock;
use crate::runtime::sink::Item;
use crate::storage::VerifiedCipher;
use crate::storage::host::{TempDir, random_uuid};
use std::os::unix::fs::{PermissionsExt, symlink};

/// 2026-10-01T00:00:00Z in Unix nanoseconds.
const OCT_1: u64 = 1_790_812_800_000_000_000;
const HOUR: u64 = 3_600_000_000_000;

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
    assert_eq!(engine.forget(&Selector::Id(id.clone())), Ok(1));
    assert!(
        engine
            .search("footer canary", &Query::default())
            .unwrap()
            .is_empty()
    );
    assert_eq!(engine.forget(&Selector::Id(id.clone())), Ok(0));
    assert_eq!(engine.forget(&Selector::Feeder(Feeder::Note)), Ok(1));
    assert!(matches!(engine.ingest(input).unwrap()[0], Status::Ok(_)));
    assert_eq!(engine.forget(&Selector::All), Ok(2));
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
    let line = Line::parse(br#"{"v":1,"feeder":"git","text":"second","ref":"abc"}"#).unwrap();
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
        (note("").replace("note", "shell"), "unknown_feeder"),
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
        assert_eq!(*result, Status::Rejected(code));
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
