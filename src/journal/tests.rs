use super::*;
use crate::policy::admission::{DenyReason, Want};
use crate::policy::epoch::{SessionEpoch, SourceEpoch};
use crate::policy::identity::SourceIdentity;
use crate::policy::ids::{BootId, RetentionClass};
use crate::policy::scripted::ScriptedGate;
use crate::runtime::sink::Sink;
use crate::runtime::{CaptureOutcome, CaptureRuntime, PausePoll};
use std::cell::Cell as Counter;
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};

fn cloexec_inherited(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: child after fork; async-signal-safe only. Darwin's default
    // NOFILE is 256 — a parallel suite can fill the table so execve fails
    // (WIFEXITED, signal None). Linux-only close_range left macOS children
    // holding other tests' lock OFDs (flock stays held after Drop).
    unsafe {
        cmd.pre_exec(|| {
            let mut lim = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) == 0 && (lim.rlim_cur as u64) < 1024 {
                let hard = lim.rlim_max as u64;
                let next = if hard == libc::RLIM_INFINITY as u64 {
                    4096
                } else {
                    4096u64.min(hard)
                };
                if next > lim.rlim_cur as u64 {
                    lim.rlim_cur = next as libc::rlim_t;
                    let _ = libc::setrlimit(libc::RLIMIT_NOFILE, &lim);
                }
            }
            #[cfg(target_os = "linux")]
            let _ = libc::close_range(
                3,
                libc::c_uint::MAX,
                libc::CLOSE_RANGE_CLOEXEC as libc::c_int,
            );
            #[cfg(not(target_os = "linux"))]
            {
                let max = if (lim.rlim_cur as u64) > 3 && (lim.rlim_cur as u64) <= 1_048_576 {
                    lim.rlim_cur as libc::c_int
                } else {
                    4096
                };
                for fd in 3..max {
                    libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                }
            }
            Ok(())
        });
    }
}

mod adversarial;
mod blackbox;
mod deletion;
mod gaps;
mod maintenance;
mod quota;
mod resume;
mod retry;

const CANARY: &str = "journalcanaryeightyseven";
const DATE: &str = "2026-09-15T08:00:00.000000000Z";

#[test]
fn keyed_native_fixture_creates_reopens_and_preserves_existing_store() {
    let fixture = Fixture::new();
    let run = |key: &[u8], create| {
        keyed_probe::exercise_with(&fixture.cipher, &fixture.directory, key, create)
    };
    assert!(run(&[], true).is_err());
    assert!(!fixture.directory.exists());
    assert!(run(fixture.key.as_ref(), false).is_err());
    assert!(!fixture.directory.exists());
    assert_eq!(
        run(fixture.key.as_ref(), true).unwrap()["correct_key_reopen"],
        true
    );
    let before = fs::read(fixture.directory.join("journal.db")).unwrap();
    assert!(run(fixture.key.as_ref(), true).is_err());
    let mut wrong = Zeroizing::new(*fixture.key);
    wrong[0] ^= 1;
    assert!(run(wrong.as_ref(), false).is_err());
    assert_eq!(
        before,
        fs::read(fixture.directory.join("journal.db")).unwrap()
    );
    assert_eq!(
        run(fixture.key.as_ref(), false).unwrap()["restart_mode"],
        true
    );
}

