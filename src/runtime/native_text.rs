//! Synthetic native-text lifecycle: live policy, fake adapter, encrypted journal.
//! No AX, ScreenCapture, or enrolled-app E2E.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::journal::{Forget, Journal};
use crate::policy::admission::{DenyReason, ImageCaptureMode, Want};
use crate::policy::authority::{Permissions, PolicyAuthority};
use crate::policy::clock::ManualClock;
use crate::policy::identity::SourceIdentity;
use crate::policy::ids::{GapReason, SourceId, WorkspaceId};
use crate::runtime::adapter::approved_text;
use crate::runtime::{CaptureOutcome, CaptureRuntime, PausePoll};
use crate::storage::VerifiedCipher;

const BUNDLE: &str = "com.fixture.notes";
const CANARY: &str = "m13notescanary";
const SOURCE: &str = "00000000-0000-4000-8000-000000000049";

pub struct SyntheticNativeText;

impl SyntheticNativeText {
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
        let mut session = Session::open(cipher, directory, key.as_ref())?;
        let cleanup = FixtureDirectory(session.directory.clone());
        let notes = session.notes.clone();
        session.expect_denied(&notes, Want::Text, DenyReason::Paused)?;
        session.runtime.gate_mut().verify_session();
        session
            .runtime
            .resume()
            .map_err(|_| "fixture_resume_failed")?;
        session
            .runtime
            .gate_mut()
            .activate_policy(&Self::disabled_policy())
            .map_err(|_| "fixture_policy")?;
        session.expect_denied(&notes, Want::Text, DenyReason::CaptureDisabled)?;
        session
            .runtime
            .gate_mut()
            .activate_policy(&Self::grant_policy())
            .map_err(|_| "fixture_policy")?;
        session.runtime.gate_mut().set_permissions(Permissions {
            accessibility: false,
            screen_recording: false,
        });
        session.expect_denied(&notes, Want::Text, DenyReason::PermissionMissing)?;
        session.runtime.gate_mut().set_permissions(Permissions {
            accessibility: true,
            screen_recording: true,
        });
        session.expect_denied_source(
            &SourceId::parse("00000000-0000-4000-8000-00000000004a")
                .map_err(|_| "fixture_identity")?,
            &Session::native("com.google.Chrome"),
            Want::Text,
            DenyReason::AdapterRouting,
        )?;
        session.expect_denied_source(
            &SourceId::parse("00000000-0000-4000-8000-00000000004b")
                .map_err(|_| "fixture_identity")?,
            &Session::native("com.apple.Terminal"),
            Want::Text,
            DenyReason::HardExcluded,
        )?;
        session.expect_denied_source(
            &SourceId::parse("00000000-0000-4000-8000-00000000004c")
                .map_err(|_| "fixture_identity")?,
            &Session::native("com.fixture.unknown"),
            Want::Text,
            DenyReason::NoGrant,
        )?;
        session.expect_denied(
            &notes,
            Want::Image(ImageCaptureMode::AutomaticNative),
            DenyReason::ModalityNotGranted,
        )?;
        session
            .runtime
            .gate_mut()
            .activate_policy(&Self::deny_policy())
            .map_err(|_| "fixture_policy")?;
        session.expect_denied(&notes, Want::Text, DenyReason::ExplicitDeny)?;
        session
            .runtime
            .gate_mut()
            .activate_policy(&Self::grant_policy())
            .map_err(|_| "fixture_policy")?;
        session
            .runtime
            .adapter_mut()
            .set_resolved(Session::other_window());
        session.expect_denied(&notes, Want::Text, DenyReason::SourceChanged)?;
        session
            .runtime
            .adapter_mut()
            .set_resolved(session.notes.clone());
        if session.runtime.adapter().acquire_count() != 0 {
            return Err("denied_capture_acquired".into());
        }
        let CaptureOutcome::Accepted(id) =
            session
                .runtime
                .capture(&session.source, &session.notes, Want::Text)
        else {
            return Err("fixture_not_accepted".into());
        };
        let accepted_not_visible = session
            .runtime
            .sink()
            .inspect(&session.workspace)?
            .observations
            == 0;
        if !matches!(
            session.runtime.complete_accepted(&id),
            CaptureOutcome::Submitted(_)
        ) {
            return Err("fixture_not_committed".into());
        }
        let records = session
            .runtime
            .sink()
            .search(&session.workspace, CANARY, 10)?;
        let searched = records.len() == 1
            && records[0]
                .text
                .as_deref()
                .is_some_and(|text| text.as_str() == CANARY);
        drop(records);
        let CaptureOutcome::Accepted(id) =
            session
                .runtime
                .capture(&session.source, &session.notes, Want::Text)
        else {
            return Err("fixture_not_accepted".into());
        };
        session
            .runtime
            .gate_mut()
            .activate_policy(&Self::empty_policy())
            .map_err(|_| "fixture_policy")?;
        let revoked = matches!(
            session.runtime.complete_accepted(&id),
            CaptureOutcome::Gap(GapReason::PolicyExcluded)
        );
        session
            .runtime
            .gate_mut()
            .activate_policy(&Self::grant_policy())
            .map_err(|_| "fixture_policy")?;
        let CaptureOutcome::Accepted(id) =
            session
                .runtime
                .capture(&session.source, &session.notes, Want::Text)
        else {
            return Err("fixture_not_accepted".into());
        };
        session.runtime.begin_pause();
        let paused = matches!(session.runtime.poll_pause(), PausePoll::Acknowledged { .. });
        let pause_revoked = matches!(
            session.runtime.complete_accepted(&id),
            CaptureOutcome::Gap(GapReason::Paused)
        );
        let observations = session
            .runtime
            .sink()
            .inspect(&session.workspace)?
            .observations;
        let workspace = session.workspace.clone();
        drop(session);
        let mut journal = Journal::open_with(cipher, &cleanup.0, key.as_ref(), false)?;
        let restart_paused = journal.is_paused();
        let affected = journal.preview_forget(&Forget::All)?;
        journal.forget(&Forget::All, || Ok(()))?;
        let deleted = journal.search(&workspace, CANARY, 10)?.is_empty();
        drop(journal);
        drop(key);
        fs::remove_dir_all(&cleanup.0).map_err(|_| "fixture_cleanup_failed")?;
        drop(cleanup);
        if !(accepted_not_visible
            && searched
            && revoked
            && paused
            && pause_revoked
            && restart_paused
            && deleted
            && observations == 1
            && affected == 1)
        {
            return Err("native_text_oracle_failed".into());
        }
        Ok(json!({
            "milestone": "M1.3",
            "kind": "synthetic_native_text",
            "status": "SYNTHETIC_NATIVE_TEXT_PASS",
            "policy_authority": "live",
            "adapter": "synthetic",
            "writer": "encrypted_journal",
            "enrolled_commit": true,
            "keyword_search": true,
            "accepted_not_visible": true,
            "denials": {
                "paused": true,
                "capture_disabled": true,
                "permission_missing": true,
                "adapter_routing": true,
                "hard_excluded": true,
                "no_grant": true,
                "modality_not_granted": true,
                "explicit_deny": true,
                "source_changed": true,
                "acquire_count": 0
            },
            "revoked_in_flight": true,
            "pause_revoked_accepted": true,
            "restart_paused": true,
            "committed_observations": observations,
            "forget_affected": affected,
            "deleted_search_absent": true,
            "fixture_removed": true,
            "capture_enabled": false,
            "native_gates": "NOT_ESTABLISHED",
            "live_ax": false,
            "live_screencapture": false,
            "enrolled_app_e2e": "NOT_STARTED",
            "release_approved": false
        }))
    }

    fn grant_policy() -> String {
        Self::policy(true, true, false)
    }

    fn empty_policy() -> String {
        Self::policy(true, false, false)
    }

    fn deny_policy() -> String {
        Self::policy(true, true, true)
    }

    fn disabled_policy() -> String {
        Self::policy(false, false, false)
    }

    fn policy(capture_enabled: bool, grant: bool, deny: bool) -> String {
        json!({
            "schema_version": 1,
            "capture_enabled": capture_enabled,
            "grants": if grant {
                json!([{
                    "id": "fixture-notes-text",
                    "workspace_id": "personal",
                    "selector": {"kind": "native_app", "bundle_id": BUNDLE},
                    "text": true
                }])
            } else {
                json!([])
            },
            "denies": if deny {
                json!([{"kind": "native_app", "bundle_id": BUNDLE}])
            } else {
                json!([])
            }
        })
        .to_string()
    }
}

