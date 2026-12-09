//! Zero-write-transaction duplicate re-feed and typed `Engine::ingest_lines` tests.

use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};
use zeroize::Zeroizing;

use super::{Issue, Line, Reject};
use crate::clock::ManualClock;
use crate::engine::{Ask, Engine, Hold, Paths, Query, ReaderCache, Reads, Status};
use crate::ids::Feeder;
use crate::storage::Cell;
use crate::storage::host::{TempDir, random_uuid};

/// 2026-10-14T12:00:00Z in Unix nanoseconds.
const OCT_14: u64 = 1_791_979_200_000_000_000;

struct TestHome {
    _dir: TempDir,
    paths: Paths,
    clock: Rc<ManualClock>,
}

impl TestHome {
    fn new() -> Self {
        let dir =
            std::env::temp_dir().join(format!("fatfish-ingest-batch-{}", random_uuid().unwrap()));
        Self {
            paths: Paths::under(&dir).unwrap(),
            _dir: TempDir(dir),
            clock: Rc::new(ManualClock::new(OCT_14)),
        }
    }

    fn init_all(&self) -> Engine {
        Engine::init(&self.paths, self.clock.clone(), Duration::ZERO).unwrap();
        let mut engine = Engine::open(&self.paths, self.clock.clone(), Duration::ZERO).unwrap();
        for feeder in [
            Feeder::Git,
            Feeder::Note,
            Feeder::Shell,
            Feeder::Transcript,
            Feeder::Codex,
            Feeder::Cursor,
        ] {
            engine.set_source(feeder, Ask::Enable).unwrap();
        }
        engine
    }

    fn open(&self) -> Engine {
        Engine::open(&self.paths, self.clock.clone(), Duration::ZERO).unwrap()
    }
}

fn rfc(s: &str) -> OffsetDateTime {
    OffsetDateTime::parse(s, &Rfc3339).unwrap()
}

fn next_device_sequence(engine: &Engine) -> i64 {
    match engine
        .journal
        .db()
        .scalar(
            "SELECT next_device_sequence FROM control_state WHERE singleton=1",
            &[],
        )
        .unwrap()
    {
        Cell::Integer(n) => n,
        other => panic!("unexpected next_device_sequence: {other:?}"),
    }
}

fn file_digest(path: &Path) -> Option<(u64, [u8; 32])> {
    let bytes = fs::read(path).ok()?;
    let digest: [u8; 32] = Sha256::digest(&bytes).into();
    Some((bytes.len() as u64, digest))
}

fn make_line(feeder: Feeder, text: &str, reference: &str, locator: &str, at: &str) -> Line {
    Line::with_captured(
        feeder,
        Zeroizing::new(text.to_owned()),
        Some(reference),
        Some(locator),
        Some(rfc(at)),
    )
    .unwrap()
}

