use super::*;
use crate::policy::epoch::{SessionEpoch, SourceEpoch};
use crate::policy::ids::{BootId, RetentionClass};
use std::cell::Cell as Counter;
use std::process::Command;
// Child modules resolve these through `use super::*`.
pub use crate::policy::admission::{DenyReason, Want};
pub use crate::policy::identity::SourceIdentity;
pub use crate::policy::scripted::ScriptedGate;
pub use crate::runtime::sink::Sink;
pub use crate::runtime::{CaptureOutcome, CaptureRuntime, PausePoll};

fn close_inherited(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: child after fork; async-signal-safe only. Close fds ≥ 3
    // before any NOFILE bump. CLOEXEC keeps Darwin flock until exec; a
    // concurrent journal Drop then fails reopen (journal_writer_already_open).
    unsafe {
        cmd.pre_exec(|| {
            let mut lim = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            let _ = libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim);
            #[cfg(target_os = "linux")]
            let _ = libc::close_range(3, libc::c_uint::MAX, 0);
            #[cfg(not(target_os = "linux"))]
            {
                let max = if lim.rlim_cur > 3 && lim.rlim_cur <= 1_048_576 {
                    libc::c_int::try_from(lim.rlim_cur).unwrap_or(4096)
                } else {
                    4096
                };
                for fd in 3..max {
                    libc::close(fd);
                }
            }
            if lim.rlim_cur > 0 && lim.rlim_cur < 1024 {
                let want: libc::rlim_t = 4096;
                let next = if lim.rlim_max == libc::RLIM_INFINITY {
                    want
                } else {
                    want.min(lim.rlim_max)
                };
                if next > lim.rlim_cur {
                    lim.rlim_cur = next;
                    let _ = libc::setrlimit(libc::RLIMIT_NOFILE, &lim);
                }
            }
            Ok(())
        });
    }
}

mod adversarial;
mod agent;
mod batch;
mod blackbox;
mod crash;
mod deletion;
mod gaps;
mod hybrid;
mod maintenance;
mod plans;
mod quota;
pub(super) mod rekey;
mod resume;
mod retry;
mod seams;

const CANARY: &str = "journalcanaryeightyseven";
const DATE: &str = "2026-09-15T08:00:00.000000000Z";