struct Session {
    runtime: CaptureRuntime<Journal, PolicyAuthority<ManualClock>>,
    source: SourceId,
    notes: SourceIdentity,
    workspace: WorkspaceId,
    directory: PathBuf,
}

impl Session {
    fn open(cipher: &VerifiedCipher, directory: &Path, key: &[u8]) -> Result<Self, String> {
        let mut journal = Journal::open_with(cipher, directory, key, true)?;
        let workspace = WorkspaceId::parse("personal").map_err(|_| "fixture_identity")?;
        let source = SourceId::parse(SOURCE).map_err(|_| "fixture_identity")?;
        let notes = Self::native(BUNDLE);
        journal.register_source(
            &workspace,
            &source,
            &json!({
                "source_id": source.as_str(),
                "kind": "native",
                "application": {"bundle_id": BUNDLE, "process_instance_id": "p1"},
                "identity_method": "native_process_window",
                "source_token": "w1",
                "approved_label": null,
                "approved_locator": null
            }),
        )?;
        let mut authority = PolicyAuthority::new(ManualClock::new(0));
        authority
            .activate_policy(&SyntheticNativeText::grant_policy())
            .map_err(|_| "fixture_policy")?;
        authority.set_permissions(Permissions {
            accessibility: true,
            screen_recording: false,
        });
        let mut runtime = CaptureRuntime::with_sink(authority, journal);
        runtime.adapter_mut().set_resolved(notes.clone());
        runtime.adapter_mut().set_payload(approved_text(CANARY));
        Ok(Self {
            directory: runtime.sink().directory().to_path_buf(),
            runtime,
            source,
            notes,
            workspace,
        })
    }

