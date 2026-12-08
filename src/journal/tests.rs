use super::hybrid::{FakeEncoder, FnEncoder, backfill, backfill_at, backfill_installed};
use super::*;
use crate::ids::{BootId, RetentionClass};
use std::process::Command;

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

fn spawn_crash_child(test_name: &str, envs: &[(&str, &str)], key: &[u8]) {
    use std::io::Write;
    use std::os::unix::process::ExitStatusExt;
    use std::process::Stdio;
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", test_name, "--nocapture", "--test-threads=1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    close_inherited(&mut cmd);
    let mut child = cmd.spawn().unwrap();
    child.stdin.take().unwrap().write_all(key).unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(
        output.status.signal(),
        Some(libc::SIGKILL),
        "test={test_name} envs={envs:?} code={:?} signal={:?} stderr={}",
        output.status.code(),
        output.status.signal(),
        String::from_utf8_lossy(&output.stderr)
    );
}

mod adversarial;
mod agent;
mod batch;
mod crash;
mod deletion;
mod gaps;
mod hybrid;
mod maintenance;
mod plans;
mod quota;
mod ranked;
mod seams;
mod snapshot;
mod stored_envelope;

const CANARY: &str = "journalcanaryeightyseven";
const DATE: &str = "2026-09-15T08:00:00.000000000Z";