thread_local! {
    static QUEUE_CAP: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    static WAL_CAP: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

pub(super) fn queue_byte_cap() -> usize {
    QUEUE_CAP.with(|cap| cap.get().unwrap_or(QUEUE_BYTES))
}

pub(super) fn wal_byte_cap() -> u64 {
    WAL_CAP.with(|cap| cap.get().unwrap_or(WAL_CEILING))
}

/// Restores the production cap when dropped, including on panic.
pub(super) struct TestCap {
    queue: Option<usize>,
    wal: Option<u64>,
}

impl TestCap {
    pub(super) fn queue(bytes: usize) -> Self {
        Self {
            queue: QUEUE_CAP.with(|cap| cap.replace(Some(bytes))),
            wal: WAL_CAP.with(|cap| cap.get()),
        }
    }

    pub(super) fn wal(bytes: u64) -> Self {
        Self {
            queue: QUEUE_CAP.with(|cap| cap.get()),
            wal: WAL_CAP.with(|cap| cap.replace(Some(bytes))),
        }
    }
}

impl Drop for TestCap {
    fn drop(&mut self) {
        let queue = self.queue;
        let wal = self.wal;
        QUEUE_CAP.with(|cap| cap.set(queue));
        WAL_CAP.with(|cap| cap.set(wal));
    }
}

#[test]
fn persist_policy_survives_reopen_and_refuses_unactivatable_documents() {
    let fixture = Fixture::new();
    let mut journal = fixture.create();
    assert_eq!(
        journal.approved_policy().unwrap(),
        r#"{"capture_enabled":false}"#
    );
    assert!(
        journal
            .persist_policy(r#"{"capture_enabled":false}"#)
            .is_err()
    );
    assert!(
        journal
            .persist_policy(
                r#"{"schema_version":1,"capture_enabled":true,"grants":[{"id":"x","workspace_id":"personal","selector":{"kind":"native_app","bundle_id":"com.apple.Terminal"},"text":true}]}"#
            )
            .is_err()
    );
    let grant = json!({
        "schema_version": 1,
        "capture_enabled": true,
        "grants": [{
            "id": "enrolled-notes-text",
            "workspace_id": "personal",
            "selector": {"kind": "native_app", "bundle_id": "com.fixture.notes"},
            "text": true
        }]
    })
    .to_string();
    journal.persist_policy(&grant).unwrap();
    drop(journal);
    let journal = fixture.reopen();
    assert_eq!(journal.approved_policy().unwrap(), grant);
    assert!(journal.is_paused());
}

/// `real/` and `link -> real` in a fresh canonical temp dir: macOS keeps every
/// TMPDIR under `/var -> /private/var`.
fn symlinked_parent() -> (crate::storage::host::TempDir, PathBuf, PathBuf) {
    let base = fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("fatfish-symlinked-{}", random_id().unwrap()));
    let (real, link) = (base.join("real"), base.join("link"));
    fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    (crate::storage::host::TempDir(base), real, link)
}

#[test]
fn a_journal_under_a_symlinked_parent_creates_opens_and_reopens() {
    let (_base, real, link) = symlinked_parent();
    let fixture = Fixture {
        directory: link.join("journal"),
        cipher: VerifiedCipher::test_fixture().unwrap(),
        key: crate::storage::host::random_key().unwrap(),
    };
    let mut journal = fixture.create();
    // The lock, markers, copy and -wal all derive from this one canonical directory.
    assert_eq!(journal.directory(), real.join("journal"));
    let submission = submitted(&journal, CANARY, "personal", DATE, false);
    register(&mut journal, &submission);
    commit(&mut journal, submission);
    drop(journal);
    let journal = fixture.reopen();
    assert_eq!(journal.directory(), real.join("journal"));
    assert_eq!(journal.search(&workspace(), CANARY, 10).unwrap().len(), 1);
    drop(journal);
    let key = fixture.key.as_ref();
    assert_eq!(stored_format(&fixture.directory, key).as_deref(), Ok("5"));
    let path = fixture.directory.join("journal.db");
    assert!(fixture.cipher.open(&path, key, true).is_ok());
}

#[test]
fn a_symlinked_journal_file_is_still_refused() {
    let (_base, real, link) = symlinked_parent();
    let key = crate::storage::host::random_key().unwrap();
    let cipher = VerifiedCipher::test_fixture().unwrap();
    drop(Journal::open_with(&cipher, &real.join("journal"), key.as_ref(), true).unwrap());
    let directory = link.join("other");
    drop(Journal::open_with(&cipher, &directory, key.as_ref(), true).unwrap());
    let path = directory.join("journal.db");
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(real.join("journal/journal.db"), &path).unwrap();
    let refused = Journal::open_with(&cipher, &directory, key.as_ref(), false).err();
    assert_eq!(refused.as_deref(), Some("journal_missing_no_reset"));
    assert_eq!(
        stored_format(&directory, key.as_ref()).err().as_deref(),
        Some("journal_missing_no_reset")
    );
    assert_eq!(
        cipher.open(&path, key.as_ref(), true).err().as_deref(),
        Some("reserved_database_required")
    );
}

struct Fixture {
    directory: PathBuf,
    cipher: VerifiedCipher,
    key: Zeroizing<[u8; 32]>,
}
impl Fixture {
    fn new() -> Self {
        Self {
            directory: fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(format!("fatfish-journal-{}", random_id().unwrap())),
            cipher: VerifiedCipher::test_fixture().unwrap(),
            key: crate::storage::host::random_key().unwrap(),
        }
    }
    fn create(&self) -> Journal {
        Journal::open_with(&self.cipher, &self.directory, self.key.as_ref(), true).unwrap()
    }
    fn reopen(&self) -> Journal {
        Journal::open_with(&self.cipher, &self.directory, self.key.as_ref(), false).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn workspace() -> WorkspaceId {
    WorkspaceId::parse("personal").unwrap()
}
fn allow(_: &SourceId, _: Epochs) -> Result<(), GapReason> {
    Ok(())
}

fn submitted(
    journal: &Journal,
    marker: &str,
    workspace: &str,
    date: &str,
    paired: bool,
) -> JournalSubmission {
    let mut metadata: Value = serde_json::from_str(if paired {
        include_str!("../../examples/m12/observation-paired.json")
    } else {
        include_str!("../../examples/m12/observation-text.json")
    })
    .unwrap();
    metadata.as_object_mut().unwrap().remove("observation_id");
    metadata.as_object_mut().unwrap().remove("device_sequence");
    metadata["authorization"]
        .as_object_mut()
        .unwrap()
        .remove("class");
    let id = SubmissionId::parse(&random_id().unwrap()).unwrap();
    let workspace = WorkspaceId::parse(workspace).unwrap();
    metadata["workspace_id"] = json!(workspace.as_str());
    metadata["adapter"]["submission_id"] = json!(id.as_str());
    metadata["authorization"]["policy_epoch"] = json!("0");
    metadata["authorization"]["source_epoch"] = json!("0");
    metadata["authorization"]["session_epoch"] = json!("0");
    metadata["time"]["wall_start"] = json!(date);
    metadata["time"]["wall_end"] = json!(date);
    let clocks = metadata["time"].clone();
    for rep in metadata["representations"].as_array_mut().unwrap() {
        rep.as_object_mut().unwrap().remove("representation_id");
        rep.as_object_mut().unwrap().remove("payload_id");
        rep["time"] = clocks.clone();
        if rep["kind"] == "text" {
            rep["approved_text_utf8_bytes"] = json!(marker.len());
        }
    }
    let bytes=serde_json::to_vec(&json!({"schema_version":1,"encoding":"UTF-8","stage":"approved_projection","offset_unit":"utf8_bytes","blocks":[{"block_id":"fixture","order":0,"role":"code","text":marker,"visibility":"window_text"}]})).unwrap();
    let mut payloads = vec![
        journal.prepare_payload(
            &workspace,
            Modality::Text,
            "approved-text-json",
            metadata["representations"][0]["projection_version"]
                .as_str()
                .unwrap(),
            bytes,
        ),
    ];
    if paired {
        payloads.push(
            journal.prepare_payload(
                &workspace,
                Modality::Image,
                "image/png",
                metadata["representations"][1]["projection_version"]
                    .as_str()
                    .unwrap(),
                include_bytes!("../../examples/image-payload.png").to_vec(),
            ),
        );
    }
    JournalSubmission {
        id,
        workspace,
        source: SourceId::parse(metadata["source"]["source_id"].as_str().unwrap()).unwrap(),
        epochs: Epochs {
            policy: PolicyEpoch::ZERO,
            source: SourceEpoch::ZERO,
            session: SessionEpoch::ZERO,
        },
        device: DeviceId::parse(metadata["device_id"].as_str().unwrap()).unwrap(),
        boot: BootId::parse(metadata["boot_id"].as_str().unwrap()).unwrap(),
        wall_start_utc: date.into(),
        wall_end_utc: date.into(),
        monotonic_start_ns: metadata["time"]["monotonic_start_ns"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap(),
        monotonic_end_ns: metadata["time"]["monotonic_end_ns"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap(),
        retention: RetentionClass::Text,
        metadata,
        payloads,
    }
}

fn register(journal: &mut Journal, s: &JournalSubmission) {
    journal
        .register_source(&s.workspace, &s.source, &s.metadata["source"])
        .unwrap();
    journal.persist_resume().unwrap();
}
fn commit(journal: &mut Journal, s: JournalSubmission) -> (String, u64) {
    let id = s.id.clone();
    assert!(matches!(journal.accept(s, &allow), Acceptance::Accepted(_)));
    match journal.commit_accepted(&id, &allow).unwrap() {
        Outcome::Committed {
            observation_id,
            device_sequence,
        } => (observation_id, device_sequence),
        other => panic!("unexpected terminal outcome: {other:?}"),
    }
}
fn count(journal: &Journal, table: &str) -> i64 {
    integer(
        journal
            .db
            .scalar(&format!("SELECT count(*) FROM {table}"), &[])
            .unwrap(),
    )
    .unwrap()
}
impl Journal {
    /// Decrypted pages holding `marker`, for canary scans outside this module.
    pub(crate) fn page_hits(&self, marker: &str) -> usize {
        let pages = Zeroizing::new(
            self.db
                .query("SELECT data FROM sqlite_dbpage('main')", &[])
                .unwrap(),
        );
        pages
            .iter()
            .filter(|row| matches!(row.as_slice(), [Cell::Blob(page)] if page.windows(marker.len()).any(|w| w == marker.as_bytes())))
            .count()
    }
}

fn scan_encrypted(directory: &Path, marker: &[u8]) {
    for entry in fs::read_dir(directory).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        assert!(!bytes.starts_with(b"SQLite format 3\0"));
        assert!(
            !bytes.windows(marker.len()).any(|w| w == marker),
            "plaintext fixture marker on disk"
        );
    }
}

#[test]
fn encrypted_round_trip_fts_dedup_and_workspace_isolation() {
    let f = Fixture::new();
    let mut j = f.create();
    assert!(j.is_paused());
    let marker = format!("{CANARY} Æble 👩🏽‍💻 שלום e\u{301} <script>alert(1)</script>");
    let s = submitted(&j, &marker, "personal", DATE, false);
    register(&mut j, &s);
    let (id, sequence) = commit(&mut j, s);
    assert_eq!(sequence, 1);
    let s = submitted(&j, &marker, "personal", DATE, false);
    commit(&mut j, s);
    assert_eq!(count(&j, "observations"), 2);
    assert_eq!(count(&j, "payloads"), 1);
    assert_eq!(count(&j, "text_search"), 1);
    let mut s = submitted(&j, &marker, "other", DATE, false);
    s.source = SourceId::parse(&random_id().unwrap()).unwrap();
    s.metadata["source"]["source_id"] = json!(s.source.as_str());
    register(&mut j, &s);
    commit(&mut j, s);
    assert_eq!(count(&j, "payloads"), 2);
    let hits = j.search(&workspace(), CANARY, 10).unwrap();
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().all(|r| {
        r.text
            .as_deref()
            .is_some_and(|body| body.as_str() == marker)
    }));
    assert!(hits.iter().any(|r| r.envelope["observation_id"] == id));
    assert!(
        j.search(&workspace(), "journalcanaryeightyseven OR nonexistent", 10)
            .unwrap()
            .is_empty()
    );
    assert!(j.search(&workspace(), "\" OR *", 10).unwrap().is_empty());
    assert!(j.search(&workspace(), "", 10).is_err());
    assert!(j.timeline(&workspace(), 101).is_err());
    scan_encrypted(&f.directory, CANARY.as_bytes());
    drop(hits);
    drop(j);
    let j = f.reopen();
    assert_eq!(j.search(&workspace(), CANARY, 10).unwrap().len(), 2);
    assert_eq!(j.inspect(&workspace()).unwrap().observations, 2);
    scan_encrypted(&f.directory, CANARY.as_bytes());
}

#[test]
fn writer_stamps_capture_class_scheme_custodian_and_representation_clocks() {
    let f = Fixture::new();
    let mut j = f.create();
    let mut s = submitted(&j, CANARY, "personal", DATE, true);
    s.wall_start_utc = "2026-09-15T08:00:00.100Z".into();
    s.wall_end_utc = "2026-09-15T08:00:00.180Z".into();
    s.metadata["time"]["wall_start"] = json!(s.wall_start_utc);
    s.metadata["time"]["wall_end"] = json!(s.wall_end_utc);
    let text_time = json!({
        "wall_start": "2026-09-15T08:00:00.100Z",
        "wall_end": "2026-09-15T08:00:00.140Z",
        "monotonic_start_ns": "1000000000",
        "monotonic_end_ns": "1040000000",
        "clock_domain_id": s.boot.as_str()
    });
    let image_time = json!({
        "wall_start": "2026-09-15T08:00:00.140Z",
        "wall_end": "2026-09-15T08:00:00.180Z",
        "monotonic_start_ns": "1040000000",
        "monotonic_end_ns": "1080000000",
        "clock_domain_id": s.boot.as_str()
    });
    s.metadata["representations"][0]["time"] = text_time;
    s.metadata["representations"][1]["time"] = image_time;
    register(&mut j, &s);
    let mut other = submitted(&j, CANARY, "other", DATE, false);
    other.source = SourceId::parse(&random_id().unwrap()).unwrap();
    other.metadata["source"]["source_id"] = json!(other.source.as_str());
    register(&mut j, &other);
    let (id, _) = commit(&mut j, s);
    let envelope = j.search(&workspace(), CANARY, 1).unwrap();
    assert_eq!(envelope[0].envelope["authorization"]["class"], "capture");
    assert!(envelope[0].envelope.get("digest_scheme_version").is_none());
    drop(envelope);
    assert_eq!(
        text(&j
            .db
            .scalar(
                "SELECT json_extract(envelope_json,'$.authorization.class') FROM observations WHERE observation_id=?1",
                &[Param::Text(&id)],
            )
            .unwrap())
        .unwrap(),
        "capture"
    );
    assert_eq!(
        integer(
            j.db.scalar(
                "SELECT clock_domain_id=boot_id FROM observations WHERE observation_id=?1",
                &[Param::Text(&id)],
            )
            .unwrap()
        )
        .unwrap(),
        1
    );
    assert_eq!(
        integer(
            j.db.scalar("SELECT DISTINCT digest_scheme_version FROM payloads", &[])
                .unwrap()
        )
        .unwrap(),
        1
    );
    let owners =
        j.db.query("SELECT DISTINCT owner_principal_id FROM workspaces", &[])
            .unwrap();
    assert_eq!(owners.len(), 1);
    let owner = text(&owners[0][0]).unwrap();
    assert!((8..=128).contains(&owner.len()));
    let links = j
        .db
        .query(
            "SELECT modality,wall_start_utc,wall_end_utc,monotonic_start_ns,monotonic_end_ns FROM observation_payloads WHERE observation_id=?1 ORDER BY modality",
            &[Param::Text(&id)],
        )
        .unwrap();
    assert_eq!(links.len(), 2);
    assert_eq!(text(&links[0][0]).unwrap(), "image");
    assert_eq!(
        text(&links[0][1]).unwrap(),
        "2026-09-15T08:00:00.140000000Z"
    );
    assert_eq!(
        text(&links[0][2]).unwrap(),
        "2026-09-15T08:00:00.180000000Z"
    );
    assert_eq!(integer(links[0][3].clone()).unwrap(), 1_040_000_000);
    assert_eq!(integer(links[0][4].clone()).unwrap(), 1_080_000_000);
    assert_eq!(text(&links[1][0]).unwrap(), "text");
    assert_eq!(
        text(&links[1][1]).unwrap(),
        "2026-09-15T08:00:00.100000000Z"
    );
    assert_eq!(
        text(&links[1][2]).unwrap(),
        "2026-09-15T08:00:00.140000000Z"
    );
    assert_eq!(integer(links[1][3].clone()).unwrap(), 1_000_000_000);
    assert_eq!(integer(links[1][4].clone()).unwrap(), 1_040_000_000);
    assert_ne!(
        text(&links[0][1]).unwrap(),
        canonical("2026-09-15T08:00:00.100Z").unwrap()
    );
}

#[test]
fn wrong_missing_key_and_second_writer_never_reset_the_store() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    commit(&mut j, s);
    assert!(Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false).is_err());
    drop(j);
    let before = fs::read(f.directory.join("journal.db")).unwrap();
    let mut wrong = Zeroizing::new(*f.key);
    wrong[0] ^= 1;
    assert!(Journal::open_with(&f.cipher, &f.directory, wrong.as_ref(), false).is_err());
    assert!(Journal::open_with(&f.cipher, &f.directory, &[], false).is_err());
    assert!(before == fs::read(f.directory.join("journal.db")).unwrap());
    assert_eq!(
        f.reopen().search(&workspace(), CANARY, 10).unwrap().len(),
        1
    );
    let fresh = f.directory.with_extension("missing");
    assert!(Journal::open_with(&f.cipher, &fresh, &[], true).is_err());
    assert!(!fresh.exists());
}

#[test]
fn final_epoch_recheck_rolls_back_every_row_and_sequence() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    let id = s.id.clone();
    assert!(matches!(j.accept(s, &allow), Acceptance::Accepted(_)));
    let calls = Counter::new(0);
    let live = |_: &SourceId, _: Epochs| {
        calls.set(calls.get() + 1);
        if calls.get() == 2 {
            Err(GapReason::SourceChanged)
        } else {
            Ok(())
        }
    };
    assert_eq!(
        j.commit_accepted(&id, &live),
        Some(Outcome::RevokedInFlight(GapReason::SourceChanged))
    );
    assert_eq!(calls.get(), 2);
    assert_eq!(count(&j, "observations"), 0);
    assert_eq!(count(&j, "payloads"), 0);
    assert_eq!(count(&j, "text_search"), 0);
    assert!(j.commit_accepted(&id, &allow).is_none());
    let s = submitted(&j, CANARY, "personal", DATE, false);
    assert_eq!(commit(&mut j, s).1, 1);
}