#[test]
fn keyed_hold_samples_open_handle_and_releases_for_reopen() {
    let _ = keyed_probe::hold_close();
    let fixture = Fixture::new();
    assert_eq!(
        keyed_probe::exercise_with(
            &fixture.cipher,
            &fixture.directory,
            fixture.key.as_ref(),
            true
        )
        .unwrap()["correct_key_reopen"],
        true
    );
    let before = fs::read(fixture.directory.join("journal.db")).unwrap();
    let mut wrong = Zeroizing::new(*fixture.key);
    wrong[0] ^= 1;
    assert!(
        keyed_probe::hold_open_with(&fixture.cipher, &fixture.directory, wrong.as_ref()).is_err()
    );
    assert!(keyed_probe::hold_sample().is_err());
    assert_eq!(
        before,
        fs::read(fixture.directory.join("journal.db")).unwrap()
    );
    keyed_probe::hold_open_with(&fixture.cipher, &fixture.directory, fixture.key.as_ref()).unwrap();
    assert_eq!(keyed_probe::hold_sample().unwrap()["open_handle"], true);
    assert!(
        keyed_probe::hold_open_with(&fixture.cipher, &fixture.directory, fixture.key.as_ref())
            .is_err()
    );
    keyed_probe::hold_close().unwrap();
    assert!(keyed_probe::hold_sample().is_err());
    assert_eq!(
        keyed_probe::exercise_with(
            &fixture.cipher,
            &fixture.directory,
            fixture.key.as_ref(),
            false
        )
        .unwrap()["restart_mode"],
        true
    );
    assert_eq!(
        before,
        fs::read(fixture.directory.join("journal.db")).unwrap()
    );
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

struct Fixture {
    directory: PathBuf,
    cipher: VerifiedCipher,
    key: Zeroizing<[u8; 32]>,
}
impl Fixture {
    fn new() -> Self {
        let mut key = Zeroizing::new([0u8; 32]);
        File::open("/dev/urandom")
            .unwrap()
            .read_exact(key.as_mut_slice())
            .unwrap();
        Self {
            directory: fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(format!("fatfish-journal-{}", random_id().unwrap())),
            cipher: VerifiedCipher::test_fixture().unwrap(),
            key,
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
    let f = Fixture::new();
    let mut j = f.create();
    let mut s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    let version = format!("{}/1", "a".repeat(33 * 1024 * 1024 - 2));
    s.metadata["representations"][0]["projection_version"] = json!(version.clone());
    s.payloads[0].projection_version = version;
    s.payloads[0].keyed_digest = j.digest(&s.workspace, &s.payloads[0]);
    assert_eq!(schema::validate_submitted(&s.metadata), Ok(()));
    assert!(s.byte_len() > 32 * 1024 * 1024);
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
fn retention_expires_links_then_shared_payloads_and_metadata() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, true);
    register(&mut j, &s);
    commit(&mut j, s);
    j.expire("2026-09-22T10:00:00+02:00").unwrap();
    let rows = j.timeline(&workspace(), 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text_availability, "retained");
    assert_eq!(rows[0].image_availability, "expired");
    assert_eq!(count(&j, "payloads"), 1);
    let s = submitted(&j, CANARY, "personal", "2026-09-20T08:00:00Z", true);
    commit(&mut j, s);
    j.expire("2026-10-15T08:00:00Z").unwrap();
    assert_eq!(count(&j, "observations"), 1);
    assert_eq!(count(&j, "payloads"), 1);
    assert_eq!(j.search(&workspace(), CANARY, 10).unwrap().len(), 1);
    j.expire("2026-10-20T03:00:00-05:00").unwrap();
    assert_eq!(count(&j, "observations"), 0);
    assert_eq!(count(&j, "payloads"), 0);
    assert_eq!(count(&j, "text_search"), 0);
}

#[test]
fn forget_is_scoped_and_cancels_pending_work_before_deletion() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    let source = s.source.clone();
    commit(&mut j, s);
    let s = submitted(&j, CANARY, "personal", "2026-09-16T08:00:00Z", false);
    commit(&mut j, s);
    let s = submitted(&j, CANARY, "personal", DATE, false);
    let id = s.id.clone();
    assert!(matches!(j.accept(s, &allow), Acceptance::Accepted(_)));
    let scope = Forget::Period {
        workspace: workspace(),
        start_utc: "2026-09-15T09:59:59+02:00".into(),
        end_utc: "2026-09-15T10:00:01+02:00".into(),
    };
    assert_eq!(j.preview_forget(&scope).unwrap(), 1);
    let invalidated = Counter::new(false);
    assert_eq!(
        j.forget(&scope, || {
            invalidated.set(true);
            Ok(())
        })
        .unwrap(),
        1
    );
    assert!(invalidated.get());
    assert_eq!(
        j.commit_accepted(&id, &allow),
        Some(Outcome::RevokedInFlight(GapReason::SourceChanged))
    );
    assert!(j.commit_accepted(&id, &allow).is_none());
    assert_eq!(count(&j, "payloads"), 1);
    assert_eq!(j.search(&workspace(), CANARY, 10).unwrap().len(), 1);
    assert_eq!(
        j.forget(
            &Forget::Source {
                workspace: workspace(),
                source
            },
            || Ok(())
        )
        .unwrap(),
        1
    );
    assert!(j.search(&workspace(), CANARY, 10).unwrap().is_empty());
    drop(j);
    assert!(f.reopen().timeline(&workspace(), 10).unwrap().is_empty());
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
        j.db.execute("UPDATE schema_meta SET value='3'", &[])?;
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
        Cell::Text("2".into())
    );
}

