//! Thin owner-control surface over live policy, bounded acquisition, encrypted journal.
//!
//! Enrollment, recording, and journal availability are separate fields. Pause is
//! requested by [`OwnerControls::pause`]; it is confirmed only after
//! [`OwnerControls::poll`] sees a barrier ack. Failed/pending must not be treated
//! as paused. [`OwnerControls::stop`] is an independent stop path; [`OwnerControls::close`]
//! (and `Drop`) also request+poll pause. Inspect/search read the journal.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::journal::{Forget, Journal};
use crate::policy::admission::{DenyReason, Want};
use crate::policy::authority::{Permissions, PolicyAuthority};
use crate::policy::identity::SourceIdentity;
use crate::policy::ids::{SourceId, SubmissionId, WorkspaceId};
use crate::runtime::adapter::approved_text;
use crate::runtime::{CaptureOutcome, CaptureRuntime, PauseFailure, PausePoll};
use crate::storage::VerifiedCipher;

mod rehearsal;
pub use rehearsal::RehearsalConfig;
use rehearsal::{OwnerClock, Rehearsal};

const BUNDLE_DEFAULT: &str = "com.fixture.notes";
const SOURCE: &str = "00000000-0000-4000-8000-000000000063";
const CANARY: &str = "bra63ownercanary";
const WORKSPACE: &str = "personal";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Requested {
    Running,
    Paused,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Confirmed {
    Running,
    Pausing,
    Paused,
    Failed { reason: PauseFailure },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionLife {
    Open,
    Closed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Enrollment {
    Absent,
    Present {
        source_id: String,
        bundle_id: String,
        grant_active: bool,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Recording {
    pub requested: Requested,
    pub confirmed: Confirmed,
    pub epoch: Option<u64>,
    pub session: SessionLife,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum JournalAvailability {
    Available {
        observations: u64,
        oldest_evidence_utc: Option<String>,
        cleanup_pending: bool,
    },
    Unavailable {
        reason: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct OwnerSnapshot {
    pub enrollment: Enrollment,
    pub recording: Recording,
    pub journal: JournalAvailability,
}

pub struct RetainedText {
    pub source_id: String,
    pub bundle_id: String,
    pub wall_start_utc: String,
    pub wall_end_utc: String,
    pub text: String,
}

pub struct OwnerControls {
    runtime: CaptureRuntime<Journal, PolicyAuthority<OwnerClock>>,
    workspace: WorkspaceId,
    source: SourceId,
    identity: SourceIdentity,
    requested: Requested,
    closed: bool,
    rehearsal: Option<Rehearsal>,
}

impl OwnerControls {
    pub fn open(
        library: &Path,
        directory: &Path,
        key: &[u8],
        create: bool,
    ) -> Result<Self, String> {
        let cipher = VerifiedCipher::load(library)?;
        Self::open_with(&cipher, directory, key, create)
    }

    pub(crate) fn open_with(
        cipher: &VerifiedCipher,
        directory: &Path,
        key: &[u8],
        create: bool,
    ) -> Result<Self, String> {
        let journal = Journal::open_with(cipher, directory, key, create)?;
        Self::from_journal(journal, OwnerClock::Fixture, None)
    }

    fn from_journal(
        journal: Journal,
        clock: OwnerClock,
        rehearsal: Option<Rehearsal>,
    ) -> Result<Self, String> {
        let workspace = WorkspaceId::parse(WORKSPACE).map_err(|err| err.code().to_string())?;
        let mut source = match journal.latest_source(&workspace)? {
            Some(id) => id,
            None => SourceId::parse(SOURCE).map_err(|err| err.code().to_string())?,
        };
        let stored = journal.approved_identity(&workspace, &source)?;
        let mut identity = stored
            .as_ref()
            .and_then(identity_from_approved)
            .unwrap_or_else(|| native(BUNDLE_DEFAULT));
        let mut authority = PolicyAuthority::new(clock);
        if let Some(rehearsal) = &rehearsal {
            identity = rehearsal.config.target.identity();
            source = rehearsal.config.source()?;
            authority.restrict_session_deadline(rehearsal.config.seconds * 1_000_000_000);
        }
        if let Ok(policy) = journal.approved_policy() {
            let _ = authority.activate_policy(&policy);
        }
        let mut runtime = CaptureRuntime::with_sink(authority, journal);
        runtime.adapter_mut().set_resolved(identity.clone());
        Ok(Self {
            runtime,
            workspace,
            source,
            identity,
            requested: Requested::Paused,
            closed: false,
            rehearsal,
        })
    }

    pub fn snapshot(&self) -> OwnerSnapshot {
        OwnerSnapshot {
            enrollment: self.enrollment(),
            recording: self.recording(),
            journal: self.journal_availability(),
        }
    }

    pub fn enroll(&mut self, bundle_id: &str) -> Result<OwnerSnapshot, String> {
        self.require_open()?;
        if self.rehearsal.is_some() {
            return Err("rehearsal_target_fixed".into());
        }
        let identity = native(bundle_id);
        identity.validate().map_err(|err| err.code().to_string())?;
        let source = source_for_bundle(bundle_id)?;
        let policy = grant_policy(bundle_id);
        self.enroll_identity(source, identity, &policy)
    }

    fn enroll_identity(
        &mut self,
        source: SourceId,
        identity: SourceIdentity,
        policy: &str,
    ) -> Result<OwnerSnapshot, String> {
        self.require_open()?;
        self.check_deadline()?;
        let SourceIdentity::Native {
            bundle_id,
            process_instance_id,
            window_token,
        } = &identity
        else {
            return Err("invalid_identity".into());
        };
        self.runtime.sink_mut().persist_policy(policy)?;
        self.runtime
            .gate_mut()
            .activate_policy(policy)
            .map_err(|_| "policy_not_activatable")?;
        self.runtime.sink_mut().register_source(
            &self.workspace,
            &source,
            &json!({
                "source_id": source.as_str(),
                "kind": "native",
                "application": {
                    "bundle_id": bundle_id,
                    "process_instance_id": process_instance_id
                },
                "identity_method": "native_process_window",
                "source_token": window_token,
                "approved_label": null,
                "approved_locator": null
            }),
        )?;
        self.source = source;
        self.identity = identity;
        self.runtime
            .adapter_mut()
            .set_resolved(self.identity.clone());
        Ok(self.snapshot())
    }

    pub fn start(&mut self) -> Result<OwnerSnapshot, String> {
        self.require_open()?;
        self.check_deadline()?;
        self.requested = Requested::Running;
        self.runtime.gate_mut().set_permissions(Permissions {
            accessibility: true,
            screen_recording: false,
        });
        self.runtime.gate_mut().verify_session();
        self.runtime.resume().map_err(deny_code)?;
        Ok(self.snapshot())
    }

    pub fn pause(&mut self) -> Result<OwnerSnapshot, String> {
        self.require_open()?;
        self.request_pause();
        Ok(self.snapshot())
    }

    pub fn poll(&mut self) -> OwnerSnapshot {
        if !self.closed {
            let _ = self.runtime.poll_pause();
        }
        self.snapshot()
    }

    /// Independent stop: request pause and poll once. Pending/failed is an error.
    pub fn stop(&mut self) -> Result<OwnerSnapshot, String> {
        self.require_open()?;
        self.request_pause();
        let _ = self.runtime.poll_pause();
        let snap = self.snapshot();
        match snap.recording.confirmed {
            Confirmed::Paused => Ok(snap),
            Confirmed::Pausing => Err("pause_pending".into()),
            Confirmed::Failed { .. } => Err("pause_failed".into()),
            Confirmed::Running => Err("pause_not_applied".into()),
        }
    }

    pub fn close(&mut self) -> OwnerSnapshot {
        if !self.closed {
            self.request_pause();
            let _ = self.runtime.poll_pause();
            self.closed = true;
        }
        self.snapshot()
    }

    pub(crate) fn block_session(mut self) -> Result<(), String> {
        self.runtime.gate_mut().session_transition();
        // Consuming the controls closes the journal even if the barrier fails.
        if self.closed {
            return match self.recording().confirmed {
                Confirmed::Paused => Ok(()),
                Confirmed::Pausing | Confirmed::Running | Confirmed::Failed { .. } => {
                    Err("stop_not_confirmed".into())
                }
            };
        }
        self.stop().map(|_| ())
    }

    pub fn revoke(&mut self) -> Result<OwnerSnapshot, String> {
        self.require_open()?;
        if matches!(self.enrollment(), Enrollment::Absent) {
            return Err("not_enrolled".into());
        }
        if self.rehearsal.is_some() {
            self.stop()?;
        }
        let policy = empty_policy();
        self.runtime
            .gate_mut()
            .activate_policy(&policy)
            .map_err(|_| "policy_not_activatable")?;
        self.runtime.sink_mut().persist_policy(&policy)?;
        Ok(self.snapshot())
    }

    pub fn forget_enrolled_source(&mut self) -> Result<u64, String> {
        self.require_open()?;
        self.runtime.sink_mut().forget(&Forget::All, || Ok(()))
    }

    pub fn remove_enrolled_bundle(&mut self, bundle_id: &str) -> Result<OwnerSnapshot, String> {
        self.require_open()?;
        let source = source_for_bundle(bundle_id)?;
        self.runtime
            .sink_mut()
            .unregister_source(&self.workspace, &source)?;
        Ok(self.snapshot())
    }

    #[cfg(test)]
    pub(crate) fn source_registered(&self, bundle_id: &str) -> Result<bool, String> {
        let source = source_for_bundle(bundle_id)?;
        self.runtime
            .sink()
            .source_registered(&self.workspace, &source)
    }

    pub(crate) fn directory(&self) -> &Path {
        self.runtime.sink().directory()
    }

    #[cfg(test)]
    pub(crate) fn inject_storage_fault(&mut self, point: &'static str) {
        self.runtime.sink_mut().inject_storage_fault(point);
    }

    pub fn capture_text(&mut self, text: &str) -> Result<(), String> {
        self.require_open()?;
        if self.rehearsal.is_some() {
            return Err("rehearsal_marker_disabled".into());
        }
        if text.is_empty() || text.len() > 512 {
            return Err("capture_text_invalid".into());
        }
        self.runtime
            .adapter_mut()
            .set_resolved(self.identity.clone());
        self.runtime.adapter_mut().set_payload(approved_text(text));
        match self
            .runtime
            .capture(&self.source, &self.identity, Want::Text)
        {
            CaptureOutcome::Submitted(_) => Ok(()),
            CaptureOutcome::Accepted(id) => match self.runtime.complete_accepted(&id) {
                CaptureOutcome::Submitted(_) | CaptureOutcome::Accepted(_) => Ok(()),
                CaptureOutcome::Denied(reason) => Err(deny_code(reason)),
                CaptureOutcome::Held => Err("adapter_held".into()),
                CaptureOutcome::Gap(reason) => Err(gap_code(reason)),
                CaptureOutcome::WriteFailed(id) => self.discard_write_failed(id),
            },
            CaptureOutcome::Denied(reason) => Err(deny_code(reason)),
            CaptureOutcome::Held => Err("adapter_held".into()),
            CaptureOutcome::Gap(reason) => Err(gap_code(reason)),
            CaptureOutcome::WriteFailed(id) => self.discard_write_failed(id),
        }
    }

    pub fn inspect(&self) -> Result<Vec<RetainedText>, String> {
        self.read_records(|journal| journal.timeline(&self.workspace, 10))
    }

    pub fn search(&self, query: &str) -> Result<Vec<RetainedText>, String> {
        self.read_records(|journal| journal.search(&self.workspace, query, 10))
    }

    pub fn exercise(library: &Path, directory: &Path) -> Result<Value, String> {
        let cipher = VerifiedCipher::load(library)?;
        Self::exercise_with(&cipher, directory)
    }

    pub(crate) fn exercise_with(
        cipher: &VerifiedCipher,
        directory: &Path,
    ) -> Result<Value, String> {
        let mut key = Zeroizing::new([0u8; 32]);
        File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(key.as_mut_slice()))
            .map_err(|_| "os_randomness_unavailable")?;
        let mut session = Self::open_with(cipher, directory, key.as_ref(), true)?;
        let cleanup = FixtureDirectory(session.runtime.sink().directory().to_path_buf());
        let opened = session.snapshot();
        session.enroll(BUNDLE_DEFAULT)?;
        session.start()?;
        session.capture_text(CANARY)?;
        let searched = session.search(CANARY)?;
        let from_journal = searched.len() == 1
            && searched[0].text == CANARY
            && searched[0].bundle_id == BUNDLE_DEFAULT
            && searched[0].source_id == SOURCE
            && !searched[0].wall_start_utc.is_empty()
            && searched[0].wall_end_utc >= searched[0].wall_start_utc;
        drop(searched);
        let pausing = session.pause()?;
        let pause_unconfirmed = pausing.recording.confirmed == Confirmed::Pausing
            && pausing.recording.requested == Requested::Paused
            && session.capture_text("after-pause-request").is_err();
        let paused = session.poll();
        let pause_confirmed = paused.recording.confirmed == Confirmed::Paused;
        session.start()?;
        session.capture_text(CANARY)?;
        let CaptureOutcome::Accepted(in_flight) =
            session
                .runtime
                .capture(&session.source, &session.identity, Want::Text)
        else {
            return Err("fixture_not_accepted".into());
        };
        session.revoke()?;
        let revoke_in_flight = matches!(
            session.runtime.complete_accepted(&in_flight),
            CaptureOutcome::Gap(_)
        );
        let grant_off = matches!(
            session.snapshot().enrollment,
            Enrollment::Present {
                grant_active: false,
                ..
            }
        );
        session.enroll(BUNDLE_DEFAULT)?;
        session.start()?;
        session.capture_text("keep-after-forget")?;
        let forgotten = session.forget_enrolled_source()?;
        let search_cleared = session.search(CANARY)?.is_empty();
        let enrollment_remains =
            matches!(session.snapshot().enrollment, Enrollment::Present { .. });
        session.enroll(BUNDLE_DEFAULT)?;
        session.start()?;
        session.capture_text(CANARY)?;
        let stopped = session.stop()?;
        let stop_confirmed = stopped.recording.confirmed == Confirmed::Paused
            && stopped.recording.session == SessionLife::Open
            && session.capture_text("after-stop").is_err();
        session.start()?;
        session.capture_text(CANARY)?;
        let closed = session.close();
        let close_confirmed = closed.recording.confirmed == Confirmed::Paused
            && closed.recording.session == SessionLife::Closed
            && session.start().is_err();
        drop(session);
        let mut restored = Self::open_with(cipher, &cleanup.0, key.as_ref(), false)?;
        let restart_paused = restored.snapshot().recording.confirmed == Confirmed::Paused
            && restored.capture_text(CANARY).is_err();
        restored.start()?;
        let recapture_after_restart = restored.capture_text("restored").is_ok();
        drop(restored);
        drop(key);
        fs::remove_dir_all(&cleanup.0).map_err(|_| "fixture_cleanup_failed")?;
        drop(cleanup);
        if !(matches!(opened.enrollment, Enrollment::Absent)
            && matches!(opened.recording.confirmed, Confirmed::Paused)
            && matches!(
                opened.journal,
                JournalAvailability::Available {
                    observations: 0,
                    ..
                }
            )
            && from_journal
            && pause_unconfirmed
            && pause_confirmed
            && revoke_in_flight
            && grant_off
            && forgotten >= 1
            && search_cleared
            && enrollment_remains
            && stop_confirmed
            && close_confirmed
            && restart_paused
            && recapture_after_restart)
        {
            return Err("owner_controls_oracle_failed".into());
        }
        Ok(json!({
            "milestone": "M1.3",
            "kind": "owner_controls",
            "status": "OWNER_CONTROLS_PASS",
            "enrollment_separate_from_recording": true,
            "journal_separate_from_recording": true,
            "requested_pause_not_confirmed": true,
            "confirmed_pause": true,
            "inspect_from_journal": true,
            "revoke_clears_grant": true,
            "revoke_in_flight": true,
            "forget_clears_search": true,
            "enrollment_remains_after_forget": true,
            "independent_stop": true,
            "close_stops_recorder": true,
            "restart_paused": true,
            "recapture_after_restart": true,
            "fixture_removed": true,
            "run_class": "fake_acquisition",
            "acquisition_type": "fake",
            "content_type": "synthetic",
            "capture_enabled": false,
            "live_ax": false,
            "live_screencapture": false,
            "release_approved": false,
            "ui": false
        }))
    }

    fn discard_write_failed(&mut self, id: SubmissionId) -> Result<(), String> {
        self.runtime.discard_retry(&id);
        Err("storage_blocked".into())
    }

    fn request_pause(&mut self) {
        self.requested = Requested::Paused;
        let _ = self.runtime.begin_pause();
    }

    fn require_open(&self) -> Result<(), String> {
        if self.closed {
            Err("session_closed".into())
        } else {
            Ok(())
        }
    }

    fn enrollment(&self) -> Enrollment {
        let Ok(Some(approved)) = self
            .runtime
            .sink()
            .approved_identity(&self.workspace, &self.source)
        else {
            return Enrollment::Absent;
        };
        let bundle_id = approved["application"]["bundle_id"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        let grant_active = self
            .runtime
            .sink()
            .approved_policy()
            .ok()
            .is_some_and(|policy| match &self.rehearsal {
                Some(rehearsal) => {
                    rehearsal.config.granted(&policy)
                        && identity_from_approved(&approved).as_ref() == Some(&self.identity)
                }
                None => grant_covers(&policy, &bundle_id),
            });
        Enrollment::Present {
            source_id: self.source.as_str().into(),
            bundle_id,
            grant_active,
        }
    }

    fn recording(&self) -> Recording {
        let poll = self.runtime.pause_view();
        let epoch = match poll {
            PausePoll::Idle => None,
            PausePoll::Pending { epoch }
            | PausePoll::Acknowledged { epoch }
            | PausePoll::Failed { epoch, .. } => Some(epoch.get()),
        };
        Recording {
            requested: self.requested,
            confirmed: confirmed(self.requested, poll),
            epoch,
            session: if self.closed {
                SessionLife::Closed
            } else {
                SessionLife::Open
            },
        }
    }

    fn journal_availability(&self) -> JournalAvailability {
        match self.runtime.sink().inspect(&self.workspace) {
            Ok(report) => JournalAvailability::Available {
                observations: report.observations,
                oldest_evidence_utc: report.oldest_evidence_utc,
                cleanup_pending: report.cleanup_pending,
            },
            Err(reason) => JournalAvailability::Unavailable { reason },
        }
    }

    fn read_records(
        &self,
        load: impl Fn(&Journal) -> Result<Vec<crate::journal::Record>, String>,
    ) -> Result<Vec<RetainedText>, String> {
        let records = load(self.runtime.sink())?;
        let mut out = Vec::new();
        for record in records {
            if record.text_availability != "retained" {
                continue;
            }
            let Some(text) = record.text.as_deref() else {
                continue;
            };
            let source = &record.envelope["source"];
            out.push(RetainedText {
                source_id: source["source_id"].as_str().unwrap_or("").into(),
                bundle_id: source["application"]["bundle_id"]
                    .as_str()
                    .unwrap_or("")
                    .into(),
                wall_start_utc: record.envelope["time"]["wall_start"]
                    .as_str()
                    .unwrap_or("")
                    .into(),
                wall_end_utc: record.envelope["time"]["wall_end"]
                    .as_str()
                    .unwrap_or("")
                    .into(),
                text: text.into(),
            });
        }
        Ok(out)
    }
}

impl Drop for OwnerControls {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

fn confirmed(requested: Requested, poll: PausePoll) -> Confirmed {
    match (requested, poll) {
        (Requested::Running, PausePoll::Idle) => Confirmed::Running,
        (Requested::Running, PausePoll::Pending { .. }) => Confirmed::Pausing,
        (Requested::Running, PausePoll::Acknowledged { .. }) => Confirmed::Paused,
        (Requested::Paused, PausePoll::Idle) => Confirmed::Running,
        (Requested::Paused, PausePoll::Pending { .. }) => Confirmed::Pausing,
        (Requested::Paused, PausePoll::Acknowledged { .. }) => Confirmed::Paused,
        (_, PausePoll::Failed { reason, .. }) => Confirmed::Failed { reason },
    }
}

fn source_for_bundle(bundle_id: &str) -> Result<SourceId, String> {
    if bundle_id == BUNDLE_DEFAULT {
        return SourceId::parse(SOURCE).map_err(|err| err.code().to_string());
    }
    let digest = Sha256::digest(bundle_id.as_bytes());
    SourceId::parse(&format!(
        "00000000-0000-4000-8000-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5]
    ))
    .map_err(|err| err.code().to_string())
}

fn native(bundle_id: &str) -> SourceIdentity {
    SourceIdentity::Native {
        bundle_id: bundle_id.into(),
        process_instance_id: "p1".into(),
        window_token: "w1".into(),
    }
}

fn identity_from_approved(value: &Value) -> Option<SourceIdentity> {
    Some(SourceIdentity::Native {
        bundle_id: value["application"]["bundle_id"].as_str()?.into(),
        process_instance_id: value["application"]["process_instance_id"].as_str()?.into(),
        window_token: value["source_token"].as_str()?.into(),
    })
}

fn grant_covers(policy: &str, bundle_id: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(policy) else {
        return false;
    };
    value["capture_enabled"] == true
        && value["grants"].as_array().is_some_and(|grants| {
            grants
                .iter()
                .any(|grant| grant["selector"]["bundle_id"] == bundle_id && grant["text"] == true)
        })
}

fn grant_policy(bundle_id: &str) -> String {
    json!({
        "schema_version": 1,
        "capture_enabled": true,
        "grants": [{
            "id": "owner-enrolled-text",
            "workspace_id": WORKSPACE,
            "selector": {"kind": "native_app", "bundle_id": bundle_id},
            "text": true
        }],
        "denies": []
    })
    .to_string()
}

fn empty_policy() -> String {
    json!({
        "schema_version": 1,
        "capture_enabled": true,
        "grants": [],
        "denies": []
    })
    .to_string()
}

fn deny_code(reason: DenyReason) -> String {
    serde_json::to_value(reason)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "denied".into())
}

fn gap_code(reason: crate::policy::ids::GapReason) -> String {
    serde_json::to_value(reason)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "gap".into())
}

struct FixtureDirectory(PathBuf);
impl Drop for FixtureDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory(tag: &str) -> PathBuf {
        fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("fatfish-bra63-{tag}-{}", std::process::id()))
    }

    fn key() -> Zeroizing<[u8; 32]> {
        let mut key = Zeroizing::new([0u8; 32]);
        File::open("/dev/urandom")
            .unwrap()
            .read_exact(key.as_mut_slice())
            .unwrap();
        key
    }

    fn session(tag: &str) -> (OwnerControls, FixtureDirectory, Zeroizing<[u8; 32]>) {
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let directory = directory(tag);
        let _ = fs::remove_dir_all(&directory);
        let key = key();
        let session = OwnerControls::open_with(&cipher, &directory, key.as_ref(), true).unwrap();
        let cleanup = FixtureDirectory(session.runtime.sink().directory().to_path_buf());
        (session, cleanup, key)
    }

    #[test]
    fn snapshot_keeps_enrollment_recording_and_journal_separate() {
        let (session, cleanup, _) = session("fields");
        let snap = session.snapshot();
        assert!(matches!(snap.enrollment, Enrollment::Absent));
        assert_eq!(snap.recording.requested, Requested::Paused);
        assert_eq!(snap.recording.confirmed, Confirmed::Paused);
        assert!(matches!(
            snap.journal,
            JournalAvailability::Available {
                observations: 0,
                ..
            }
        ));
        let value = serde_json::to_value(&snap).unwrap();
        assert!(value.get("enrollment").is_some());
        assert!(value.get("recording").is_some());
        assert!(value.get("journal").is_some());
        assert_eq!(value.as_object().unwrap().len(), 3);
        drop(session);
        drop(cleanup);
    }

    #[test]
    fn pause_stays_requested_until_poll_acks() {
        let (mut session, cleanup, _) = session("pausing");
        session.enroll(BUNDLE_DEFAULT).unwrap();
        session.start().unwrap();
        session.capture_text(CANARY).unwrap();
        let pausing = session.pause().unwrap();
        assert_eq!(pausing.recording.requested, Requested::Paused);
        assert_eq!(pausing.recording.confirmed, Confirmed::Pausing);
        assert!(matches!(
            pausing.journal,
            JournalAvailability::Available {
                observations: 1,
                ..
            }
        ));
        assert!(session.capture_text("nope").is_err());
        let paused = session.poll();
        assert_eq!(paused.recording.confirmed, Confirmed::Paused);
        drop(session);
        drop(cleanup);
    }

    #[test]
    fn failed_pause_mapping_is_not_paused() {
        assert_eq!(
            confirmed(
                Requested::Paused,
                PausePoll::Failed {
                    epoch: crate::policy::epoch::PolicyEpoch::ZERO,
                    reason: PauseFailure::SinkFailed,
                }
            ),
            Confirmed::Failed {
                reason: PauseFailure::SinkFailed
            }
        );
        assert_ne!(
            confirmed(
                Requested::Paused,
                PausePoll::Failed {
                    epoch: crate::policy::epoch::PolicyEpoch::ZERO,
                    reason: PauseFailure::NotQuiesced,
                }
            ),
            Confirmed::Paused
        );
    }

    #[test]
    fn inspect_reads_journal_source_and_timing() {
        let (mut session, cleanup, _) = session("inspect");
        session.enroll(BUNDLE_DEFAULT).unwrap();
        session.start().unwrap();
        session.capture_text(CANARY).unwrap();
        let rows = session.inspect().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text, CANARY);
        assert_eq!(rows[0].bundle_id, BUNDLE_DEFAULT);
        assert_eq!(rows[0].source_id, SOURCE);
        assert!(!rows[0].wall_start_utc.is_empty());
        assert!(rows[0].wall_end_utc >= rows[0].wall_start_utc);
        assert!(session.search("absent-token-zzz").unwrap().is_empty());
        drop(session);
        drop(cleanup);
    }

    #[test]
    fn stop_and_close_each_stop_the_recorder() {
        let (mut session, cleanup, _) = session("stop");
        session.enroll(BUNDLE_DEFAULT).unwrap();
        session.start().unwrap();
        session.capture_text(CANARY).unwrap();
        let stopped = session.stop().unwrap();
        assert_eq!(stopped.recording.confirmed, Confirmed::Paused);
        assert_eq!(stopped.recording.session, SessionLife::Open);
        assert!(session.capture_text("after-stop").is_err());
        session.start().unwrap();
        session.capture_text(CANARY).unwrap();
        let closed = session.close();
        assert_eq!(closed.recording.confirmed, Confirmed::Paused);
        assert_eq!(closed.recording.session, SessionLife::Closed);
        assert_eq!(session.start().unwrap_err(), "session_closed");
        drop(session);
        drop(cleanup);
    }

    #[test]
    fn close_on_drop_leaves_reopen_paused() {
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let directory = directory("drop");
        let _ = fs::remove_dir_all(&directory);
        let key = key();
        let cleanup = {
            let mut session =
                OwnerControls::open_with(&cipher, &directory, key.as_ref(), true).unwrap();
            let cleanup = FixtureDirectory(session.runtime.sink().directory().to_path_buf());
            session.enroll(BUNDLE_DEFAULT).unwrap();
            session.start().unwrap();
            session.capture_text(CANARY).unwrap();
            cleanup
        };
        let mut restored =
            OwnerControls::open_with(&cipher, &cleanup.0, key.as_ref(), false).unwrap();
        assert_eq!(restored.snapshot().recording.confirmed, Confirmed::Paused);
        assert!(restored.capture_text(CANARY).is_err());
        drop(restored);
        drop(cleanup);
    }

    #[test]
    fn revoke_and_forget_leave_enrollment_and_journal_distinct() {
        let (mut session, cleanup, _) = session("forget");
        session.enroll(BUNDLE_DEFAULT).unwrap();
        session.start().unwrap();
        session.capture_text(CANARY).unwrap();
        session.revoke().unwrap();
        match session.snapshot().enrollment {
            Enrollment::Present {
                grant_active: false,
                ..
            } => {}
            other => panic!("{other:?}"),
        }
        assert!(session.capture_text(CANARY).is_err());
        assert_eq!(session.forget_enrolled_source().unwrap(), 1);
        assert!(session.search(CANARY).unwrap().is_empty());
        assert!(matches!(
            session.snapshot().enrollment,
            Enrollment::Present { .. }
        ));
        assert!(matches!(
            session.snapshot().journal,
            JournalAvailability::Available {
                observations: 0,
                ..
            }
        ));
        drop(session);
        drop(cleanup);
    }

    #[test]
    fn revoke_persist_fail_does_not_leave_capture_admitted() {
        let (mut session, cleanup, _) = session("revoke-persist");
        session.enroll(BUNDLE_DEFAULT).unwrap();
        session.start().unwrap();
        session.capture_text(CANARY).unwrap();
        session.runtime.sink_mut().inject_storage_fault("persist");
        assert_eq!(session.revoke().unwrap_err(), "injected_storage_fault");
        assert_eq!(session.capture_text(CANARY).unwrap_err(), "no_grant");
        drop(session);
        drop(cleanup);
    }

    #[test]
    fn enroll_uses_distinct_source_ids() {
        let (mut session, cleanup, _) = session("sources");
        session.enroll(BUNDLE_DEFAULT).unwrap();
        session.start().unwrap();
        session.capture_text(CANARY).unwrap();
        session.enroll("com.other.app").unwrap();
        session.start().unwrap();
        session.capture_text("other-canary").unwrap();
        match session.snapshot().enrollment {
            Enrollment::Present {
                source_id,
                bundle_id,
                ..
            } => {
                assert_eq!(bundle_id, "com.other.app");
                assert_ne!(source_id, SOURCE);
            }
            Enrollment::Absent => panic!("expected present"),
        }
        assert_eq!(session.search(CANARY).unwrap().len(), 1);
        assert_eq!(session.search("other-canary").unwrap().len(), 1);
        assert_eq!(session.forget_enrolled_source().unwrap(), 2);
        assert!(session.search(CANARY).unwrap().is_empty());
        assert!(session.search("other-canary").unwrap().is_empty());
        assert!(matches!(
            session.snapshot().enrollment,
            Enrollment::Present { .. }
        ));
        drop(session);
        drop(cleanup);
    }

    #[test]
    fn forget_enrolled_source_clears_all_sources_and_keeps_enrollment() {
        let (mut session, cleanup, _) = session("forget-all-sources");
        session.enroll(BUNDLE_DEFAULT).unwrap();
        session.start().unwrap();
        session.capture_text(CANARY).unwrap();
        session.enroll("com.other.app").unwrap();
        session.start().unwrap();
        session.capture_text("other-canary").unwrap();
        match session.snapshot().enrollment {
            Enrollment::Present {
                grant_active: true,
                bundle_id,
                ..
            } => assert_eq!(bundle_id, "com.other.app"),
            other => panic!("{other:?}"),
        }
        assert_eq!(session.forget_enrolled_source().unwrap(), 2);
        assert!(session.search(CANARY).unwrap().is_empty());
        assert!(session.search("other-canary").unwrap().is_empty());
        assert!(session.inspect().unwrap().is_empty());
        match session.snapshot().enrollment {
            Enrollment::Present {
                grant_active: true,
                bundle_id,
                ..
            } => assert_eq!(bundle_id, "com.other.app"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            session.snapshot().journal,
            JournalAvailability::Available {
                observations: 0,
                ..
            }
        ));
        drop(session);
        drop(cleanup);
    }

    #[test]
    fn forget_enrolled_source_delete_failure_leaves_captures() {
        let (mut session, cleanup, _) = session("forget-delete-fail");
        session.enroll(BUNDLE_DEFAULT).unwrap();
        session.start().unwrap();
        session.capture_text(CANARY).unwrap();
        session.enroll("com.other.app").unwrap();
        session.start().unwrap();
        session.capture_text("other-canary").unwrap();
        session.inject_storage_fault("delete");
        assert_eq!(
            session.forget_enrolled_source().unwrap_err(),
            "injected_storage_fault"
        );
        assert_eq!(session.search(CANARY).unwrap().len(), 1);
        assert_eq!(session.search("other-canary").unwrap().len(), 1);
        match session.snapshot().enrollment {
            Enrollment::Present {
                grant_active: true, ..
            } => {}
            other => panic!("{other:?}"),
        }
        drop(session);
        drop(cleanup);
    }

    #[test]
    fn write_failed_discards_retry_slot() {
        let (mut session, cleanup, _) = session("write-fail");
        session.enroll(BUNDLE_DEFAULT).unwrap();
        session.start().unwrap();
        for _ in 0..crate::runtime::MAX_TRACKED_SUBMISSIONS {
            session
                .runtime
                .sink_mut()
                .inject_storage_fault("before_commit");
            assert_eq!(session.capture_text(CANARY).unwrap_err(), "storage_blocked");
        }
        session.capture_text(CANARY).unwrap();
        drop(session);
        drop(cleanup);
    }

    #[test]
    fn session_block_revokes_pending_work_and_releases_writer() {
        let (mut session, cleanup, key) = session("session-block-pending");
        session.enroll(BUNDLE_DEFAULT).unwrap();
        session.start().unwrap();
        session.capture_text("committedbeforeblock").unwrap();
        session
            .runtime
            .adapter_mut()
            .set_payload(approved_text("pendingatblock"));
        assert!(matches!(
            session
                .runtime
                .capture(&session.source, &session.identity, Want::Text),
            CaptureOutcome::Accepted(_)
        ));
        session.block_session().unwrap();

        let cipher = VerifiedCipher::test_fixture().unwrap();
        let reopened = OwnerControls::open_with(&cipher, &cleanup.0, key.as_ref(), false).unwrap();
        assert_eq!(reopened.snapshot().recording.confirmed, Confirmed::Paused);
        assert!(reopened.search("pendingatblock").unwrap().is_empty());
        assert_eq!(reopened.search("committedbeforeblock").unwrap().len(), 1);
        drop(reopened);
        drop(cleanup);
    }

    #[test]
    fn failed_session_barrier_still_releases_writer_and_reopens_paused() {
        let (mut session, cleanup, key) = session("session-block-failure");
        session.enroll(BUNDLE_DEFAULT).unwrap();
        session.start().unwrap();
        session.capture_text(CANARY).unwrap();
        session.runtime.sink_mut().inject_storage_fault("pause");
        assert_eq!(session.block_session(), Err("pause_failed".into()));

        let cipher = VerifiedCipher::test_fixture().unwrap();
        let mut reopened =
            OwnerControls::open_with(&cipher, &cleanup.0, key.as_ref(), false).unwrap();
        assert_eq!(reopened.snapshot().recording.confirmed, Confirmed::Paused);
        assert!(reopened.capture_text("afterfailedbarrier").is_err());
        assert_eq!(reopened.search(CANARY).unwrap().len(), 1);
        drop(reopened);
        drop(cleanup);
    }

    #[test]
    fn owner_controls_exercise_passes() {
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let directory = directory("exercise");
        let _ = fs::remove_dir_all(&directory);
        let report = OwnerControls::exercise_with(&cipher, &directory).unwrap();
        assert_eq!(report["status"], "OWNER_CONTROLS_PASS");
        assert_eq!(report["ui"], false);
        assert_eq!(report["run_class"], "fake_acquisition");
        assert_eq!(report["acquisition_type"], "fake");
        assert_eq!(report["content_type"], "synthetic");
        assert_eq!(report["live_ax"], false);
        assert_eq!(report["live_screencapture"], false);
        assert_eq!(report["capture_enabled"], false);
        assert_eq!(report["release_approved"], false);
        assert!(!directory.exists());
        crate::Report::emit(report);
    }

    #[test]
    fn remove_enrolled_bundle_keeps_other_sources_and_journal() {
        let (mut session, cleanup, _) = session("remove-one-enroll");
        session.enroll(BUNDLE_DEFAULT).unwrap();
        session.start().unwrap();
        session.capture_text(CANARY).unwrap();
        session.enroll("com.other.app").unwrap();
        session.start().unwrap();
        session.capture_text("other-canary").unwrap();
        session.remove_enrolled_bundle(BUNDLE_DEFAULT).unwrap();
        assert!(!session.source_registered(BUNDLE_DEFAULT).unwrap());
        assert!(session.source_registered("com.other.app").unwrap());
        assert_eq!(session.search(CANARY).unwrap().len(), 1);
        assert_eq!(session.search("other-canary").unwrap().len(), 1);
        match session.snapshot().enrollment {
            Enrollment::Present {
                grant_active: true,
                bundle_id,
                ..
            } => assert_eq!(bundle_id, "com.other.app"),
            other => panic!("{other:?}"),
        }
        drop(session);
        drop(cleanup);
    }

    #[test]
    fn missing_library_does_not_create_the_journal_directory() {
        let directory =
            std::env::temp_dir().join(format!("fatfish-bra63-missing-{}", std::process::id()));
        assert!(!directory.exists());
        assert!(
            OwnerControls::exercise(Path::new("/fatfish/nonexistent/library.dylib"), &directory)
                .is_err()
        );
        assert!(!directory.exists());
    }
}