#[test]
fn transaction_faults_are_atomic_and_retry_is_idempotent() {
    let f = Fixture::new();
    let mut j = f.create();
    for point in ["capacity", "after_payloads", "before_commit"] {
        let s = submitted(&j, CANARY, "personal", DATE, false);
        register(&mut j, &s);
        let id = s.id.clone();
        assert!(matches!(j.accept(s, &allow), Acceptance::Accepted(_)));
        j.fault = Some(Fault {
            point,
            crash: false,
        });
        assert_eq!(j.commit_accepted(&id, &allow), Some(Outcome::WriteFailed));
        assert_eq!(count(&j, "observations"), 0);
        assert_eq!(count(&j, "payloads"), 0);
        assert_eq!(count(&j, "text_search"), 0);
        assert_eq!(j.in_flight_bytes(), 0);
        assert!(j.commit_accepted(&id, &allow).is_none());
    }
    let s = submitted(&j, CANARY, "personal", DATE, false);
    let id = s.id.clone();
    let (observation_id, _) = commit(&mut j, s);
    let mut retry = submitted(&j, CANARY, "personal", DATE, false);
    retry.id = id.clone();
    retry.metadata["adapter"]["submission_id"] = json!(id.as_str());
    assert_eq!(
        j.accept(retry, &allow),
        Acceptance::Terminal(Outcome::Superseded { observation_id })
    );
    assert_eq!(count(&j, "observations"), 1);
    assert_eq!(count(&j, "payloads"), 1);
    j.fault = Some(Fault {
        point: "capacity",
        crash: false,
    });
    assert_eq!(j.forget(&Forget::All, || Ok(())).unwrap(), 1);
}