#[test]
fn wall_clock_rollback_keeps_monotonic_and_commit_order() {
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
    assert!(rows[0].envelope["device_sequence"] == "2");
    assert!(rows[0].envelope["time"]["wall_start"] == "2026-09-14T08:00:00Z");
}

#[test]
fn synthetic_runtime_commits_aborts_pauses_and_stays_paused_on_restart() {
    let f = Fixture::new();
    let mut journal = f.create();
    let identity = SourceIdentity::Native {
        bundle_id: "com.fixture.notes".into(),
        process_instance_id: "p1".into(),
        window_token: "w1".into(),
    };
    let source = SourceId::parse("00000000-0000-4000-8000-000000000043").unwrap();
    let mut memory = CaptureRuntime::new(ScriptedGate::admitting());
    memory.adapter_mut().set_resolved(identity.clone());
    assert!(matches!(
        memory.capture(&source, &identity, Want::Text),
        CaptureOutcome::Submitted(_)
    ));
    let retained = &memory.sink().retained()[0];
    let source_metadata = json!({"source_id":source.as_str(),"kind":"native","application":{"bundle_id":"com.fixture.notes","process_instance_id":"p1"},"identity_method":"native_process_window","source_token":"w1","approved_label":null,"approved_locator":null});
    journal
        .register_source(&retained.workspace, &source, &source_metadata)
        .unwrap();
    let scope = retained.workspace.clone();
    let mut runtime = CaptureRuntime::with_sink(ScriptedGate::admitting(), journal);
    runtime.adapter_mut().set_resolved(identity.clone());
    assert!(matches!(
        runtime.capture(&source, &identity, Want::Text),
        CaptureOutcome::Denied(DenyReason::Paused)
    ));
    runtime.gate_mut().verify_session();
    runtime.resume().unwrap();
    let CaptureOutcome::Accepted(id) = runtime.capture(&source, &identity, Want::Text) else {
        panic!("journal submission not accepted");
    };
    assert_eq!(runtime.sink().inspect(&scope).unwrap().observations, 0);
    assert!(matches!(
        runtime.complete_accepted(&id),
        CaptureOutcome::Submitted(_)
    ));
    assert_eq!(runtime.sink().inspect(&scope).unwrap().observations, 1);
    let CaptureOutcome::Accepted(id) = runtime.capture(&source, &identity, Want::Text) else {
        panic!("journal submission not accepted");
    };
    runtime.begin_pause();
    assert!(matches!(
        runtime.poll_pause(),
        PausePoll::Acknowledged { .. }
    ));
    assert!(matches!(
        runtime.complete_accepted(&id),
        CaptureOutcome::Gap(GapReason::Paused)
    ));
    assert!(matches!(
        runtime.complete_accepted(&id),
        CaptureOutcome::Gap(GapReason::AdapterUnavailable)
    ));
    assert_eq!(runtime.sink().inspect(&scope).unwrap().observations, 1);
    drop(runtime);
    let journal = f.reopen();
    assert!(journal.is_paused());
    let mut runtime = CaptureRuntime::with_sink(ScriptedGate::admitting(), journal);
    runtime.adapter_mut().set_resolved(identity.clone());
    assert!(matches!(
        runtime.capture(&source, &identity, Want::Text),
        CaptureOutcome::Denied(DenyReason::Paused)
    ));
    assert_eq!(runtime.adapter().acquire_count(), 0);
}