/// Re-ingesting 100% duplicates via both `Engine::ingest` and `Engine::ingest_lines`
/// executes zero write transactions (never opens `begin_batch` / `commit_batch`),
/// leaves `next_device_sequence`, `journal.db-wal`, and `PRAGMA data_version`
/// completely unchanged, and returns exact `Status::Dup(Some(id))` statuses.
#[test]
fn reingesting_all_duplicates_writes_zero_wal_frames_and_returns_exact_dup_ids() {
    let home = TestHome::new();
    let mut engine = home.init_all();

    let items = [
        (
            Feeder::Shell,
            "cargo test --workspace",
            "sh-ref-1",
            "zsh_history",
            "2026-10-14T10:00:00Z",
        ),
        (
            Feeder::Transcript,
            "Refactor the streaming feeder",
            "cl-ref-1",
            "widgets",
            "2026-10-14T10:05:00Z",
        ),
        (
            Feeder::Codex,
            "Fix codex rollout parser",
            "cx-ref-1:1",
            "widgets",
            "2026-10-14T10:10:00Z",
        ),
        (
            Feeder::Cursor,
            "Check cursor transcript refs",
            "cu-ref-1:1",
            "widgets",
            "2026-10-14T10:15:00Z",
        ),
    ];

    let initial: Vec<Line> = items
        .iter()
        .map(|&(f, t, r, l, at)| make_line(f, t, r, l, at))
        .collect();
    let stored_statuses = engine.ingest_lines(initial).unwrap();
    let ids: Vec<String> = stored_statuses
        .into_iter()
        .map(|s| match s {
            Status::Ok(id) => id,
            other => panic!("expected Ok, got {other:?}"),
        })
        .collect();
    let expected_dups: Vec<Status> = ids
        .iter()
        .cloned()
        .map(|id| Status::Dup(Some(id)))
        .collect();

    // Prime a persistent ReaderCache to record SQLite's PRAGMA data_version before re-feeds.
    drop(engine);
    let mut cache = ReaderCache::new();
    let count_before = cache
        .with_reader(&home.paths, home.clock.clone(), Duration::ZERO, |r| {
            Ok(r.recent(&Query::default())?.len())
        })
        .unwrap();
    assert_eq!(count_before, 4);

    let mut engine = home.open();
    let seq_before = next_device_sequence(&engine);
    let wal_path = home.paths.journal.join("journal.db-wal");
    let db_path = home.paths.journal.join("journal.db");
    let wal_before = file_digest(&wal_path);
    let db_before = file_digest(&db_path);

    // 1. Re-feed 100% duplicates via `Engine::ingest_lines`.
    // Injecting a fault on `capacity` (which runs inside `begin_batch`) proves `begin_batch`
    // is never entered at all.
    engine.journal.inject_storage_fault("capacity");
    let dup_lines: Vec<Line> = items
        .iter()
        .map(|&(f, t, r, l, at)| make_line(f, t, r, l, at))
        .collect();
    let res_typed = engine.ingest_lines(dup_lines).unwrap();
    assert_eq!(res_typed, expected_dups);
    assert_eq!(next_device_sequence(&engine), seq_before);
    assert_eq!(file_digest(&wal_path), wal_before);
    assert_eq!(file_digest(&db_path), db_before);

    // 2. Re-feed 100% duplicates via JSONL `Engine::ingest`.
    engine.journal.inject_storage_fault("capacity");
    let jsonl = items
        .iter()
        .map(|&(f, t, r, l, at)| {
            format!(
                r#"{{"v":1,"feeder":"{}","text":"{t}","ref":"{r}","locator":"{l}","captured":"{at}"}}"#,
                f.id()
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let res_jsonl = engine.ingest(jsonl.as_bytes()).unwrap();
    assert_eq!(res_jsonl, expected_dups);
    assert_eq!(next_device_sequence(&engine), seq_before);
    assert_eq!(file_digest(&wal_path), wal_before);
    assert_eq!(file_digest(&db_path), db_before);

    // 3. Re-feeding an existing ref with an out-of-window captured time still returns
    // `field_invalid` (window check precedes dup check) and also opens zero write transactions.
    engine.journal.inject_storage_fault("capacity");
    let bad_window = vec![
        make_line(
            Feeder::Shell,
            "cargo test --workspace",
            "sh-ref-1",
            "zsh_history",
            "2026-09-01T00:00:00Z",
        ),
        make_line(
            Feeder::Shell,
            "cargo test --workspace",
            "sh-ref-1",
            "zsh_history",
            "2026-10-15T00:00:00Z",
        ),
    ];
    let res_window = engine.ingest_lines(bad_window).unwrap();
    assert_eq!(
        res_window,
        [
            Status::Rejected(Reject {
                code: "field_invalid",
                field: Some(("captured", Issue::Expired)),
            }),
            Status::Rejected(Reject {
                code: "field_invalid",
                field: Some(("captured", Issue::Future)),
            }),
        ]
    );
    assert_eq!(next_device_sequence(&engine), seq_before);
    assert_eq!(file_digest(&wal_path), wal_before);
    assert_eq!(file_digest(&db_path), db_before);

    // 4. Confirm persistent ReaderCache sees zero PRAGMA data_version changes (0 external reloads).
    drop(engine);
    let count_after = cache
        .with_reader(&home.paths, home.clock.clone(), Duration::ZERO, |r| {
            Ok(r.recent(&Query::default())?.len())
        })
        .unwrap();
    assert_eq!(count_after, 4);
    let (cached, opens, reuses, external_reloads) = cache.stats();
    assert!(cached);
    assert_eq!((opens, reuses, external_reloads), (1, 1, 0));
}

/// Mixed duplicate + new batches lazily open one transaction on the first new item,
/// commit atomically (including deduplicating a ref repeated later in the same batch),
/// and roll back completely if `COMMIT` fails.
#[test]
fn mixed_dup_and_new_batch_commits_atomically_and_rolls_back_on_commit_fault() {
    let home = TestHome::new();
    let mut engine = home.init_all();

    let first = engine
        .ingest_lines(vec![
            make_line(
                Feeder::Transcript,
                "already stored one",
                "dup-1",
                "app",
                "2026-10-14T09:00:00Z",
            ),
            make_line(
                Feeder::Transcript,
                "already stored two",
                "dup-2",
                "app",
                "2026-10-14T09:01:00Z",
            ),
        ])
        .unwrap();
    let (Status::Ok(id1), Status::Ok(id2)) = (&first[0], &first[1]) else {
        panic!("expected Ok statuses: {first:?}");
    };
    let seq_before = next_device_sequence(&engine);

    let build_mixed = || {
        vec![
            make_line(
                Feeder::Transcript,
                "already stored one",
                "dup-1",
                "app",
                "2026-10-14T09:00:00Z",
            ),
            make_line(
                Feeder::Transcript,
                "fresh prompt alpha",
                "new-1",
                "app",
                "2026-10-14T09:02:00Z",
            ),
            make_line(
                Feeder::Transcript,
                "already stored two",
                "dup-2",
                "app",
                "2026-10-14T09:01:00Z",
            ),
            make_line(
                Feeder::Transcript,
                "fresh prompt beta",
                "new-2",
                "app",
                "2026-10-14T09:03:00Z",
            ),
            // Same ref as `new-1` within the same uncommitted batch must dedupe cleanly.
            make_line(
                Feeder::Transcript,
                "fresh prompt alpha duplicate",
                "new-1",
                "app",
                "2026-10-14T09:02:00Z",
            ),
        ]
    };

    // Fault on batch COMMIT rolls back both new items atomically.
    engine.journal.inject_storage_fault("batch_commit");
    let err = engine.ingest_lines(build_mixed()).unwrap_err();
    assert_eq!(err.code, "internal");
    assert_eq!(next_device_sequence(&engine), seq_before);
    assert_eq!(engine.recent(&Query::default()).unwrap().len(), 2);
    assert_eq!(engine.journal.page_hits("fresh prompt alpha"), 0);
    assert_eq!(engine.journal.page_hits("fresh prompt beta"), 0);

    // Retry commits both new items atomically and returns exact statuses for all 5 lines.
    let statuses = engine.ingest_lines(build_mixed()).unwrap();
    assert_eq!(statuses[0], Status::Dup(Some(id1.clone())));
    let Status::Ok(new1_id) = &statuses[1] else {
        panic!("expected Ok for new-1, got {:?}", statuses[1]);
    };
    assert_eq!(statuses[2], Status::Dup(Some(id2.clone())));
    assert!(matches!(statuses[3], Status::Ok(_)));
    assert_eq!(statuses[4], Status::Dup(Some(new1_id.clone())));
    assert_eq!(next_device_sequence(&engine), seq_before + 2);
    assert_eq!(engine.recent(&Query::default()).unwrap().len(), 4);
}

/// `Line::with_captured` and `Engine::ingest_lines` enforce the same validation,
/// secret gate, batch size cap, source consent, and mid-batch savepoint isolation
/// as JSONL `Engine::ingest`.
#[test]
fn ingest_lines_enforces_validation_limits_consent_and_savepoint_isolation() {
    // `captured` is rejected on Note and Window (matching Line::parse).
    for feeder in [Feeder::Note, Feeder::Window] {
        let err = Line::with_captured(
            feeder,
            Zeroizing::new("plain text".into()),
            None,
            None,
            Some(rfc("2026-10-14T10:00:00Z")),
        )
        .expect_err("captured must be rejected on note/window");
        assert_eq!(err, Reject::from("unknown_field"));
    }

    // Secret gate rejects secrets and non-UTC offset is normalized to UTC.
    let secret = Line::with_captured(
        Feeder::Transcript,
        Zeroizing::new("use sk-ant-abc123".into()),
        Some("r1"),
        Some("proj"),
        Some(rfc("2026-10-14T10:00:00Z")),
    )
    .expect_err("secret must be rejected");
    assert_eq!(secret, Reject::from("secret_detected"));

    let offset_time = rfc("2026-10-14T12:00:00+02:00");
    let normalized = Line::with_captured(
        Feeder::Transcript,
        Zeroizing::new("benign prompt".into()),
        Some("r2"),
        Some("proj"),
        Some(offset_time),
    )
    .unwrap();
    assert_eq!(normalized.captured().unwrap().offset(), UtcOffset::UTC);
    assert_eq!(
        normalized.captured().unwrap().unix_timestamp(),
        offset_time.unix_timestamp()
    );

    let home = TestHome::new();
    let mut engine = home.init_all();

    // Over 500 lines is refused with batch_too_large.
    let too_many: Vec<Line> = (0..501)
        .map(|i| {
            make_line(
                Feeder::Shell,
                &format!("cargo check {i}"),
                &format!("ref-{i}"),
                "zsh_history",
                "2026-10-14T10:00:00Z",
            )
        })
        .collect();
    assert_eq!(
        engine.ingest_lines(too_many).unwrap_err().code,
        "batch_too_large"
    );

    // Mid-batch savepoint fault isolates only the failing item while neighbors commit.
    let pre = make_line(
        Feeder::Transcript,
        "savepointreuse",
        "sp-0",
        "app",
        "2026-10-14T10:00:00Z",
    );
    assert!(matches!(
        engine.ingest_lines(vec![pre]).unwrap()[..],
        [Status::Ok(_)]
    ));

    // Paused source returns Refused with zero write transactions (the armed `capacity`
    // fault inside `begin_batch` is NOT consumed until overwritten below).
    engine.set_source(Feeder::Codex, Ask::Pause).unwrap();
    engine.journal.inject_storage_fault("capacity");
    let refused = engine
        .ingest_lines(vec![make_line(
            Feeder::Codex,
            "paused prompt",
            "cx-paused:1",
            "app",
            "2026-10-14T10:00:00Z",
        )])
        .unwrap();
    assert_eq!(
        refused,
        [Status::Refused {
            feeder: Feeder::Codex,
            hold: Hold::Paused
        }]
    );

    engine.journal.inject_storage_fault("index");
    let batch = vec![
        make_line(
            Feeder::Transcript,
            "savepointreuse",
            "sp-1",
            "app",
            "2026-10-14T10:01:00Z",
        ),
        make_line(
            Feeder::Transcript,
            "savepointfaulted",
            "sp-2",
            "app",
            "2026-10-14T10:02:00Z",
        ),
        make_line(
            Feeder::Transcript,
            "savepointsurvived",
            "sp-3",
            "app",
            "2026-10-14T10:03:00Z",
        ),
    ];
    let statuses = engine.ingest_lines(batch).unwrap();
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
    assert_eq!(engine.journal.page_hits("savepointfaulted"), 0);
    assert!(engine.journal.page_hits("savepointsurvived") > 0);
}