#[test]
fn partial_modalities_keep_valid_evidence_without_a_gap() {
    let f = Fixture::new();
    let mut j = f.create();
    let mut s = submitted(&j, CANARY, "personal", DATE, true);
    register(&mut j, &s);
    s.payloads[1].bytes = Zeroizing::new(vec![1, 2, 3]);
    commit(&mut j, s);
    let rows = j.timeline(&workspace(), 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].envelope["modality_status"]["image"] == "failed");
    assert_eq!(
        rows[0].envelope["representations"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(count(&j, "coverage_gaps"), 0);
    let mut s = submitted(&j, CANARY, "personal", DATE, true);
    s.payloads[0].bytes = Zeroizing::new(vec![0]);
    commit(&mut j, s);
    assert_eq!(count(&j, "observations"), 2);
    assert_eq!(count(&j, "coverage_gaps"), 0);
    let rows = j.timeline(&workspace(), 10).unwrap();
    assert!(rows[0].envelope["modality_status"]["text"] == "failed");
    assert_eq!(rows[0].image_availability, "retained");
    let mut s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    s.payloads[0].bytes = Zeroizing::new(vec![b'a'; 512 * 1024 + 1]);
    assert_eq!(
        j.accept(s, &allow),
        Acceptance::Terminal(Outcome::RejectedBeforeAccept(GapReason::SizeLimit))
    );
    assert_eq!(count(&j, "observations"), 2);
    assert_eq!(count(&j, "coverage_gaps"), 1);
    let mut s = submitted(&j, "short", "personal", DATE, false);
    s.payloads[0].bytes = Zeroizing::new(format!(
        r#"{{"schema_version":1,"encoding":"UTF-8","stage":"approved_projection","offset_unit":"utf8_bytes","blocks":[{{"block_id":"b1","order":0,"role":"code","text":"{}","text":"short","visibility":"window_text"}}]}}"#,
        "a".repeat(300_000)
    ).into_bytes());
    s.payloads[0].keyed_digest = j.digest(&s.workspace, &s.payloads[0]);
    assert_eq!(
        j.accept(s, &allow),
        Acceptance::Terminal(Outcome::RejectedBeforeAccept(GapReason::SizeLimit))
    );
    assert_eq!(count(&j, "payloads"), 2);
    assert_eq!(count(&j, "observations"), 2);
}

#[test]
fn queue_counts_metadata_and_payload_descriptors() {
    assert_eq!(QUEUE_BYTES, 32 * 1024 * 1024);
    let _cap = TestCap::queue(8 * 1024);
    let f = Fixture::new();
    let mut j = f.create();
    let mut s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    let version = format!("{}/1", "a".repeat(8 * 1024));
    s.metadata["representations"][0]["projection_version"] = json!(version.clone());
    s.payloads[0].projection_version = version;
    s.payloads[0].keyed_digest = j.digest(&s.workspace, &s.payloads[0]);
    assert_eq!(schema::validate_submitted(&s.metadata), Ok(()));
    assert!(s.byte_len() > queue_bytes());
    assert!(s.payloads[0].bytes.len() < 1024);
    assert_eq!(
        j.accept(s, &allow),
        Acceptance::Terminal(Outcome::RejectedBeforeAccept(GapReason::QueueFull))
    );
    assert_eq!(count(&j, "payloads"), 0);
    assert_eq!(j.in_flight_bytes(), 0);
}

#[test]
fn png_metadata_and_trailing_bytes_are_rejected_before_storage() {
    let f = Fixture::new();
    let mut j = f.create();
    for extra in [b"trailing-canary".as_slice(), b"tEXt"] {
        let mut s = submitted(&j, CANARY, "personal", DATE, true);
        register(&mut j, &s);
        if extra == b"tEXt" {
            let decoder = png::Decoder::new(std::io::Cursor::new(&s.payloads[1].bytes[..]));
            let mut reader = decoder.read_info().unwrap();
            let mut pixels = Zeroizing::new(vec![0; reader.output_buffer_size().unwrap()]);
            let frame = reader.next_frame(&mut pixels).unwrap();
            let mut encoded = Vec::new();
            let mut encoder = png::Encoder::new(&mut encoded, frame.width, frame.height);
            encoder.set_color(frame.color_type);
            encoder.set_depth(frame.bit_depth);
            encoder
                .add_text_chunk("Comment".into(), "metadata-canary".into())
                .unwrap();
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_image_data(&pixels[..frame.buffer_size()])
                .unwrap();
            writer.finish().unwrap();
            // This is a decodable image with a valid CRC, rejected for its metadata.
            let mut reader = png::Decoder::new(std::io::Cursor::new(&encoded))
                .read_info()
                .unwrap();
            assert_eq!(reader.info().uncompressed_latin1_text.len(), 1);
            reader.next_frame(&mut pixels).unwrap();
            reader.finish().unwrap();
            s.payloads[1].bytes = Zeroizing::new(encoded);
        } else {
            s.payloads[1].bytes.extend_from_slice(extra);
        }
        s.metadata["representations"][1]["encoded_bytes"] = json!(s.payloads[1].bytes.len());
        s.payloads[1].keyed_digest = j.digest(&s.workspace, &s.payloads[1]);
        commit(&mut j, s);
    }
    let rows = j.timeline(&workspace(), 10).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|row| row.text.is_some() && row.envelope["modality_status"]["image"] == "failed")
    );
    assert_eq!(j.inspect(&workspace()).unwrap().image_payloads, 0);
    scan_encrypted(&f.directory, b"metadata-canary");
}