#[test]
fn crash_child() {
    let Ok(directory) = std::env::var("FATFISH_CRASH_DIRECTORY") else {
        return;
    };
    let point = std::env::var("FATFISH_CRASH_POINT").unwrap();
    let mut key = Zeroizing::new([0u8; 32]);
    std::io::stdin().read_exact(key.as_mut_slice()).unwrap();
    let cipher = VerifiedCipher::test_fixture().unwrap();
    let mut j = Journal::open_with(&cipher, Path::new(&directory), key.as_ref(), false).unwrap();
    if point == "resume_after_commit" {
        j.fault = Some(Fault {
            point: "resume_after_commit",
            crash: true,
        });
    }
    j.persist_resume().unwrap();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    let id = s.id.clone();
    assert!(matches!(j.accept(s, &allow), Acceptance::Accepted(_)));
    if point == "capacity" {
        j.fault = Some(Fault {
            point: "capacity",
            crash: true,
        });
    }
    if point == "after_payloads" {
        j.fault = Some(Fault {
            point: "after_payloads",
            crash: true,
        });
    }
    j.commit_accepted(&id, &allow);
    kill_test_process();
}

#[test]
fn test_inspector_exercises_the_runtime_without_plaintext_output() {
    let f = Fixture::new();
    let report = probe::exercise_with(&f.cipher, &f.directory).unwrap();
    assert!(report["status"] == "SYNTHETIC_JOURNAL_PASS");
    assert!(!f.directory.exists());
    crate::Report::emit(report);
}

#[test]
fn sqlite_full_rolls_back_and_leaves_control_and_deletion_available() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    commit(&mut j, s);
    let pages = integer(j.db.scalar("PRAGMA page_count", &[]).unwrap()).unwrap();
    j.db.execute(&format!("PRAGMA max_page_count={}", pages + 1), &[])
        .unwrap();
    let s = submitted(&j, &"boundword ".repeat(20_000), "personal", DATE, false);
    let id = s.id.clone();
    assert!(matches!(j.accept(s, &allow), Acceptance::Accepted(_)));
    assert_eq!(j.commit_accepted(&id, &allow), Some(Outcome::WriteFailed));
    assert_eq!(count(&j, "observations"), 1);
    assert_eq!(count(&j, "payloads"), 1);
    assert_eq!(j.in_flight_bytes(), 0);
    j.persist_pause(PolicyEpoch::ZERO).unwrap();
    assert_eq!(j.forget(&Forget::All, || Ok(())).unwrap(), 1);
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

#[test]
fn reads_hide_expired_references_before_maintenance_and_open_purges_them() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    commit(&mut j, s);
    j.db.execute(
        "UPDATE observation_payloads SET expires_at_utc='2026-09-14T00:00:00.000000000Z'",
        &[],
    )
    .unwrap();
    assert!(j.search(&workspace(), CANARY, 10).unwrap().is_empty());
    let rows = j.timeline(&workspace(), 10).unwrap();
    assert_eq!(rows[0].text_availability, "expired");
    assert!(rows[0].text.is_none());
    drop(rows);
    drop(j);
    let j = f.reopen();
    assert_eq!(count(&j, "payloads"), 0);
    assert_eq!(count(&j, "text_search"), 0);
    assert_eq!(count(&j, "observations"), 1);
}