    fn native(bundle: &str) -> SourceIdentity {
        SourceIdentity::Native {
            bundle_id: bundle.into(),
            process_instance_id: "p1".into(),
            window_token: "w1".into(),
        }
    }

    fn other_window() -> SourceIdentity {
        SourceIdentity::Native {
            bundle_id: BUNDLE.into(),
            process_instance_id: "p1".into(),
            window_token: "w2".into(),
        }
    }

    fn expect_denied(
        &mut self,
        identity: &SourceIdentity,
        want: Want,
        reason: DenyReason,
    ) -> Result<(), String> {
        self.expect_denied_source(&self.source.clone(), identity, want, reason)
    }

    fn expect_denied_source(
        &mut self,
        source: &SourceId,
        identity: &SourceIdentity,
        want: Want,
        reason: DenyReason,
    ) -> Result<(), String> {
        let before = self.runtime.adapter().acquire_count();
        match self.runtime.capture(source, identity, want) {
            CaptureOutcome::Denied(actual) if actual == reason => {
                if self.runtime.adapter().acquire_count() == before {
                    Ok(())
                } else {
                    Err("denied_capture_acquired".into())
                }
            }
            other => Err(format!("fixture_deny_mismatch:{other:?}")),
        }
    }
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
    use crate::policy::epoch::SourceEpoch;
    use crate::runtime::sink::TestSink;

    fn source() -> SourceId {
        SourceId::parse(SOURCE).unwrap()
    }

    #[test]
    fn live_authority_without_policy_never_acquires() {
        let identity = Session::native(BUNDLE);
        let mut runtime =
            CaptureRuntime::with_sink(PolicyAuthority::new(ManualClock::new(0)), TestSink::new());
        runtime.adapter_mut().set_resolved(identity.clone());
        assert!(matches!(
            runtime.capture(&source(), &identity, Want::Text),
            CaptureOutcome::Denied(DenyReason::Paused)
        ));
        runtime.gate_mut().verify_session();
        runtime.resume().unwrap();
        assert!(matches!(
            runtime.capture(&source(), &identity, Want::Text),
            CaptureOutcome::Denied(DenyReason::NoActivePolicy)
        ));
        assert_eq!(runtime.adapter().acquire_count(), 0);
        assert!(runtime.sink().is_empty());
    }

    #[test]
    fn disabled_policy_never_acquires() {
        let identity = Session::native(BUNDLE);
        let mut authority = PolicyAuthority::new(ManualClock::new(0));
        authority
            .activate_policy(&SyntheticNativeText::disabled_policy())
            .unwrap();
        let mut runtime = CaptureRuntime::with_sink(authority, TestSink::new());
        runtime.adapter_mut().set_resolved(identity.clone());
        runtime.gate_mut().verify_session();
        runtime.resume().unwrap();
        assert!(matches!(
            runtime.capture(&source(), &identity, Want::Text),
            CaptureOutcome::Denied(DenyReason::CaptureDisabled)
        ));
        assert_eq!(runtime.adapter().acquire_count(), 0);
    }