#[test]
fn intake_read_failures_are_retryable_storage_failures() {
    for fault in ["sources", "observations", "json"] {
        let f = Fixture::new();
        let mut j = f.create();
        let s = submitted(&j, CANARY, "personal", DATE, false);
        register(&mut j, &s);
        let id = s.id.clone();
        let approved = Zeroizing::new(serde_json::to_string(&s.metadata["source"]).unwrap());
        if fault != "json" {
            j.db.execute(
                &format!("ALTER TABLE {fault} RENAME TO unavailable_table"),
                &[],
            )
            .unwrap();
        } else {
            j.db.execute("PRAGMA ignore_check_constraints=ON", &[])
                .unwrap();
            j.db.execute(
                "UPDATE sources SET approved_identity_json='invalid-json'",
                &[],
            )
            .unwrap();
        }
        assert_eq!(
            j.accept(s, &allow),
            Acceptance::Terminal(Outcome::WriteFailed)
        );
        assert_eq!(j.write_failed_count(), 1);
        assert_eq!(j.in_flight_count(), 0);
        assert_eq!(j.in_flight_bytes(), 0);
        assert!(j.commit_accepted(&id, &allow).is_none());
        if fault != "json" {
            j.db.execute(
                &format!("ALTER TABLE unavailable_table RENAME TO {fault}"),
                &[],
            )
            .unwrap();
        } else {
            j.db.execute(
                "UPDATE sources SET approved_identity_json=?1",
                &[Param::Text(&approved)],
            )
            .unwrap();
            j.db.execute("PRAGMA ignore_check_constraints=OFF", &[])
                .unwrap();
        }
        for table in ["observations", "payloads", "text_search", "coverage_gaps"] {
            assert_eq!(count(&j, table), 0);
        }
        let mut retry = submitted(&j, CANARY, "personal", DATE, false);
        retry.id = id;
        retry.metadata["adapter"]["submission_id"] = json!(retry.id.as_str());
        assert_eq!(commit(&mut j, retry).1, 1);
        assert_eq!(count(&j, "observations"), 1);
    }
}