#[test]
fn startup_expiry_failure_keeps_paused_recovery_and_forget_available() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    commit(&mut j, s);
    j.db.execute(
        "UPDATE observation_payloads SET expires_at_utc='2026-09-14T00:00:00.000000000Z'",
        &[],
    )
    .unwrap();
    j.db.execute(
        "CREATE TRIGGER expiry_fault BEFORE DELETE ON observation_payloads BEGIN SELECT RAISE(ABORT,'synthetic_expiry_failure'); END",
        &[],
    ).unwrap();
    drop(j);

    let mut j = f.reopen();
    assert!(j.is_paused());
    assert_eq!(j.write_failed_count(), 1);
    assert!(j.inspect(&workspace()).unwrap().cleanup_pending);
    assert_eq!(count(&j, "payloads"), 1);
    assert!(j.search(&workspace(), CANARY, 10).unwrap().is_empty());
    assert!(j.timeline(&workspace(), 10).unwrap()[0].text.is_none());
    let s = submitted(&j, CANARY, "personal", DATE, false);
    assert_eq!(
        j.accept(s, &allow),
        Acceptance::Terminal(Outcome::RejectedBeforeAccept(GapReason::Paused))
    );
    assert_eq!(j.persist_resume(), Err(GapReason::StorageBlocked));
    assert!(j.is_paused());
    j.persist_pause(PolicyEpoch::ZERO).unwrap();

    j.db.execute("DROP TRIGGER expiry_fault", &[]).unwrap();
    assert_eq!(j.forget(&Forget::All, || Ok(())).unwrap(), 1);
    assert_eq!(count(&j, "payloads"), 0);
    assert!(j.inspect(&workspace()).unwrap().cleanup_pending);
    j.persist_resume().unwrap();
    assert!(!j.is_paused());
    assert!(!j.inspect(&workspace()).unwrap().cleanup_pending);
    let s = submitted(&j, CANARY, "personal", DATE, false);
    assert_eq!(commit(&mut j, s).1, 2);
}

#[test]
fn external_reader_cannot_force_capture_past_the_wal_ceiling() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    commit(&mut j, s);
    j.db.execute("CREATE TABLE wal_pressure(data BLOB)", &[])
        .unwrap();
    j.checkpoint().unwrap();
    let reader = f
        .cipher
        .open(&f.directory.join("journal.db"), f.key.as_ref(), true)
        .unwrap();
    reader.execute("BEGIN", &[]).unwrap();
    reader
        .query("SELECT observation_id FROM observations", &[])
        .unwrap();
    let bytes = vec![0u8; 256 * 1024];
    let wal = f.directory.join("journal.db-wal");
    while fs::metadata(&wal).unwrap().len() < WAL_CEILING - 512 * 1024 {
        j.db.execute(
            "INSERT INTO wal_pressure VALUES(?1)",
            &[Param::Blob(&bytes)],
        )
        .unwrap();
    }
    let before = fs::metadata(&wal).unwrap().len();
    assert!(before < WAL_CEILING);
    let s = submitted(&j, CANARY, "personal", DATE, false);
    let id = s.id.clone();
    assert!(matches!(j.accept(s, &allow), Acceptance::Accepted(_)));
    assert_eq!(j.commit_accepted(&id, &allow), Some(Outcome::WriteFailed));
    assert_eq!(fs::metadata(&wal).unwrap().len(), before);
    assert_eq!(count(&j, "observations"), 1);
    reader.execute("ROLLBACK", &[]).unwrap();
    drop(reader);
    let s = submitted(&j, CANARY, "personal", DATE, false);
    commit(&mut j, s);
    assert!(fs::metadata(&wal).unwrap().len() < WAL_CEILING);
    assert_eq!(count(&j, "observations"), 2);
}