thread_local! {
    static WAL_CAP: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

pub(super) fn wal_byte_cap() -> u64 {
    WAL_CAP.with(|cap| cap.get().unwrap_or(WAL_CEILING))
}

/// Restores the production cap when dropped, including on panic.
pub(super) struct TestCap {
    wal: Option<u64>,
}

impl TestCap {
    pub(super) fn wal(bytes: u64) -> Self {
        Self {
            wal: WAL_CAP.with(|cap| cap.replace(Some(bytes))),
        }
    }
}

impl Drop for TestCap {
    fn drop(&mut self) {
        let wal = self.wal;
        WAL_CAP.with(|cap| cap.set(wal));
    }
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
    assert_eq!(search(&journal, &workspace(), CANARY, 10).unwrap().len(), 1);
    drop(journal);
    let key = fixture.key.as_ref();
    assert_eq!(stored_format(&fixture.directory, key).as_deref(), Ok("6"));
    let path = fixture.directory.join("journal.db");
    assert!(fixture.cipher.open(&path, key, true).is_ok());
}

#[test]
fn a_symlinked_journal_file_is_still_refused() {
    let (_base, real, link) = symlinked_parent();
    let key = crate::storage::host::random_key().unwrap();
    let cipher = VerifiedCipher::test_fixture().unwrap();
    drop(open_with(&cipher, &real.join("journal"), key.as_ref(), true).unwrap());
    let directory = link.join("other");
    drop(open_with(&cipher, &directory, key.as_ref(), true).unwrap());
    let path = directory.join("journal.db");
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(real.join("journal/journal.db"), &path).unwrap();
    let refused = open_with(&cipher, &directory, key.as_ref(), false).err();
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

fn open_with(
    cipher: &VerifiedCipher,
    directory: &Path,
    key: &[u8],
    create: bool,
) -> Result<Journal, String> {
    Journal::open_clocked(cipher, directory, key, create, None, None)
}

fn search(
    journal: &Journal,
    workspace: &WorkspaceId,
    query: &str,
    limit: usize,
) -> Result<Vec<Record>, String> {
    journal.search_filtered(workspace, query, &Filter::default(), limit)
}

fn cleanup_pending(journal: &Journal) -> bool {
    journal.maintenance_failed
        || journal
            .db
            .scalar(
                "SELECT cleanup_pending FROM journal_maintenance WHERE singleton=1",
                &[],
            )
            .unwrap()
            != Cell::Integer(0)
}

fn image_payload_count(journal: &Journal) -> i64 {
    integer(
        journal
            .db
            .scalar("SELECT count(*) FROM payloads WHERE modality='image'", &[])
            .unwrap(),
    )
    .unwrap()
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
        open_with(&self.cipher, &self.directory, self.key.as_ref(), true).unwrap()
    }
    fn create_with_views(&self, views_dir: PathBuf) -> Journal {
        Journal::open_clocked(
            &self.cipher,
            &self.directory,
            self.key.as_ref(),
            true,
            None,
            Some(views_dir),
        )
        .unwrap()
    }
    fn reopen(&self) -> Journal {
        open_with(&self.cipher, &self.directory, self.key.as_ref(), false).unwrap()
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

fn submitted(
    journal: &Journal,
    marker: &str,
    workspace: &str,
    date: &str,
    paired: bool,
) -> JournalSubmission {
    let id = SubmissionId::parse(&random_id().unwrap()).unwrap();
    let workspace = WorkspaceId::parse(workspace).unwrap();
    let (source_id, feeder, mono_end) = if paired {
        (
            "00000000-0000-4000-8000-000000000005",
            "window",
            1080000000u64,
        )
    } else {
        (
            "00000000-0000-4000-8000-000000000004",
            "note",
            1080000000u64,
        )
    };
    let time = json!({
        "wall_start": date,
        "wall_end": date,
        "monotonic_start_ns": "1000000000",
        "monotonic_end_ns": mono_end.to_string(),
        "clock_domain_id": SYNTHETIC_BOOT,
    });
    let mut representations = vec![json!({
        "time": time,
        "projection_version": TEXT_PROJECTION,
        "quality": {
            "status": "complete_for_extent",
            "reasons": [],
            "redacted_regions": 0,
            "limits_reached": [],
        },
        "kind": "text",
        "extent": "explicit_document",
        "approved_text_utf8_bytes": marker.len(),
        "editable_state": "unknown",
    })];
    let png_bytes = include_bytes!("../../tests/fixtures/journal/image-payload.png");
    if paired {
        representations.push(json!({
            "time": time,
            "projection_version": "window-png/1",
            "quality": {
                "status": "redacted",
                "reasons": ["ax_secure_text_field"],
                "redacted_regions": 1,
                "limits_reached": [],
            },
            "kind": "image",
            "extent": "window_surface",
            "mime_type": "image/png",
            "capture_mode": "automatic_native",
            "review": null,
            "original_width": 1280,
            "original_height": 800,
            "stored_width": 1000,
            "stored_height": 600,
            "encoded_bytes": png_bytes.len(),
            "color_space": "sRGB",
            "crop_in_source_pixels": {
                "x": 140,
                "y": 100,
                "width": 1000,
                "height": 600,
            },
            "opaque_masks_in_stored_pixels": [
                {"x": 750, "y": 0, "width": 250, "height": 80}
            ],
            "source_scale": {
                "reference_space": "window_points",
                "pixels_per_unit_x": 2.0,
                "pixels_per_unit_y": 2.0,
            },
        }));
    }
    let metadata = json!({
        "schema_version": 1,
        "device_id": SYNTHETIC_DEVICE,
        "boot_id": SYNTHETIC_BOOT,
        "workspace_id": workspace.as_str(),
        "adapter": {
            "name": "synthetic-runtime",
            "version": "0.1.0-spec",
            "submission_id": id.as_str(),
        },
        "source": {
            "source_id": source_id,
            "kind": "agent",
            "identity_method": "agent_feeder",
            "agent": {"feeder": feeder},
            "approved_label": null,
            "approved_locator": null,
        },
        "authorization": {
            "policy_version": 1,
            "policy_epoch": "0",
            "session_epoch": "0",
            "source_epoch": "0",
            "grant_ids": [format!("agents-{feeder}-text")],
        },
        "time": time,
        "trigger": "manual",
        "actor": "unknown",
        "capture_group_id": if paired { json!("00000000-0000-4000-8000-000000000034") } else { Value::Null },
        "temporal_relation": if paired { "time_adjacent" } else { "single_modality" },
        "representations": representations,
        "modality_status": {
            "text": "available",
            "image": if paired { "available" } else { "not_enabled" },
        },
    });
    let bytes=serde_json::to_vec(&json!({"schema_version":1,"encoding":"UTF-8","stage":"approved_projection","offset_unit":"utf8_bytes","blocks":[{"block_id":"fixture","order":0,"role":"code","text":marker,"visibility":"window_text"}]})).unwrap();
    let mut payloads = vec![journal.prepare_payload(
        &workspace,
        Modality::Text,
        "approved-text-json",
        TEXT_PROJECTION,
        bytes,
    )];
    if paired {
        payloads.push(journal.prepare_payload(
            &workspace,
            Modality::Image,
            "image/png",
            "window-png/1",
            png_bytes.to_vec(),
        ));
    }
    JournalSubmission {
        id,
        workspace,
        source: SourceId::parse(source_id).unwrap(),
        device: DeviceId::parse(SYNTHETIC_DEVICE).unwrap(),
        boot: BootId::parse(SYNTHETIC_BOOT).unwrap(),
        wall_start_utc: date.into(),
        wall_end_utc: date.into(),
        monotonic_start_ns: 1_000_000_000,
        monotonic_end_ns: mono_end,
        retention: RetentionClass::Text,
        metadata,
        payloads,
        appshot_meta: None,
    }
}

fn register(journal: &mut Journal, s: &JournalSubmission) {
    journal
        .register_source(&s.workspace, &s.source, &s.metadata["source"])
        .unwrap();
}
fn commit(journal: &mut Journal, s: JournalSubmission) -> (String, u64) {
    match journal.store(s) {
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
    let hits = search(&j, &workspace(), CANARY, 10).unwrap();
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().all(|r| {
        r.text
            .as_deref()
            .is_some_and(|body| body.as_str() == marker)
    }));
    assert!(hits.iter().any(|r| r.envelope["observation_id"] == id));
    assert!(
        search(
            &j,
            &workspace(),
            "journalcanaryeightyseven OR nonexistent",
            10
        )
        .unwrap()
        .is_empty()
    );
    assert!(search(&j, &workspace(), "\" OR *", 10).unwrap().is_empty());
    assert!(search(&j, &workspace(), "", 10).is_err());
    assert!(j.timeline(&workspace(), 101).is_err());
    scan_encrypted(&f.directory, CANARY.as_bytes());
    drop(hits);
    drop(j);
    let j = f.reopen();
    assert_eq!(search(&j, &workspace(), CANARY, 10).unwrap().len(), 2);
    assert_eq!(
        integer(
            j.db.scalar(
                "SELECT count(*) FROM observations WHERE workspace_id='personal'",
                &[],
            )
            .unwrap()
        )
        .unwrap(),
        2
    );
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
    let envelope = search(&j, &workspace(), CANARY, 1).unwrap();
    assert_eq!(envelope[0].envelope["authorization"]["class"], "capture");
    assert!(envelope[0].envelope.get("digest_scheme_version").is_none());
    drop(envelope);
    assert_eq!(
        text(&j
            .db
            .scalar(
                "SELECT ifnull(json_extract(envelope_json,'$.authorization.class'),'column only') FROM observations WHERE observation_id=?1",
                &[Param::Text(&id)],
            )
            .unwrap())
        .unwrap(),
        "column only"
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
    assert!(open_with(&f.cipher, &f.directory, f.key.as_ref(), false).is_err());
    drop(j);
    let before = fs::read(f.directory.join("journal.db")).unwrap();
    let mut wrong = Zeroizing::new(*f.key);
    wrong[0] ^= 1;
    assert!(open_with(&f.cipher, &f.directory, wrong.as_ref(), false).is_err());
    assert!(open_with(&f.cipher, &f.directory, &[], false).is_err());
    assert!(before == fs::read(f.directory.join("journal.db")).unwrap());
    assert_eq!(
        search(&f.reopen(), &workspace(), CANARY, 10).unwrap().len(),
        1
    );
    let fresh = f.directory.with_extension("missing");
    assert!(open_with(&f.cipher, &fresh, &[], true).is_err());
    assert!(!fresh.exists());
}

#[test]
fn transaction_faults_are_atomic_and_retry_is_idempotent() {
    let f = Fixture::new();
    let mut j = f.create();
    for point in ["capacity", "after_payloads", "before_commit"] {
        let s = submitted(&j, CANARY, "personal", DATE, false);
        register(&mut j, &s);
        j.fault = Some(Fault {
            point,
            crash: false,
        });
        assert_eq!(j.store(s), Outcome::WriteFailed);
        assert_eq!(count(&j, "observations"), 0);
        assert_eq!(count(&j, "payloads"), 0);
        assert_eq!(count(&j, "text_search"), 0);
    }
    let s = submitted(&j, CANARY, "personal", DATE, false);
    let id = s.id.clone();
    let (observation_id, _) = commit(&mut j, s);
    let mut retry = submitted(&j, CANARY, "personal", DATE, false);
    retry.id = id.clone();
    retry.metadata["adapter"]["submission_id"] = json!(id.as_str());
    assert_eq!(j.store(retry), Outcome::Superseded { observation_id });
    assert_eq!(count(&j, "observations"), 1);
    assert_eq!(count(&j, "payloads"), 1);
    j.fault = Some(Fault {
        point: "capacity",
        crash: false,
    });
    assert_eq!(j.forget(&Forget::All).unwrap(), 1);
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
    assert_eq!(j.store(s), Outcome::Rejected(GapReason::SizeLimit));
    assert_eq!(count(&j, "observations"), 2);
    assert_eq!(count(&j, "coverage_gaps"), 1);
    let mut s = submitted(&j, "short", "personal", DATE, false);
    s.payloads[0].bytes = Zeroizing::new(format!(
        r#"{{"schema_version":1,"encoding":"UTF-8","stage":"approved_projection","offset_unit":"utf8_bytes","blocks":[{{"block_id":"b1","order":0,"role":"code","text":"{}","text":"short","visibility":"window_text"}}]}}"#,
        "a".repeat(300_000)
    ).into_bytes());
    s.payloads[0].keyed_digest = j.digest(&s.workspace, &s.payloads[0]);
    assert_eq!(j.store(s), Outcome::Rejected(GapReason::SizeLimit));
    assert_eq!(count(&j, "payloads"), 2);
    assert_eq!(count(&j, "observations"), 2);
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
    assert_eq!(image_payload_count(&j), 0);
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
        assert_eq!(j.store(s), Outcome::WriteFailed);
        assert_eq!(j.write_failed_count(), 1);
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
    let s = submitted(&j, CANARY, "personal", DATE, false);
    assert_eq!(j.store(s), Outcome::Rejected(GapReason::SourceChanged));
    let mut s = submitted(&j, CANARY, "personal", DATE, false);
    register(&mut j, &s);
    s.metadata["source"]["approved_label"] = json!("different-approved-source");
    j.next_gap_flush = Instant::now();
    assert_eq!(j.store(s), Outcome::Rejected(GapReason::SourceChanged));
    assert_eq!(j.write_failed_count(), 0);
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
        assert!(matches!(j.store(s), Outcome::Rejected(_)));
    }
    let mut s = submitted(&j, CANARY, "personal", DATE, false);
    s.metadata["digest_scheme_version"] = json!(1);
    assert!(matches!(j.store(s), Outcome::Rejected(_)));
    let mut s = submitted(&j, CANARY, "personal", DATE, false);
    s.monotonic_start_ns += 1;
    assert!(matches!(j.store(s), Outcome::Rejected(_)));
    let mut s = submitted(&j, CANARY, "personal", DATE, false);
    s.payloads[0].keyed_digest[0] ^= 1;
    assert!(matches!(j.store(s), Outcome::Rejected(_)));
    let mut s = submitted(&j, CANARY, "personal", DATE, false);
    s.metadata["source"]["approved_label"] = json!("forbidden-canary");
    assert!(matches!(j.store(s), Outcome::Rejected(_)));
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
    assert!(open_with(&f.cipher, &f.directory, f.key.as_ref(), false).is_err());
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
        Cell::Text("6".into())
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
    // Recent follows captured wall time, so a wall-clock rollback reorders it.
    // Intended: a backfill must not bury a newer note. Boot/monotonic/device_sequence stay
    // consistent; a future captured time is still refused at intake.
    assert!(rows[0].envelope["device_sequence"] == "1");
    assert!(rows[0].envelope["time"]["wall_start"] == DATE);
    assert!(rows[1].envelope["device_sequence"] == "2");
    assert!(rows[1].envelope["time"]["wall_start"] == "2026-09-14T08:00:00Z");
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
        "UPDATE observations SET device_id=observation_id, device_sequence=1",
        &[],
    )
    .unwrap();
    let ids = |rows: Vec<Record>| {
        rows.into_iter()
            .map(|row| row.envelope["observation_id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let searched = ids(search(&j, &workspace(), marker, 10).unwrap());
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
