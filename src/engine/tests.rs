use super::*;
use crate::policy::clock::ManualClock;
use crate::runtime::sink::Item;
use crate::storage::host::{TempDir, random_uuid};
use crate::storage::{Cell, VerifiedCipher};
use std::os::unix::fs::{PermissionsExt, symlink};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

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
    assert_eq!(engine.forget(&Selector::Id(id.clone())), Ok((1, 0)));
    assert!(
        engine
            .search("footer canary", &Query::default())
            .unwrap()
            .is_empty()
    );
    assert_eq!(engine.forget(&Selector::Id(id.clone())), Ok((0, 0)));
    assert_eq!(engine.forget(&Selector::Feeder(Feeder::Note)), Ok((1, 0)));
    assert!(matches!(engine.ingest(input).unwrap()[0], Status::Ok(_)));
    assert_eq!(engine.forget(&Selector::All), Ok((2, 0)));
}

#[test]
fn init_creates_once_then_only_opens() {
    let home = Home::new();
    let mut engine = home.init();
    assert_eq!(engine.forget(&Selector::All), Ok((0, 0)));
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
    assert_eq!(engine.forget(&Selector::Feeder(Feeder::Git)), Ok((0, 0)));
    let line = Line::parse(br#"{"v":1,"feeder":"note","text":"kept"}"#).unwrap();
    assert!(matches!(engine.store(&line).unwrap(), Status::Ok(_)));
    assert_eq!(engine.forget(&Selector::Feeder(Feeder::Note)), Ok((1, 0)));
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
    assert_eq!(engine.forget(&Selector::All), Ok((0, 1)));
    assert!(!copy.exists());
    assert_eq!(engine.forget(&Selector::All), Ok((0, 0)));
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
    let id = "fa7f1500-0000-4000-8000-000000000003";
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
        [10, 16, 3]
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

/// The committed schema and reject goldens are Ive's BRA-188 v1.6 files,
/// byte for byte (pinned here: SHA256SUMS.txt lists frozen files only), and
/// `Line::parse` accepts exactly the lines the schema accepts. (The schema
/// can't see byte caps or secrets, so no case here turns on those.)
#[test]
fn the_parser_matches_the_ingest_schema() {
    use sha2::{Digest, Sha256};
    let raw = include_bytes!("../../schemas/ingest-line.v1.schema.json");
    let ive: [(&[u8], &str); 3] = [
        (
            raw,
            "5cd3051b0bd48bc8af2ec27943963f16c0b86a3121970f75016e107618868271",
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
    ];
    let mut lines: Vec<String> = fields
        .iter()
        .map(|f| format!(r#"{{"v":1,"feeder":"git","text":"Fix the footer",{f}}}"#))
        .chain(rejects.lines().map(str::to_owned))
        .collect();
    lines.extend(
        [
            r#"{"v":1,"feeder":"note","text":"Plain note"}"#,
            r#"{"v":2,"feeder":"note","text":"Plain note"}"#,
            r#"{"v":1,"feeder":"mail","text":"Plain note"}"#,
            r#"{"v":1,"feeder":"note","text":""}"#,
            r#"{"v":1,"feeder":"note"}"#,
            r#"["v",1]"#,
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
    assert_eq!(rejected, 28);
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

fn unix_ns(at: &str) -> u64 {
    let at = OffsetDateTime::parse(at, &Rfc3339).unwrap();
    u64::try_from(at.unix_timestamp_nanos()).unwrap()
}

fn bra188(name: &str) -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/bra188/");
    fs::read_to_string(format!("{path}{name}")).unwrap()
}

/// BRA-188's corpus, each line ingested at its captured_at; the clock ends at frozen_now,
/// 2026-10-08T09:30:00+02:00.
fn corpus() -> (Home, Engine) {
    let captured = bra188("corpus.captured_at.txt");
    let times: Vec<&str> = captured.lines().collect();
    let home = Home::at(unix_ns(times[0]));
    let mut engine = home.init();
    for (line, at) in bra188("corpus.jsonl").lines().zip(&times) {
        home.set(at);
        let results = engine.ingest(line.as_bytes()).unwrap();
        assert!(matches!(results[..], [Status::Ok(_)]), "{line}");
    }
    assert_eq!(times.len(), 249);
    home.set("2026-10-08T07:30:00Z");
    (home, engine)
}

fn brief(since: Option<&str>, budget: usize) -> Brief {
    Brief {
        budget,
        since: since.map(str::to_owned),
        ..Brief::default()
    }
}

/// BRA-188's context goldens. The journal stores one FTS row per distinct text (payload
/// dedupe), so bm25 scores five of them differently from Ive's generator, which indexed every
/// corpus line: those five swap lines. Their engine order is in tests/fixtures/bra187 (the
/// generator rerun on a deduped index gives the same bytes), and each is a line permutation
/// of its BRA-188 golden, byte for byte.
#[test]
fn context_matches_the_bra188_goldens() {
    let (_home, engine) = corpus();
    let fix = "fix auth token refresh test";
    let release = "release notes v0.4";
    let pickup = "handoff wip context";
    for (file, terms, since, budget, swapped) in [
        ("context-fix-200.md", fix, None, 200, false),
        ("context-fix-800.md", fix, None, 800, true),
        ("context-fix-4000.md", fix, None, 4000, true),
        ("context-release-200.md", release, None, 200, true),
        ("context-release-800.md", release, None, 800, true),
        ("context-release-4000.md", release, None, 4000, true),
        ("context-pickup-200.md", pickup, Some("1d"), 200, false),
        ("context-pickup-800.md", pickup, Some("1d"), 800, false),
        ("context-pickup-4000.md", pickup, Some("1d"), 4000, false),
        ("context-recent-800.md", "", Some("1d"), 800, false),
        (
            "context-empty-800.md",
            "deploy kubernetes",
            None,
            800,
            false,
        ),
    ] {
        let brief = engine.context(terms, &brief(since, budget)).unwrap();
        let golden = bra188(file);
        if swapped {
            let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/bra187/");
            let ours = fs::read_to_string(format!("{path}{file}")).unwrap();
            assert_eq!(brief, ours, "{file}");
            assert_ne!(brief, golden, "{file}: no longer swapped");
            let lines = |text: &str| {
                let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
                lines.sort();
                lines
            };
            assert_eq!(lines(&brief), lines(&golden), "{file}");
            assert_eq!(brief.len(), golden.len(), "{file}");
        } else {
            assert_eq!(brief, golden, "{file}");
        }
        assert!(brief.len() <= budget * 4, "{file}");
    }
}

/// An engine whose clock starts at `at`, with nothing stored.
fn home_at(at: &str) -> (Home, Engine) {
    let home = Home::at(unix_ns(at));
    let engine = home.init();
    (home, engine)
}

fn ingest_at(home: &Home, engine: &mut Engine, at: &str, line: &str) {
    home.set(at);
    let results = engine.ingest(line.as_bytes()).unwrap();
    assert!(matches!(results[..], [Status::Ok(_)]), "{line}");
}

fn git(text: &str, sha: &str, repo: &str) -> String {
    format!(r#"{{"v":1,"feeder":"git","text":"{text}","ref":"{sha}","locator":"{repo}"}}"#)
}

fn note(text: &str) -> String {
    format!(r#"{{"v":1,"feeder":"note","text":"{text}"}}"#)
}

/// One source as the status tests compare it: feeder, state, locators, last event, failure.
type Row<'a> = (Feeder, &'static str, u64, Option<&'a str>, Option<&'a str>);

fn sources(health: &Health) -> Vec<Row<'_>> {
    let state = |s: &State| match s {
        State::Live => "live",
        State::Idle => "idle",
        State::Failed => "failed",
        State::NotConnected => "not_connected",
    };
    health
        .sources
        .iter()
        .map(|s| {
            let (last, failed) = (s.last_event_at.as_deref(), s.failed_at.as_deref());
            (s.feeder, state(&s.state), s.locators, last, failed)
        })
        .collect()
}

/// BRA-188 status-healthy: created Oct 1 09:12 local, no gaps, git last at 14:56 across 3
/// repos, note last at 14:00; now 15:00 (all +02:00).
#[test]
fn status_healthy() {
    let (home, mut engine) = home_at("2026-10-01T07:12:00Z");
    ingest_at(
        &home,
        &mut engine,
        "2026-10-01T07:12:00Z",
        &git("First", "a000001", "fatfish"),
    );
    ingest_at(
        &home,
        &mut engine,
        "2026-10-08T11:00:00Z",
        &git("Second", "a000002", "site"),
    );
    ingest_at(&home, &mut engine, "2026-10-08T12:00:00Z", &note("Handoff"));
    ingest_at(
        &home,
        &mut engine,
        "2026-10-08T12:30:00Z",
        &git("Again", "a000004", "site"),
    );
    ingest_at(
        &home,
        &mut engine,
        "2026-10-08T12:56:00Z",
        &git("Third", "a000003", "infra"),
    );
    home.set("2026-10-08T13:00:00Z");
    let health = engine.status().unwrap();
    assert_eq!(health.generated_at, "2026-10-08T13:00:00Z");
    let Continuity::Healthy { since } = &health.continuity else {
        panic!("not healthy")
    };
    assert_eq!(since, "2026-10-01T07:12:00Z");
    assert_eq!(
        sources(&health),
        [
            (Feeder::Git, "live", 3, Some("2026-10-08T12:56:00Z"), None),
            (Feeder::Note, "live", 0, Some("2026-10-08T12:00:00Z"), None),
        ]
    );
    assert_eq!(health.upgrade_marker, None);
    // 24 hours after its last event a source is still live; a second later it is idle.
    home.set("2026-10-09T12:00:00Z");
    assert_eq!(sources(&engine.status().unwrap())[1].1, "live");
    home.set("2026-10-09T12:00:01Z");
    assert_eq!(sources(&engine.status().unwrap())[1].1, "idle");
}

/// BRA-188 status-gap and status-gap-no-feeder: git last at 09:38, note at 08:50, a gap
/// record at 09:40; now 10:05 (+02:00).
#[test]
fn status_gap_with_and_without_a_feeder() {
    for feeder in [Some("git"), None] {
        let (home, mut engine) = home_at("2026-10-08T06:00:00Z");
        ingest_at(
            &home,
            &mut engine,
            "2026-10-08T06:00:00Z",
            &git("A", "b000001", "fatfish"),
        );
        ingest_at(
            &home,
            &mut engine,
            "2026-10-08T06:10:00Z",
            &git("B", "b000002", "site"),
        );
        ingest_at(&home, &mut engine, "2026-10-08T06:50:00Z", &note("Handoff"));
        ingest_at(
            &home,
            &mut engine,
            "2026-10-08T07:38:00Z",
            &git("C", "b000003", "infra"),
        );
        let id = "00000000-0000-4000-8000-000000000042";
        let at = "2026-10-08T07:40:00Z";
        let journal = engine.runtime.sink();
        journal.insert_gap(id, at, "adapter_unavailable", feeder);
        home.set("2026-10-08T08:05:00Z");
        let health = engine.status().unwrap();
        let Continuity::Gap(gap) = &health.continuity else {
            panic!("no gap")
        };
        let named = feeder.map(|_| Feeder::Git);
        assert_eq!(
            (
                gap.gap_id.as_str(),
                gap.since.as_str(),
                gap.feeder,
                gap.reason.as_str()
            ),
            (id, at, named, "adapter_unavailable")
        );
        let (git_state, failed) = match feeder {
            Some(_) => ("failed", Some(at)),
            None => ("live", None),
        };
        assert_eq!(
            sources(&health),
            [
                (
                    Feeder::Git,
                    git_state,
                    3,
                    Some("2026-10-08T07:38:00Z"),
                    failed
                ),
                (Feeder::Note, "live", 0, Some("2026-10-08T06:50:00Z"), None),
            ]
        );
        // A commit from the gap's feeder after it (any feeder, when it names none) closes it:
        // continuous since the gap.
        ingest_at(
            &home,
            &mut engine,
            "2026-10-08T08:10:00Z",
            &git("D", "b000004", "site"),
        );
        let health = engine.status().unwrap();
        let Continuity::Healthy { since } = &health.continuity else {
            panic!("still a gap")
        };
        assert_eq!(since, at);
        assert_eq!(sources(&health)[0].1, "live");
    }
}

/// A gap opened by a note feeder stays open while only git commits, and the oldest open gap
/// is the one shown; a gap at its feeder's last event, or a pause, is never a gap. Once all
/// close, continuous since the newest.
#[test]
fn status_gap_rules() {
    let (home, mut engine) = home_at("2026-10-08T06:00:00Z");
    ingest_at(&home, &mut engine, "2026-10-08T06:00:00Z", &note("Handoff"));
    let journal = engine.runtime.sink();
    journal.insert_gap("g0", "2026-10-08T06:00:00Z", "timeout", Some("note"));
    journal.insert_gap("g1", "2026-10-08T06:30:00Z", "paused", None);
    home.set("2026-10-08T07:00:00Z");
    assert!(matches!(
        engine.status().unwrap().continuity,
        Continuity::Healthy { .. }
    ));
    let journal = engine.runtime.sink();
    journal.insert_gap("g2", "2026-10-08T07:00:00Z", "timeout", Some("note"));
    ingest_at(
        &home,
        &mut engine,
        "2026-10-08T07:10:00Z",
        &git("A", "c000001", "fatfish"),
    );
    let journal = engine.runtime.sink();
    journal.insert_gap("g3", "2026-10-08T07:05:00Z", "timeout", Some("note"));
    let health = engine.status().unwrap();
    let Continuity::Gap(gap) = &health.continuity else {
        panic!("no gap")
    };
    assert_eq!(
        (gap.gap_id.as_str(), gap.feeder),
        ("g2", Some(Feeder::Note))
    );
    assert_eq!(sources(&health)[1].1, "failed");
    assert_eq!(sources(&health)[0].1, "live");
    ingest_at(&home, &mut engine, "2026-10-08T07:20:00Z", &note("Back"));
    let Continuity::Healthy { since } = engine.status().unwrap().continuity else {
        panic!("still a gap")
    };
    assert_eq!(since, "2026-10-08T07:05:00Z");
}

/// An empty journal says so; the engine itself refuses budgets outside 100 to 4000.
#[test]
fn context_on_an_empty_journal_and_out_of_range_budgets() {
    let (_home, engine) = home_at("2026-10-08T13:00:00Z");
    let out = engine.context("deploy", &Brief::default()).unwrap();
    assert_eq!(out, "fatfish context for: deploy. Nothing captured yet.\n");
    for budget in [99, 4001] {
        let error = engine.context("deploy", &brief(None, budget)).unwrap_err();
        assert_eq!(error.code, "budget_invalid");
    }
}

/// BRA-188 status-empty: set up, nothing stored. A stuck upgrade marker is surfaced.
#[test]
fn status_first_run_and_a_stuck_marker() {
    let (home, engine) = home_at("2026-10-08T13:00:00Z");
    let health = engine.status().unwrap();
    assert!(matches!(health.continuity, Continuity::FirstRun));
    assert_eq!(
        sources(&health),
        [
            (Feeder::Git, "not_connected", 0, None, None),
            (Feeder::Note, "not_connected", 0, None, None),
        ]
    );
    assert_eq!(health.upgrade_marker, None);
    // The file that is actually left is named.
    for name in ["journal.upgrade-pending", "journal.rekey-pending"] {
        let marker = home.paths.journal.join(name);
        fs::File::create(&marker).unwrap();
        assert_eq!(
            engine.status().unwrap().upgrade_marker,
            Some(marker.clone())
        );
        fs::remove_file(&marker).unwrap();
    }
}

/// A note from Sep 1 with a gap after it, a note from Sep 20, gaps either side of 7 days, and
/// a pre-upgrade copy; the writer is closed and the clock is at Oct 8, past the first note's
/// 30 days and the first gap's 7.
fn store_with_rows_due() -> Home {
    let (home, mut engine) = home_at("2026-09-01T06:00:00Z");
    ingest_at(
        &home,
        &mut engine,
        "2026-09-01T06:00:00Z",
        &note("Old handoff"),
    );
    ingest_at(
        &home,
        &mut engine,
        "2026-09-20T06:00:00Z",
        &note("New handoff"),
    );
    // After the last ingest, whose commit would expire it. Gaps go 7 days after they end:
    // on Oct 8 07:00, g-edge just went, g-kept stays.
    let journal = engine.runtime.sink();
    journal.insert_gap("g-old", "2026-09-01T07:00:00Z", "timeout", Some("note"));
    journal.insert_gap("g-edge", "2026-10-01T07:00:00Z", "paused", None);
    journal.insert_gap("g-kept", "2026-10-01T07:00:01Z", "paused", None);
    drop(engine);
    fs::write(home.paths.journal.join("journal.pre-upgrade.db"), b"copy").unwrap();
    home.set("2026-10-08T07:00:00Z");
    home
}

/// Every row of every table but the full-text index's, read without writing.
fn tables(home: &Home) -> Vec<(String, Vec<Vec<Cell>>)> {
    let cipher = VerifiedCipher::linked().unwrap();
    let path = home.paths.journal.join("journal.db");
    let db = cipher.open_snapshot(&path, &home.key()).unwrap();
    let names = "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'text_search%' ORDER BY name";
    let names = db.query(names, &[]).unwrap();
    names
        .iter()
        .map(|row| {
            let Cell::Text(name) = &row[0] else {
                panic!("table name")
            };
            let rows = db.query(&format!("SELECT * FROM {name}"), &[]).unwrap();
            (name.clone(), rows)
        })
        .collect()
}

fn reader(home: &Home) -> Reader {
    Reader::open(&home.paths, home.clock(), Duration::ZERO).unwrap_or_else(|e| panic!("{e:?}"))
}

fn gap_ids(reader: &Reader) -> Vec<String> {
    let gaps = reader.journal().gaps().unwrap();
    gaps.into_iter().map(|gap| gap.gap_id).collect()
}

fn texts(hits: &[Hit]) -> Vec<&str> {
    hits.iter().map(|hit| hit.snippet.as_str()).collect()
}

/// BRA-187: with rows due, a read runs expiry alone. The due rows and the copy are gone;
/// every other row is as it was (only expiry's cleanup flag moves), sources and control
/// state included.
#[test]
fn a_read_with_rows_due_only_expires_them() {
    let home = store_with_rows_due();
    let before = tables(&home);
    let reader = reader(&home);
    assert_eq!(
        texts(&reader.recent(&Query::default()).unwrap()),
        ["New handoff"]
    );
    assert_eq!(gap_ids(&reader), ["g-kept"]);
    drop(reader);
    assert!(!home.paths.journal.join("journal.pre-upgrade.db").exists());
    let after = tables(&home);
    let names = |t: &[(String, Vec<Vec<Cell>>)]| -> Vec<String> {
        t.iter().map(|(name, _)| name.clone()).collect()
    };
    assert_eq!(names(&after), names(&before));
    let mut changed = Vec::new();
    for ((name, was), (_, now)) in before.iter().zip(&after) {
        if name == "journal_maintenance" {
            continue;
        }
        assert!(
            now.iter().all(|row| was.contains(row)),
            "{name} gained rows"
        );
        if now.len() != was.len() {
            changed.push((name.as_str(), was.len() - now.len()));
        }
    }
    assert_eq!(
        changed,
        [
            ("coverage_gaps", 2),
            ("observation_expiry", 1),
            ("observation_payloads", 1),
            ("observations", 1),
            ("payloads", 1),
        ]
    );
}

/// Gaps due alone are expired too, and the copy goes with them (#147's rows rule).
#[test]
fn a_read_with_only_gaps_due_expires_them() {
    let (home, mut engine) = home_at("2026-10-01T06:00:00Z");
    ingest_at(&home, &mut engine, "2026-10-01T06:00:00Z", &note("Handoff"));
    let journal = engine.runtime.sink();
    journal.insert_gap("g", "2026-09-20T06:00:00Z", "paused", None);
    drop(engine);
    let copy = home.paths.journal.join("journal.pre-upgrade.db");
    fs::write(&copy, b"copy").unwrap();
    home.set("2026-10-08T07:00:00Z");
    drop(reader(&home));
    assert!(!copy.exists());
    let gaps = tables(&home)
        .into_iter()
        .find(|(name, _)| name == "coverage_gaps");
    assert_eq!(gaps.map(|(_, rows)| rows.len()), Some(0));
}

/// A store a format behind is upgraded by the writer's open (no sources, no resume), then
/// read: reads never run on a layout they weren't written for.
#[test]
fn a_read_upgrades_an_older_store_first() {
    let (home, mut engine) = home_at("2026-10-08T06:00:00Z");
    ingest_at(&home, &mut engine, "2026-10-08T06:00:00Z", &note("Handoff"));
    drop(engine);
    let cipher = VerifiedCipher::linked().unwrap();
    let path = home.paths.journal.join("journal.db");
    let db = cipher.open(&path, &home.key(), false).unwrap();
    // Format 2's gap table, which status can't read.
    db.execute("ALTER TABLE coverage_gaps DROP COLUMN feeder", &[])
        .unwrap();
    db.execute(
        "UPDATE schema_meta SET value='2' WHERE key='schema_version'",
        &[],
    )
    .unwrap();
    drop(db);
    let reader = reader(&home);
    assert!(matches!(
        reader.status().unwrap().continuity,
        Continuity::Healthy { .. }
    ));
    assert_eq!(
        texts(&reader.recent(&Query::default()).unwrap()),
        ["Handoff"]
    );
    drop(reader);
    let db = cipher.open_snapshot(&path, &home.key()).unwrap();
    let version = "SELECT value FROM schema_meta WHERE key='schema_version'";
    assert_eq!(db.scalar(version, &[]).unwrap(), Cell::Text("3".into()));
}

/// When the expiry can't run (the journal directory is read-only: no copy unlinked, no
/// writer opened, nothing deleted), the reads still leave out the rows that were due: none is
/// searched, listed, briefed or counted.
#[test]
fn reads_never_show_due_rows_when_expiry_fails() {
    let home = store_with_rows_due();
    let before = tables(&home);
    let mode = |mode| fs::set_permissions(&home.paths.journal, fs::Permissions::from_mode(mode));
    mode(0o500).unwrap();
    let reader = reader(&home);
    assert_eq!(
        texts(&reader.recent(&Query::default()).unwrap()),
        ["New handoff"]
    );
    assert!(reader.search("old", &Query::default()).unwrap().is_empty());
    let brief = reader.context("old", &brief(None, 800)).unwrap();
    assert!(!brief.contains("Old"), "{brief}");
    assert_eq!(gap_ids(&reader), ["g-kept"]);
    let Continuity::Healthy { since } = reader.status().unwrap().continuity else {
        panic!("not healthy")
    };
    assert_eq!(since, "2026-10-01T07:00:01Z");
    drop(reader);
    mode(0o700).unwrap();
    assert!(home.paths.journal.join("journal.pre-upgrade.db").exists());
    assert!(tables(&home) == before, "the failed expiry deleted rows");
}

/// A gap naming a feeder this build doesn't know (the store's CHECK bypassed, as a newer
/// writer might leave it) is refused by its own code, not as internal.
#[test]
fn status_names_a_gap_from_an_unknown_feeder() {
    let (home, engine) = home_at("2026-10-08T06:00:00Z");
    let journal = engine.runtime.sink();
    journal.insert_gap("g", "2026-10-08T05:00:00Z", "timeout", Some("note"));
    drop(engine);
    let cipher = VerifiedCipher::linked().unwrap();
    let path = home.paths.journal.join("journal.db");
    let db = cipher.open(&path, &home.key(), false).unwrap();
    db.execute("PRAGMA ignore_check_constraints=ON", &[])
        .unwrap();
    db.execute("UPDATE coverage_gaps SET feeder='cron'", &[])
        .unwrap();
    drop(db);
    let error = reader(&home).status().err().expect("refused");
    assert_eq!(
        (error.code, error.exit_code()),
        ("journal_gap_feeder_unknown", 2)
    );
}