#[test]
fn quota_pressure_suppresses_optional_image_before_permitted_text() {
    let f = Fixture::new();
    let mut j = f.create();
    let s = submitted(&j, CANARY, "personal", DATE, true);
    register(&mut j, &s);
    j.checkpoint().unwrap();
    let text_bytes = s.payloads[0].bytes.len() as u64;
    let budget = 1024 * 1024 + text_bytes * 4 + 1024;
    let padding = File::create(f.directory.join("quota.padding")).unwrap();
    padding
        .set_len(STORE_QUOTA - directory_bytes(&f.directory).unwrap() - budget)
        .unwrap();
    commit(&mut j, s);
    let rows = j.timeline(&workspace(), 10).unwrap();
    assert!(rows[0].envelope["modality_status"]["image"] == "suppressed");
    assert!(rows[0].text.is_some());
    assert_eq!(j.inspect(&workspace()).unwrap().image_payloads, 0);
}

#[test]
fn quota_pressure_reclaims_expiry_and_wal_before_suppressing_images() {
    for expired in [false, true] {
        let f = Fixture::new();
        let mut j = f.create();
        let old = submitted(&j, "old-synthetic-text", "personal", DATE, false);
        register(&mut j, &old);
        commit(&mut j, old);
        let s = submitted(&j, CANARY, "personal", DATE, true);
        register(&mut j, &s);
        j.checkpoint().unwrap();
        if expired {
            j.db.execute(
                "UPDATE observation_payloads SET expires_at_utc='2026-09-14T00:00:00.000000000Z'",
                &[],
            )
            .unwrap();
        }
        // Repeated updates leave reclaimable WAL without growing the main database.
        for _ in 0..32 {
            j.db.execute(
                "UPDATE journal_maintenance SET cleanup_pending=1-cleanup_pending WHERE singleton=1",
                &[],
            ).unwrap();
        }
        let budget = 1024 * 1024 + s.payloads[0].bytes.len() as u64 * 4 + 1024;
        let padding = File::create(f.directory.join("quota.padding")).unwrap();
        padding
            .set_len(STORE_QUOTA - directory_bytes(&f.directory).unwrap() - budget)
            .unwrap();
        assert!(!j.payload_budget(s.byte_len() as u64).unwrap());
        let id = s.id.clone();
        assert!(matches!(j.accept(s, &allow), Acceptance::Accepted(_)));
        assert_eq!(j.pending[&id].payloads.len(), 2);
        assert_eq!(count(&j, "payloads"), if expired { 0 } else { 1 });
        assert!(matches!(
            j.commit_accepted(&id, &allow),
            Some(Outcome::Committed { .. })
        ));
        let rows = j.timeline(&workspace(), 10).unwrap();
        assert!(rows[0].text.is_some());
        assert_eq!(rows[0].image_availability, "retained");
    }
}

#[test]
fn process_crash_before_during_after_commit_recovers_atomically() {
    for point in [
        "capacity",
        "after_payloads",
        "after_commit",
        "resume_after_commit",
    ] {
        let f = Fixture::new();
        let mut j = f.create();
        let s = submitted(&j, CANARY, "personal", DATE, false);
        register(&mut j, &s);
        drop(j);
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "journal::tests::crash_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("FATFISH_CRASH_DIRECTORY", &f.directory)
        .env("FATFISH_CRASH_POINT", point)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
        cloexec_inherited(&mut cmd);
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
            "point={point} code={:?} signal={:?} stderr={}",
            output.status.code(),
            output.status.signal(),
            String::from_utf8_lossy(&output.stderr)
        );
        let j = f.reopen();
        assert!(j.is_paused());
        if point == "resume_after_commit" {
            assert_eq!(
                j.db.scalar("SELECT paused FROM control_state WHERE singleton=1", &[])
                    .unwrap(),
                Cell::Integer(0)
            );
        }
        let expected = i64::from(point == "after_commit");
        assert_eq!(count(&j, "observations"), expected);
        assert_eq!(count(&j, "payloads"), expected);
        assert_eq!(count(&j, "text_search"), expected);
        assert_eq!(
            j.db.scalar("SELECT count(*) FROM pragma_foreign_key_check", &[])
                .unwrap(),
            Cell::Integer(0)
        );
        scan_encrypted(&f.directory, CANARY.as_bytes());
    }
}