#[test]
fn missing_or_mismatched_scope_stays_a_source_rejection() {
    let f = Fixture::new();
    let mut j = f.create();
    j.persist_resume().unwrap();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    assert_eq!(
        j.accept(s, &allow),
        Acceptance::Terminal(Outcome::RejectedBeforeAccept(GapReason::SourceChanged))
    );
    let mut s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    s.metadata["source"]["approved_label"] = json!("different-approved-source");
    j.next_gap_flush = Instant::now();
    assert_eq!(
        j.accept(s, &allow),
        Acceptance::Terminal(Outcome::RejectedBeforeAccept(GapReason::SourceChanged))
    );
    assert_eq!(j.write_failed_count(), 0);
    assert_eq!(j.in_flight_bytes(), 0);
    assert_eq!(count(&j, "observations"), 0);
    assert_eq!(count(&j, "coverage_gaps"), 2);
}

#[test]
fn writer_fields_scope_and_clock_mismatches_are_rejected() {
    let f = Fixture::new();
    let mut j = f.create();
    for field in [
        "observation_id",
        "device_sequence",
        "representation_id",
        "payload_id",
        "class",
    ] {
        let mut s = submitted(&j, CANARY, "personal", DATE, false);
        register(&mut j, &s);
        if field == "observation_id" || field == "device_sequence" {
            s.metadata[field] = json!("1");
        } else if field == "class" {
            s.metadata["authorization"]["class"] = json!("capture");
        } else {
            s.metadata["representations"][0][field] = json!(random_id().unwrap());
        }
        assert!(matches!(
            j.accept(s, &allow),
            Acceptance::Terminal(Outcome::RejectedBeforeAccept(_))
        ));
    }
    let mut s = submitted(&j, CANARY, "personal", DATE, false);
    s.metadata["digest_scheme_version"] = json!(1);
    assert!(matches!(
        j.accept(s, &allow),
        Acceptance::Terminal(Outcome::RejectedBeforeAccept(_))
    ));
    let mut s = submitted(&j, CANARY, "personal", DATE, false);
    s.monotonic_start_ns += 1;
    assert!(matches!(
        j.accept(s, &allow),
        Acceptance::Terminal(Outcome::RejectedBeforeAccept(_))
    ));
    let mut s = submitted(&j, CANARY, "personal", DATE, false);
    s.payloads[0].keyed_digest[0] ^= 1;
    assert!(matches!(
        j.accept(s, &allow),
        Acceptance::Terminal(Outcome::RejectedBeforeAccept(_))
    ));
    let mut s = submitted(&j, CANARY, "personal", DATE, false);
    s.metadata["source"]["approved_label"] = json!("forbidden-canary");
    assert!(matches!(
        j.accept(s, &allow),
        Acceptance::Terminal(Outcome::RejectedBeforeAccept(_))
    ));
    assert_eq!(count(&j, "observations"), 0);
    assert_eq!(count(&j, "payloads"), 0);
    scan_encrypted(&f.directory, b"forbidden-canary");
}