    fn ready_live(
        identity: &SourceIdentity,
    ) -> CaptureRuntime<TestSink, PolicyAuthority<ManualClock>> {
        let mut authority = PolicyAuthority::new(ManualClock::new(0));
        authority
            .activate_policy(&SyntheticNativeText::grant_policy())
            .unwrap();
        authority.set_permissions(Permissions {
            accessibility: true,
            screen_recording: false,
        });
        authority.verify_session();
        authority.resume().unwrap();
        let mut runtime = CaptureRuntime::with_sink(authority, TestSink::new());
        runtime.adapter_mut().set_resolved(identity.clone());
        runtime.adapter_mut().set_payload(approved_text(CANARY));
        runtime
    }

    #[test]
    fn live_runtime_honors_initial_authority_pause() {
        let identity = Session::native(BUNDLE);
        let mut runtime =
            CaptureRuntime::with_sink(PolicyAuthority::new(ManualClock::new(0)), TestSink::new());
        runtime.adapter_mut().set_resolved(identity.clone());
        assert_eq!(
            runtime.sink().paused_flag(),
            Some(runtime.gate().policy_epoch())
        );
        assert_eq!(runtime.resume(), Err(DenyReason::SessionUnverified));
        assert!(matches!(
            runtime.capture(&source(), &identity, Want::Text),
            CaptureOutcome::Denied(DenyReason::Paused)
        ));
        runtime.gate_mut().verify_session();
        runtime.resume().unwrap();
        assert!(matches!(
            runtime.capture(&source(), &identity, Want::Text),
            CaptureOutcome::Denied(DenyReason::NoActivePolicy)
        ));
    }

    #[test]
    fn live_pause_requires_fresh_session_before_resume() {
        let identity = Session::native(BUNDLE);
        let mut runtime = ready_live(&identity);
        runtime.begin_pause();
        assert!(matches!(
            runtime.poll_pause(),
            PausePoll::Acknowledged { .. }
        ));
        assert!(!runtime.gate().session_verified());
        assert_eq!(runtime.resume(), Err(DenyReason::SessionUnverified));
        runtime.gate_mut().verify_session();
        runtime.resume().unwrap();
        assert!(matches!(
            runtime.capture(&source(), &identity, Want::Text),
            CaptureOutcome::Submitted(_)
        ));
    }

    #[test]
    fn live_resume_advances_enrolled_source_epochs() {
        let identity = Session::native(BUNDLE);
        let mut runtime = ready_live(&identity);
        assert!(matches!(
            runtime.capture(&source(), &identity, Want::Text),
            CaptureOutcome::Submitted(_)
        ));
        let before = runtime.gate().source_epoch(&source()).unwrap();
        runtime.begin_pause();
        assert!(matches!(
            runtime.poll_pause(),
            PausePoll::Acknowledged { .. }
        ));
        runtime.gate_mut().verify_session();
        runtime.resume().unwrap();
        let after = before.next().unwrap();
        assert_eq!(runtime.gate().source_epoch(&source()).unwrap(), after);
        assert_ne!(after, SourceEpoch::ZERO);
        assert!(matches!(
            runtime.capture(&source(), &identity, Want::Text),
            CaptureOutcome::Submitted(_)
        ));
        assert_eq!(runtime.sink().count(), 2);
    }

    #[test]
    fn granted_native_text_commits_through_live_authority() {
        let identity = Session::native(BUNDLE);
        let mut runtime = ready_live(&identity);
        assert!(matches!(
            runtime.capture(&source(), &identity, Want::Text),
            CaptureOutcome::Submitted(_)
        ));
        assert_eq!(runtime.sink().count(), 1);
        assert_eq!(runtime.adapter().acquire_count(), 1);
    }

    #[test]
    fn synthetic_native_text_lifecycle_commits_searches_pauses_and_forgets() {
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let directory = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("fatfish-m13-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        let report = SyntheticNativeText::exercise_with(&cipher, &directory).unwrap();
        assert_eq!(report["status"], "SYNTHETIC_NATIVE_TEXT_PASS");
        assert_eq!(report["enrolled_app_e2e"], "NOT_STARTED");
        assert!(!directory.exists());
        crate::Report::emit(report);
    }
}
