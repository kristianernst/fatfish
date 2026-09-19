//! One enrolled native app through live policy, fake adapter, encrypted journal.
//! Durable enrollment is `register_source` plus `approved_policy_json`.
//! No AX, ScreenCapture, adapter registry, or second writer.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::journal::{Forget, Journal};
use crate::policy::admission::{DenyReason, Want};
use crate::policy::authority::{Permissions, PolicyAuthority};
use crate::policy::clock::ManualClock;
use crate::policy::document::CompiledPolicy;
use crate::policy::identity::SourceIdentity;
use crate::policy::ids::{GapReason, SourceId, WorkspaceId};
use crate::runtime::adapter::approved_text;
use crate::runtime::{CaptureOutcome, CaptureRuntime, PausePoll};
use crate::storage::VerifiedCipher;

const BUNDLE: &str = "com.fixture.notes";
const CANARY: &str = "m13enrolledcanary";
const SOURCE: &str = "00000000-0000-4000-8000-000000000051";

pub struct EnrolledApp;

impl EnrolledApp {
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
        session.expect_denied(&session.notes.clone(), Want::Text, DenyReason::Paused)?;
        session.runtime.gate_mut().verify_session();
        session
            .runtime
            .resume()
            .map_err(|_| "fixture_resume_failed")?;
        session.expect_denied(
            &session.notes.clone(),
            Want::Text,
            DenyReason::NoActivePolicy,
        )?;
        session.enroll(&Self::grant_policy())?;
        session.expect_denied(
            &session.notes.clone(),
            Want::Text,
            DenyReason::PermissionMissing,
        )?;
        session.runtime.gate_mut().set_permissions(Permissions {
            accessibility: true,
            screen_recording: true,
        });
        session.expect_denied_source(
            &SourceId::parse("00000000-0000-4000-8000-000000000052")
                .map_err(|_| "fixture_identity")?,
            &Session::native("com.google.Chrome"),
            Want::Text,
            DenyReason::AdapterRouting,
        )?;
        session.expect_denied_source(
            &SourceId::parse("00000000-0000-4000-8000-000000000053")
                .map_err(|_| "fixture_identity")?,
            &Session::native("com.apple.Terminal"),
            Want::Text,
            DenyReason::HardExcluded,
        )?;
        session.expect_denied_source(
            &SourceId::parse("00000000-0000-4000-8000-000000000054")
                .map_err(|_| "fixture_identity")?,
            &Session::native("com.fixture.unknown"),
            Want::Text,
            DenyReason::NoGrant,
        )?;
        session.activate(&Self::deny_policy())?;
        session.expect_denied(&session.notes.clone(), Want::Text, DenyReason::ExplicitDeny)?;
        session.activate(&Self::grant_policy())?;
        session
            .runtime
            .adapter_mut()
            .set_resolved(Session::other_window());
        session.expect_denied(
            &session.notes.clone(),
            Want::Text,
            DenyReason::SourceChanged,
        )?;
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
        session.activate(&Self::empty_policy())?;
        let revoked = matches!(
            session.runtime.complete_accepted(&id),
            CaptureOutcome::Gap(GapReason::PolicyExcluded)
        );
        session.activate(&Self::grant_policy())?;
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
        let committed = session
            .runtime
            .sink()
            .inspect(&session.workspace)?
            .observations;
        let workspace = session.workspace.clone();
        let source = session.source.clone();
        drop(session);
        let mut session = Session::restore(cipher, &cleanup.0, key.as_ref())?;
        let restart_paused = session.runtime.sink().is_paused();
        let source_survived = session
            .runtime
            .sink()
            .source_registered(&workspace, &source)?;
        let policy_restored =
            CompiledPolicy::compile(&session.runtime.sink().approved_policy()?).is_ok();
        session.expect_denied(&session.notes.clone(), Want::Text, DenyReason::Paused)?;
        session.runtime.gate_mut().verify_session();
        session
            .runtime
            .resume()
            .map_err(|_| "fixture_restart_resume_failed")?;
        let CaptureOutcome::Accepted(id) =
            session
                .runtime
                .capture(&session.source, &session.notes, Want::Text)
        else {
            return Err("fixture_restart_not_accepted".into());
        };
        if !matches!(
            session.runtime.complete_accepted(&id),
            CaptureOutcome::Submitted(_)
        ) {
            return Err("fixture_restart_not_committed".into());
        }
        let recaptured = session.runtime.sink().search(&workspace, CANARY, 10)?.len() == 2;
        drop(session);
        let mut journal = Journal::open_with(cipher, &cleanup.0, key.as_ref(), false)?;
        let affected = journal.preview_forget(&Forget::Source {
            workspace: workspace.clone(),
            source: source.clone(),
        })?;
        journal.forget(
            &Forget::Source {
                workspace: workspace.clone(),
                source: source.clone(),
            },
            || Ok(()),
        )?;
        let deleted = journal.search(&workspace, CANARY, 10)?.is_empty();
        let enrollment_remains = journal.source_registered(&workspace, &source)?;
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
            && source_survived
            && policy_restored
            && recaptured
            && deleted
            && enrollment_remains
            && committed == 1
            && affected == 2)
        {
            return Err("enrolled_app_oracle_failed".into());
        }
        Ok(json!({
            "milestone": "M1.3",
            "kind": "enrolled_app_e2e",
            "status": "ENROLLED_APP_E2E_PASS",
            "policy_authority": "live",
            "adapter": "synthetic",
            "writer": "encrypted_journal",
            "enrolled_bundle": BUNDLE,
            "policy_persisted": true,
            "source_survived_restart": true,
            "restart_paused": true,
            "restart_recapture": true,
            "keyword_search": true,
            "accepted_not_visible": true,
            "denials": {
                "paused": true,
                "no_active_policy": true,
                "permission_missing": true,
                "adapter_routing": true,
                "hard_excluded": true,
                "no_grant": true,
                "explicit_deny": true,
                "source_changed": true,
                "acquire_count": 0
            },
            "revoked_in_flight": true,
            "pause_revoked_accepted": true,
            "committed_before_restart": committed,
            "forget_affected": affected,
            "deleted_search_absent": true,
            "enrollment_remains_after_forget": true,
            "fixture_removed": true,
            "run_class": "fake_acquisition",
            "acquisition_type": "fake",
            "content_type": "synthetic",
            "capture_enabled": false,
            "native_gates": "NOT_ESTABLISHED",
            "physical_lock_sleep_logout_reboot": "NOT_RUN",
            "live_ax": false,
            "live_screencapture": false,
            "enrolled_app_e2e": "PASS",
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

    fn policy(capture_enabled: bool, grant: bool, deny: bool) -> String {
        json!({
            "schema_version": 1,
            "capture_enabled": capture_enabled,
            "grants": if grant {
                json!([{
                    "id": "enrolled-notes-text",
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
        let journal = Journal::open_with(cipher, directory, key, true)?;
        Self::from_journal(journal, PolicyAuthority::new(ManualClock::new(0)))
    }

    fn restore(cipher: &VerifiedCipher, directory: &Path, key: &[u8]) -> Result<Self, String> {
        let journal = Journal::open_with(cipher, directory, key, false)?;
        let mut authority = PolicyAuthority::new(ManualClock::new(0));
        if let Ok(json) = journal.approved_policy() {
            let _ = authority.activate_policy(&json);
        }
        authority.set_permissions(Permissions {
            accessibility: true,
            screen_recording: true,
        });
        Self::from_journal(journal, authority)
    }

    fn from_journal(
        journal: Journal,
        authority: PolicyAuthority<ManualClock>,
    ) -> Result<Self, String> {
        let workspace = WorkspaceId::parse("personal").map_err(|_| "fixture_identity")?;
        let source = SourceId::parse(SOURCE).map_err(|_| "fixture_identity")?;
        let notes = Self::native(BUNDLE);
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

    fn enroll(&mut self, policy: &str) -> Result<(), String> {
        self.runtime.sink_mut().register_source(
            &self.workspace,
            &self.source,
            &json!({
                "source_id": self.source.as_str(),
                "kind": "native",
                "application": {"bundle_id": BUNDLE, "process_instance_id": "p1"},
                "identity_method": "native_process_window",
                "source_token": "w1",
                "approved_label": null,
                "approved_locator": null
            }),
        )?;
        self.activate(policy)
    }

    fn activate(&mut self, policy: &str) -> Result<(), String> {
        self.runtime.sink_mut().persist_policy(policy)?;
        self.runtime
            .gate_mut()
            .activate_policy(policy)
            .map_err(|_| "fixture_policy")?;
        Ok(())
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

    fn directory() -> PathBuf {
        let mut nonce = [0u8; 8];
        File::open("/dev/urandom")
            .unwrap()
            .read_exact(&mut nonce)
            .unwrap();
        fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "fatfish-m13-enrolled-e2e-{}-{:x}",
                std::process::id(),
                u64::from_le_bytes(nonce)
            ))
    }

    #[test]
    fn enrolled_app_lifecycle_persists_through_restart_then_forgets() {
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let directory = directory();
        let _ = fs::remove_dir_all(&directory);
        let report = EnrolledApp::exercise_with(&cipher, &directory).unwrap();
        assert_eq!(report["status"], "ENROLLED_APP_E2E_PASS");
        assert_eq!(report["enrolled_app_e2e"], "PASS");
        assert_eq!(report["run_class"], "fake_acquisition");
        assert_eq!(report["acquisition_type"], "fake");
        assert_eq!(report["content_type"], "synthetic");
        assert_eq!(report["physical_lock_sleep_logout_reboot"], "NOT_RUN");
        assert_eq!(report["live_ax"], false);
        assert_eq!(report["live_screencapture"], false);
        assert_eq!(report["capture_enabled"], false);
        assert!(!directory.exists());
        crate::Report::emit(report);
    }

    #[test]
    fn restart_without_persisted_grant_stays_default_deny() {
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let directory = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "fatfish-m13-enrolled-nopersist-{}",
                std::process::id()
            ));
        let _ = fs::remove_dir_all(&directory);
        let mut key = Zeroizing::new([0u8; 32]);
        File::open("/dev/urandom")
            .unwrap()
            .read_exact(key.as_mut_slice())
            .unwrap();
        let cleanup = FixtureDirectory(directory.clone());
        let mut session = Session::open(&cipher, &directory, key.as_ref()).unwrap();
        session.runtime.gate_mut().verify_session();
        session.runtime.resume().unwrap();
        session
            .runtime
            .sink_mut()
            .register_source(
                &session.workspace,
                &session.source,
                &json!({
                    "source_id": session.source.as_str(),
                    "kind": "native",
                    "application": {"bundle_id": BUNDLE, "process_instance_id": "p1"},
                    "identity_method": "native_process_window",
                    "source_token": "w1",
                    "approved_label": null,
                    "approved_locator": null
                }),
            )
            .unwrap();
        session
            .runtime
            .gate_mut()
            .activate_policy(&EnrolledApp::grant_policy())
            .unwrap();
        session.runtime.gate_mut().set_permissions(Permissions {
            accessibility: true,
            screen_recording: true,
        });
        assert!(matches!(
            session
                .runtime
                .capture(&session.source, &session.notes, Want::Text),
            CaptureOutcome::Accepted(_) | CaptureOutcome::Submitted(_)
        ));
        drop(session);
        let mut session = Session::restore(&cipher, &cleanup.0, key.as_ref()).unwrap();
        session.runtime.gate_mut().verify_session();
        session.runtime.resume().unwrap();
        assert!(matches!(
            session
                .runtime
                .capture(&session.source, &session.notes, Want::Text),
            CaptureOutcome::Denied(DenyReason::NoActivePolicy)
        ));
        assert_eq!(session.runtime.adapter().acquire_count(), 0);
        drop(session);
        drop(key);
        drop(cleanup);
        assert!(!directory.exists());
    }

    #[test]
    fn missing_library_does_not_create_the_journal_directory() {
        let directory = std::env::temp_dir().join(format!(
            "fatfish-m13-enrolled-missing-{}",
            std::process::id()
        ));
        assert!(!directory.exists());
        assert!(
            EnrolledApp::exercise(Path::new("/fatfish/nonexistent/library.dylib"), &directory)
                .is_err()
        );
        assert!(!directory.exists());
    }
}