#[test]
fn newer_or_interrupted_schema_blocks_without_reinterpretation() {
    let f = Fixture::new();
    let j = f.create();
    j.db.execute(
        "UPDATE schema_meta SET value='999' WHERE key='schema_version'",
        &[],
    )
    .unwrap();
    drop(j);
    let before = fs::read(f.directory.join("journal.db")).unwrap();
    assert!(Journal::open_with(&f.cipher, &f.directory, f.key.as_ref(), false).is_err());
    assert!(before == fs::read(f.directory.join("journal.db")).unwrap());
    let f = Fixture::new();
    let j = f.create();
    let result: Result<(), String> = transaction(&j.db, || {
        j.db.execute("CREATE TABLE interrupted (id INTEGER)", &[])?;
        j.db.execute("UPDATE schema_meta SET value='9'", &[])?;
        Err("injected_migration_failure".into())
    });
    assert!(result.is_err());
    drop(j);
    let j = f.reopen();
    assert_eq!(
        j.db.scalar(
            "SELECT count(*) FROM sqlite_master WHERE name='interrupted'",
            &[]
        )
        .unwrap(),
        Cell::Integer(0)
    );
    assert_eq!(
        j.db.scalar(
            "SELECT value FROM schema_meta WHERE key='schema_version'",
            &[]
        )
        .unwrap(),
        Cell::Text("5".into())
    );
}

#[test]
fn wall_clock_rollback_orders_recent_by_captured_time() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    commit(&mut j, s);
    let mut s = submitted(&j, CANARY, "personal", "2026-09-14T08:00:00Z", false);
    s.monotonic_start_ns += 100_000_000;
    s.monotonic_end_ns += 100_000_000;
    {
        let time = &mut s.metadata["time"];
        time["monotonic_start_ns"] = json!(s.monotonic_start_ns.to_string());
        time["monotonic_end_ns"] = json!(s.monotonic_end_ns.to_string());
    }
    s.metadata["representations"][0]["time"] = s.metadata["time"].clone();
    commit(&mut j, s);
    let rows = j.timeline(&workspace(), 10).unwrap();
    // FAIL-10 / BRA-241: recent follows captured wall time, so a wall-clock rollback reorders
    // it. Intended: a backfill must not bury a newer note. Boot/monotonic/device_sequence stay
    // consistent; a future captured is still refused at intake (BRA-238).
    assert!(rows[0].envelope["device_sequence"] == "1");
    assert!(rows[0].envelope["time"]["wall_start"] == DATE);
    assert!(rows[1].envelope["device_sequence"] == "2");
    assert!(rows[1].envelope["time"]["wall_start"] == "2026-09-14T08:00:00Z");
}

#[test]
fn test_inspector_exercises_the_runtime_without_plaintext_output() {
    let f = Fixture::new();
    let report = probe::exercise_with(&f.cipher, &f.directory).unwrap();
    assert!(report["status"] == "SYNTHETIC_JOURNAL_PASS");
    assert_eq!(report["run_class"], "fake_acquisition");
    assert_eq!(report["live_ax"], false);
    assert_eq!(report["capture_enabled"], false);
    assert!(!f.directory.exists());
    crate::Report::emit(report);
}

#[test]
fn queued_revocation_cannot_be_reaccepted_under_the_same_id() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    let id = s.id.clone();
    assert!(matches!(j.accept(s, &allow), Acceptance::Accepted(_)));
    j.request_revoke_at_or_below(PolicyEpoch::ZERO);
    j.persist_pause(PolicyEpoch::ZERO).unwrap();
    j.persist_resume().unwrap();
    let mut retry = submitted(&j, CANARY, "personal", DATE, false);
    retry.id = id.clone();
    retry.metadata["adapter"]["submission_id"] = json!(id.as_str());
    assert!(matches!(
        j.accept(retry, &allow),
        Acceptance::Terminal(Outcome::RejectedBeforeAccept(_))
    ));
    assert_eq!(j.in_flight_bytes(), 0);
    assert_eq!(
        j.commit_accepted(&id, &allow),
        Some(Outcome::RevokedInFlight(GapReason::Paused))
    );
    assert!(j.commit_accepted(&id, &allow).is_none());
}

/// Equal bm25 and equal device sequence: observation id, ascending, for search and context.
#[test]
fn equal_rank_breaks_by_observation_id() {
    let f = Fixture::new();
    let mut j = f.create();
    let marker = "ranktie";
    let first = submitted(&j, marker, "personal", DATE, false);
    register(&mut j, &first);
    for _ in 0..6 {
        let row = submitted(&j, marker, "personal", DATE, false);
        commit(&mut j, row);
    }
    j.db.execute(
        "UPDATE observations SET device_id=observation_id, device_sequence=1, envelope_json=json_set(envelope_json,'$.device_id',observation_id,'$.device_sequence','1')",
        &[],
    )
    .unwrap();
    let ids = |rows: Vec<Record>| {
        rows.into_iter()
            .map(|row| row.envelope["observation_id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let searched = ids(j.search(&workspace(), marker, 10).unwrap());
    let (context, more) = j
        .context(&workspace(), Some(marker), &Filter::default())
        .unwrap();
    let briefed = ids(context);
    assert_eq!(searched.len(), 6);
    assert!(!more);
    let mut sorted = searched.clone();
    sorted.sort();
    assert_eq!(searched, sorted);
    assert_eq!(briefed, sorted);
}

#[test]
fn batched_reads_stay_within_query_result_cap_for_large_images_and_texts() {
    // 1. Five paired observations with ~3.69 MiB valid PNG payloads (~18.45 MiB > 16 MiB
    //    MAX_RESULT_BYTES): READ_RECORDS_SQL omits image bytes (only modality is needed), so
    //    recent() and items() succeed and preserve image_availability == "retained".
    let fixture = Fixture::new();
    let mut j = fixture.create();
    let mut ids = Vec::new();
    let (w, h) = (1000u32, 600u32);
    let mut pixels = vec![0u8; (w * h * 6) as usize];
    for i in 0..5u8 {
        pixels[0] = i;
        let mut big_png = Vec::with_capacity(pixels.len() + 4096);
        {
            let mut encoder = png::Encoder::new(&mut big_png, w, h);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Sixteen);
            encoder.set_compression(png::Compression::NoCompression);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&pixels).unwrap();
        }
        assert!(big_png.len() > 3_500_000 && big_png.len() <= 4 * 1024 * 1024);
        let mut row = submitted(&j, &format!("paired-img-{i}"), "personal", DATE, true);
        row.metadata["representations"][1]["encoded_bytes"] = json!(big_png.len());
        let proj = row.payloads[1].projection_version.clone();
        row.payloads[1] =
            j.prepare_payload(&workspace(), Modality::Image, "image/png", &proj, big_png);
        if i == 0 {
            register(&mut j, &row);
        }
        ids.push(commit(&mut j, row).0);
    }
    let recent = j.recent(&workspace(), &Filter::default(), 10).unwrap();
    assert_eq!(recent.len(), 5);
    assert!(recent.iter().all(|r| r.image_availability == "retained"));
    let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let fetched = j.items(&workspace(), &id_refs).unwrap();
    assert_eq!(fetched.len(), 5);
    assert!(fetched.iter().all(|r| r.image_availability == "retained"));
    drop(j);
    drop(fixture);

    // 2. 66 observations with ~255 KiB text payloads (~16.8 MiB total > 16 MiB MAX_RESULT_BYTES):
    //    READ_BATCH_CHUNK (25) keeps each batch well below MAX_RESULT_BYTES.
    let fixture = Fixture::new();
    let mut j = fixture.create();
    let big_text = "t".repeat(255 * 1024);
    let mut ids = Vec::new();
    for i in 0..66 {
        let row = submitted(&j, &big_text, "personal", DATE, false);
        if i == 0 {
            register(&mut j, &row);
        }
        ids.push(commit(&mut j, row).0);
    }
    let recent = j.recent(&workspace(), &Filter::default(), 70).unwrap();
    assert_eq!(recent.len(), 66);
    assert!(
        recent
            .iter()
            .all(|r| r.text.as_deref().map(String::as_str) == Some(big_text.as_str()))
    );
    let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let fetched = j.items(&workspace(), &id_refs).unwrap();
    assert_eq!(fetched.len(), 66);
}

thread_local! {
    static INHERITED_WRITER_LOCK: std::cell::RefCell<Option<Option<File>>> =
        const { std::cell::RefCell::new(None) };
}

/// Test hook: when armed, keep a duplicate of the just-locked `writer.lock`
/// fd, standing in for a child forked during `open_with` before its exec.
pub(super) fn inherit_writer_lock(lock: &File) {
    INHERITED_WRITER_LOCK.with(|slot| {
        if let Some(held) = slot.borrow_mut().as_mut() {
            *held = Some(lock.try_clone().unwrap());
        }
    });
}

fn arm_inherited_writer_lock() {
    INHERITED_WRITER_LOCK.with(|slot| *slot.borrow_mut() = Some(None));
}

fn take_inherited_writer_lock() -> File {
    INHERITED_WRITER_LOCK
        .with(|slot| slot.borrow_mut().take().flatten())
        .expect("open_with took the writer lock")
}
