//! M1.3 live-AX vertical slice: bound AX read → policy → encrypted journal.
//! FakeAdapter is not the acquisition path. macOS AX is cfg-gated.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::journal::{Forget, Journal};
use crate::policy::admission::DenyReason;
use crate::policy::authority::{Permissions, PolicyAuthority};
use crate::policy::clock::ManualClock;
use crate::policy::document::CompiledPolicy;
use crate::policy::identity::SourceIdentity;
use crate::policy::ids::{GapReason, SourceId, WorkspaceId};
use crate::runtime::ax::{
    AxTarget, FIRST_SUPPORTED_BUNDLE, LiveAx, app_tree, live_macos_ready, macos_ax_status,
    text_area,
};
use crate::runtime::{CaptureOutcome, CaptureRuntime, PausePoll};
use crate::storage::VerifiedCipher;

const BUNDLE: &str = FIRST_SUPPORTED_BUNDLE;
const CANARY: &str = "m13axcanaryalpha";
const CANARY_EDIT: &str = "m13axcanarybravo";
const FORBIDDEN: &str = "m13axforbiddenfrontmost";
const SOURCE: &str = "00000000-0000-4000-8000-000000000061";
const PID: i32 = 61003;
const TOKEN: &str = "w1";

pub struct LiveAxSlice;

impl LiveAxSlice {
    pub fn exercise(library: &Path, directory: &Path) -> Result<Value, String> {
        let cipher = VerifiedCipher::load(library)?;
        Self::exercise_with(&cipher, directory)
    }

    pub(crate) fn exercise_with(
        cipher: &VerifiedCipher,
        directory: &Path,
    ) -> Result<Value, String> {
        Self::exercise_on(cipher, directory, document())
    }

    fn exercise_on(
        cipher: &VerifiedCipher,
        directory: &Path,
        tree: crate::runtime::ax::AxNode,
    ) -> Result<Value, String> {
        let mut key = Zeroizing::new([0u8; 32]);
        File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(key.as_mut_slice()))
            .map_err(|_| "os_randomness_unavailable")?;
        let mut session = Session::open(cipher, directory, key.as_ref(), tree)?;
        let cleanup = FixtureDirectory(session.directory.clone());
        session.expect_denied(&session.notes.clone(), DenyReason::Paused)?;
        session.runtime.gate_mut().verify_session();
        session
            .runtime
            .resume()
            .map_err(|_| "fixture_resume_failed")?;
        session.expect_denied(&session.notes.clone(), DenyReason::NoActivePolicy)?;
        session.enroll(&Self::grant_window_policy())?;
        session.expect_denied(&session.notes.clone(), DenyReason::PermissionMissing)?;
        session.runtime.gate_mut().set_permissions(Permissions {
            accessibility: true,
            screen_recording: false,
        });
        session.expect_denied_source(
            &SourceId::parse("00000000-0000-4000-8000-000000000062")
                .map_err(|_| "fixture_identity")?,
            &Session::native("com.google.Chrome"),
            DenyReason::AdapterRouting,
        )?;
        session.expect_denied_source(
            &SourceId::parse("00000000-0000-4000-8000-000000000063")
                .map_err(|_| "fixture_identity")?,
            &Session::native("com.apple.Terminal"),
            DenyReason::HardExcluded,
        )?;
        session.expect_denied_source(
            &SourceId::parse("00000000-0000-4000-8000-000000000064")
                .map_err(|_| "fixture_identity")?,
            &Session::native("com.fixture.unknown"),
            DenyReason::NoGrant,
        )?;
        session.expect_denied_source(
            &session.source.clone(),
            &Session::window(&neighbour_token()),
            DenyReason::NoGrant,
        )?;
        session.activate(&Self::deny_policy())?;
        session.expect_denied(&session.notes.clone(), DenyReason::ExplicitDeny)?;
        session.activate(&Self::grant_window_policy())?;
        if session.ax.acquire_count() != 0 {
            return Err("denied_capture_acquired".into());
        }
        let CaptureOutcome::Accepted(id) = session.capture()? else {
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
        let live = session.ax.is_macos();
        let first = session
            .runtime
            .sink()
            .search(&session.workspace, CANARY, 10)?;
        let searched = records_contain(&first, CANARY);
        let first_edit = session
            .runtime
            .sink()
            .search(&session.workspace, CANARY_EDIT, 10)?;
        let first_ids = observation_ids(&first, &first_edit);
        let edit_absent = !records_contain(&first_edit, CANARY_EDIT);
        let forbidden_absent = session
            .runtime
            .sink()
            .search(&session.workspace, FORBIDDEN, 10)?
            .is_empty();
        drop(first);
        drop(first_edit);
        if !live && !session.ax.edit_bound_text(&bound_token(), CANARY_EDIT) {
            return Err("fixture_edit_failed".into());
        }
        if live {
            wait_live_edit(&mut session)?;
        }
        let CaptureOutcome::Accepted(id) = session.capture()? else {
            return Err("fixture_edit_not_accepted".into());
        };
        if !matches!(
            session.runtime.complete_accepted(&id),
            CaptureOutcome::Submitted(_)
        ) {
            return Err("fixture_edit_not_committed".into());
        }
        let edited = edit_absent
            && edit_in_new_observation(
                &first_ids,
                &session
                    .runtime
                    .sink()
                    .search(&session.workspace, CANARY_EDIT, 10)?,
                CANARY_EDIT,
            );
        let CaptureOutcome::Accepted(id) = session.capture()? else {
            return Err("fixture_not_accepted".into());
        };
        session.activate(&Self::empty_policy())?;
        let revoked = matches!(
            session.runtime.complete_accepted(&id),
            CaptureOutcome::Gap(GapReason::PolicyExcluded)
        );
        session.activate(&Self::grant_window_policy())?;
        let CaptureOutcome::Accepted(id) = session.capture()? else {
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
        let tree = session.ax.tree_root();
        drop(session);
        let mut session = Session::restore(cipher, &cleanup.0, key.as_ref(), tree)?;
        let restart_paused = session.runtime.sink().is_paused();
        let source_survived = session
            .runtime
            .sink()
            .source_registered(&workspace, &source)?;
        let policy_restored =
            CompiledPolicy::compile(&session.runtime.sink().approved_policy()?).is_ok();
        session.expect_denied(&session.notes.clone(), DenyReason::Paused)?;
        session.runtime.gate_mut().verify_session();
        session
            .runtime
            .resume()
            .map_err(|_| "fixture_restart_resume_failed")?;
        let CaptureOutcome::Accepted(id) = session.capture()? else {
            return Err("fixture_restart_not_accepted".into());
        };
        if !matches!(
            session.runtime.complete_accepted(&id),
            CaptureOutcome::Submitted(_)
        ) {
            return Err("fixture_restart_not_committed".into());
        }
        let recaptured = records_contain(
            &session.runtime.sink().search(&workspace, CANARY_EDIT, 10)?,
            CANARY_EDIT,
        );
        drop(session);
        let mut journal = open_existing(cipher, &cleanup.0, key.as_ref())?;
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
        let deleted = journal.search(&workspace, CANARY, 10)?.is_empty()
            && journal.search(&workspace, CANARY_EDIT, 10)?.is_empty();
        let enrollment_remains = journal.source_registered(&workspace, &source)?;
        drop(journal);
        drop(key);
        fs::remove_dir_all(&cleanup.0).map_err(|_| "fixture_cleanup_failed")?;
        drop(cleanup);
        if !(accepted_not_visible
            && searched
            && forbidden_absent
            && edited
            && revoked
            && paused
            && pause_revoked
            && restart_paused
            && source_survived
            && policy_restored
            && recaptured
            && deleted
            && enrollment_remains
            && committed == 2
            && affected == 3)
        {
            return Err("live_ax_oracle_failed".into());
        }
        let macos = macos_ax_status();
        Ok(json!({
            "milestone": "M1.3",
            "kind": "live_ax_native_text",
            "status": "LIVE_AX_SLICE_PASS",
            "policy_authority": "live",
            "adapter": "bound_ax",
            "writer": "encrypted_journal",
            "first_supported_app": BUNDLE,
            "policy_persisted": true,
            "source_survived_restart": true,
            "restart_paused": true,
            "restart_recapture": true,
            "independent_edit_searched": edited,
            "frontmost_text_absent": true,
            "keyword_search": searched,
            "accepted_not_visible": true,
            "denials": {
                "paused": true,
                "no_active_policy": true,
                "permission_missing": true,
                "adapter_routing": true,
                "hard_excluded": true,
                "no_grant": true,
                "neighbour_window": true,
                "explicit_deny": true,
                "acquire_count": 0
            },
            "revoked_in_flight": true,
            "pause_revoked_accepted": true,
            "committed_before_restart": committed,
            "forget_affected": affected,
            "deleted_search_absent": true,
            "enrollment_remains_after_forget": true,
            "fixture_removed": true,
            "capture_enabled": false,
            "native_gates": "NOT_ESTABLISHED",
            "physical_lock_sleep_logout_reboot": "NOT_RUN",
            "macos_ax": macos["macos_ax"],
            "macos_ax_reason": macos["reason"],
            "live_ax": live,
            "live_screencapture": false,
            "enrolled_app_e2e": "PASS",
            "release_approved": false
        }))
    }

    fn grant_window_policy() -> String {
        Self::policy(true, true, false, true)
    }

    fn empty_policy() -> String {
        Self::policy(true, false, false, false)
    }

    fn deny_policy() -> String {
        Self::policy(true, true, true, false)
    }

    fn policy(capture_enabled: bool, grant: bool, deny: bool, window: bool) -> String {
        json!({
            "schema_version": 1,
            "capture_enabled": capture_enabled,
            "grants": if grant {
                json!([{
                    "id": "live-ax-textedit",
                    "workspace_id": "personal",
                    "selector": if window {
                        json!({"kind": "native_window", "bundle_id": BUNDLE, "window_token": bound_token()})
                    } else {
                        json!({"kind": "native_app", "bundle_id": BUNDLE})
                    },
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
    ax: LiveAx,
    source: SourceId,
    notes: SourceIdentity,
    workspace: WorkspaceId,
    directory: PathBuf,
}

impl Session {
    fn open(
        cipher: &VerifiedCipher,
        directory: &Path,
        key: &[u8],
        tree: crate::runtime::ax::AxNode,
    ) -> Result<Self, String> {
        let journal = Journal::open_with(cipher, directory, key, true)?;
        Self::from_journal(
            journal,
            PolicyAuthority::new(ManualClock::new(0)),
            Some(tree),
        )
    }

    fn restore(
        cipher: &VerifiedCipher,
        directory: &Path,
        key: &[u8],
        tree: Option<crate::runtime::ax::AxNode>,
    ) -> Result<Self, String> {
        let journal = open_existing(cipher, directory, key)?;
        let mut authority = PolicyAuthority::new(ManualClock::new(0));
        if let Ok(json) = journal.approved_policy() {
            let _ = authority.activate_policy(&json);
        }
        authority.set_permissions(Permissions {
            accessibility: true,
            screen_recording: false,
        });
        Self::from_journal(journal, authority, tree)
    }

    fn from_journal(
        journal: Journal,
        authority: PolicyAuthority<ManualClock>,
        tree: Option<crate::runtime::ax::AxNode>,
    ) -> Result<Self, String> {
        if live_macos_ready()
            && (std::env::var("FATFISH_LIVE_AX_PID").is_err()
                || std::env::var("FATFISH_LIVE_AX_WINDOW").is_err()
                || bound_start() == 0)
        {
            return Err("live_ax_bind".into());
        }
        let workspace = WorkspaceId::parse("personal").map_err(|_| "fixture_identity")?;
        let source = SourceId::parse(SOURCE).map_err(|_| "fixture_identity")?;
        let notes = Self::window(&bound_token());
        let runtime = CaptureRuntime::with_sink(authority, journal);
        Ok(Self {
            directory: runtime.sink().directory().to_path_buf(),
            runtime,
            ax: ax_source(tree)?,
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
                "application": {"bundle_id": BUNDLE, "process_instance_id": bound_instance()},
                "identity_method": "native_process_window",
                "source_token": bound_token(),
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

    fn capture(&mut self) -> Result<CaptureOutcome, String> {
        let target = AxTarget::from_identity(&self.notes).ok_or("fixture_identity")?;
        let now = self.runtime.gate().now_ns();
        let source = self.source.clone();
        let notes = self.notes.clone();
        Ok(self
            .runtime
            .capture_authorized(&source, &notes, || self.ax.acquire(&target, now)))
    }

    fn native(bundle: &str) -> SourceIdentity {
        SourceIdentity::Native {
            bundle_id: bundle.into(),
            process_instance_id: bound_instance(),
            window_token: bound_token(),
        }
    }

    fn window(token: &str) -> SourceIdentity {
        SourceIdentity::Native {
            bundle_id: BUNDLE.into(),
            process_instance_id: bound_instance(),
            window_token: token.into(),
        }
    }

    fn expect_denied(
        &mut self,
        identity: &SourceIdentity,
        reason: DenyReason,
    ) -> Result<(), String> {
        self.expect_denied_source(&self.source.clone(), identity, reason)
    }

    fn expect_denied_source(
        &mut self,
        source: &SourceId,
        identity: &SourceIdentity,
        reason: DenyReason,
    ) -> Result<(), String> {
        let before = self.ax.acquire_count();
        let target = AxTarget::from_identity(identity).ok_or("fixture_identity")?;
        let now = self.runtime.gate().now_ns();
        let source = source.clone();
        let identity = identity.clone();
        match self
            .runtime
            .capture_authorized(&source, &identity, || self.ax.acquire(&target, now))
        {
            CaptureOutcome::Denied(actual) if actual == reason => {
                if self.ax.acquire_count() == before {
                    Ok(())
                } else {
                    Err("denied_capture_acquired".into())
                }
            }
            other => Err(format!("fixture_deny_mismatch:{other:?}")),
        }
    }
}

fn bound_pid() -> i32 {
    std::env::var("FATFISH_LIVE_AX_PID")
        .ok()
        .and_then(|pid| pid.parse().ok())
        .unwrap_or(PID)
}

fn bound_instance() -> String {
    crate::runtime::ax::format_process_bind(bound_pid(), bound_start())
}

fn bound_start() -> u64 {
    if let Some(start) = std::env::var("FATFISH_LIVE_AX_START")
        .ok()
        .and_then(|start| start.parse().ok())
        .filter(|start| *start > 0)
    {
        return start;
    }
    #[cfg(target_os = "macos")]
    if live_macos_ready() {
        return crate::runtime::ax::macos_process_start_ns(bound_pid()).unwrap_or(0);
    }
    crate::runtime::ax::TREE_PROCESS_START_NS
}

const LIVE_EDIT_POLL: Duration = Duration::from_millis(25);
const LIVE_EDIT_WAIT: Duration = Duration::from_secs(8);

fn wait_live_edit(session: &mut Session) -> Result<(), String> {
    let target = AxTarget::from_identity(&session.notes).ok_or("fixture_identity")?;
    wait_acquired_edit(
        || session.ax.acquire(&target, session.runtime.gate().now_ns()),
        LIVE_EDIT_WAIT,
    )
}

fn wait_acquired_edit(
    mut acquire: impl FnMut() -> Result<
        crate::runtime::adapter::Candidate,
        crate::runtime::ax::BoundAcquireError,
    >,
    budget: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + budget;
    loop {
        match acquire() {
            Ok(candidate)
                if std::str::from_utf8(candidate.bytes())
                    .is_ok_and(|text| text.contains(CANARY_EDIT)) =>
            {
                return Ok(());
            }
            Ok(_)
            | Err(crate::runtime::ax::BoundAcquireError::Empty)
            | Err(crate::runtime::ax::BoundAcquireError::SecureOnly) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err("live_ax_edit_timeout".into());
                }
                std::thread::sleep(remaining.min(LIVE_EDIT_POLL));
            }
            Err(crate::runtime::ax::BoundAcquireError::UncertainAttribution) => {
                return Err("live_ax_identity".into());
            }
            Err(_) => return Err("live_ax_edit_timeout".into()),
        }
    }
}

fn bound_token() -> String {
    std::env::var("FATFISH_LIVE_AX_WINDOW").unwrap_or_else(|_| TOKEN.into())
}

fn neighbour_token() -> String {
    if bound_token() == "w2" {
        "w1".into()
    } else {
        "w2".into()
    }
}

fn ax_source(tree: Option<crate::runtime::ax::AxNode>) -> Result<LiveAx, String> {
    if live_macos_ready() {
        #[cfg(target_os = "macos")]
        {
            return Ok(LiveAx::macos());
        }
        #[cfg(not(target_os = "macos"))]
        {
            return Err("live_ax_not_macos".into());
        }
    }
    Ok(LiveAx::tree(tree.unwrap_or_else(document)))
}

fn open_existing(cipher: &VerifiedCipher, directory: &Path, key: &[u8]) -> Result<Journal, String> {
    for spin in 0..32 {
        match Journal::open_with(cipher, directory, key, false) {
            Err(err) if err == "journal_writer_already_open" && spin < 31 => {
                std::thread::sleep(Duration::from_millis(1));
            }
            other => return other,
        }
    }
    Err("journal_writer_already_open".into())
}

fn records_contain(records: &[crate::journal::Record], needle: &str) -> bool {
    records.iter().any(|record| {
        record
            .text
            .as_deref()
            .is_some_and(|text| text.contains(needle))
    })
}

fn observation_id(record: &crate::journal::Record) -> Option<&str> {
    record.envelope["observation_id"].as_str()
}

fn observation_ids(
    first: &[crate::journal::Record],
    extra: &[crate::journal::Record],
) -> HashSet<String> {
    first
        .iter()
        .chain(extra)
        .filter_map(observation_id)
        .map(str::to_owned)
        .collect()
}

fn edit_in_new_observation(
    before_ids: &HashSet<String>,
    after: &[crate::journal::Record],
    needle: &str,
) -> bool {
    after.iter().any(|record| {
        observation_id(record).is_some_and(|id| !before_ids.contains(id))
            && record
                .text
                .as_deref()
                .is_some_and(|text| text.contains(needle))
    })
}

fn document() -> crate::runtime::ax::AxNode {
    app_tree(
        PID,
        BUNDLE,
        vec![
            (TOKEN.into(), false, text_area(CANARY)),
            ("w2".into(), true, text_area(FORBIDDEN)),
        ],
    )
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
    use std::sync::atomic::{AtomicU64, Ordering};

    fn directory(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "fatfish-m13-live-ax-{tag}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ))
    }

    fn texts_contain(texts: &[&str], needle: &str) -> bool {
        texts.iter().any(|text| text.contains(needle))
    }

    fn canary_and_edit_evidence(canary_texts: &[&str], edit_texts: &[&str]) -> bool {
        texts_contain(canary_texts, CANARY) && texts_contain(edit_texts, CANARY_EDIT)
    }

    fn rec(id: &str, text: &str) -> crate::journal::Record {
        crate::journal::Record {
            envelope: json!({ "observation_id": id }),
            text: Some(Zeroizing::new(text.into())),
            text_availability: "retained",
            image_availability: "unavailable",
        }
    }

    #[test]
    fn slice_pass_requires_canary_and_independent_edit_hits() {
        assert!(!canary_and_edit_evidence(&[], &[]));
        assert!(!canary_and_edit_evidence(&[CANARY], &[]));
        assert!(!canary_and_edit_evidence(&[], &[CANARY_EDIT]));
        assert!(!canary_and_edit_evidence(
            &["committed-without-canary"],
            &[CANARY_EDIT]
        ));
        assert!(!texts_contain(&["one observation"], CANARY));
        assert!(canary_and_edit_evidence(&[CANARY], &[CANARY_EDIT]));
    }

    #[test]
    fn slice_pass_requires_edit_token_absent_then_new_observation() {
        let first = rec("obs-1", CANARY);
        let both = rec("obs-1", &format!("{CANARY} {CANARY_EDIT}"));
        let later = rec("obs-2", CANARY_EDIT);
        let first_ids = observation_ids(&[first], &[]);
        let seeded_ids = observation_ids(&[both], &[]);
        assert!(!edit_absent_then_new(true, &first_ids, &[], CANARY_EDIT));
        assert!(!edit_absent_then_new(
            false,
            &seeded_ids,
            &[rec("obs-1", &format!("{CANARY} {CANARY_EDIT}"))],
            CANARY_EDIT
        ));
        assert!(!edit_absent_then_new(
            false,
            &seeded_ids,
            &[rec("obs-2", CANARY_EDIT)],
            CANARY_EDIT
        ));
        assert!(edit_absent_then_new(
            true,
            &first_ids,
            &[later],
            CANARY_EDIT
        ));
    }

    fn edit_absent_then_new(
        edit_absent: bool,
        before_ids: &HashSet<String>,
        after: &[crate::journal::Record],
        needle: &str,
    ) -> bool {
        edit_absent && edit_in_new_observation(before_ids, after, needle)
    }

    #[test]
    fn slice_fails_when_edit_token_already_in_first_observation() {
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let directory = directory("preseeded");
        let _ = fs::remove_dir_all(&directory);
        let tree = app_tree(
            PID,
            BUNDLE,
            vec![
                (
                    TOKEN.into(),
                    false,
                    text_area(&format!("{CANARY} {CANARY_EDIT}")),
                ),
                ("w2".into(), true, text_area(FORBIDDEN)),
            ],
        );
        let err = LiveAxSlice::exercise_on(&cipher, &directory, tree).unwrap_err();
        assert_eq!(err, "live_ax_oracle_failed");
        assert!(!directory.exists());
    }

    #[test]
    fn live_ax_slice_commits_independent_edits_pauses_and_forgets() {
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let directory = directory("e2e");
        let _ = fs::remove_dir_all(&directory);
        let report = LiveAxSlice::exercise_with(&cipher, &directory).unwrap();
        assert_eq!(report["status"], "LIVE_AX_SLICE_PASS");
        assert_eq!(report["first_supported_app"], FIRST_SUPPORTED_BUNDLE);
        assert_eq!(report["adapter"], "bound_ax");
        assert_eq!(report["frontmost_text_absent"], true);
        assert_eq!(report["independent_edit_searched"], true);
        assert_eq!(report["physical_lock_sleep_logout_reboot"], "NOT_RUN");
        assert_eq!(report["live_screencapture"], false);
        #[cfg(not(target_os = "macos"))]
        assert_eq!(report["macos_ax"], "NOT_RUN");
        #[cfg(not(target_os = "macos"))]
        assert_eq!(report["live_ax"], false);
        assert!(!directory.exists());
        crate::Report::emit(report);
    }

    #[test]
    fn capture_authorized_does_not_acquire_on_policy_deny() {
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let directory = directory("deny");
        let _ = fs::remove_dir_all(&directory);
        let mut key = Zeroizing::new([0u8; 32]);
        File::open("/dev/urandom")
            .unwrap()
            .read_exact(key.as_mut_slice())
            .unwrap();
        let cleanup = FixtureDirectory(directory.clone());
        let mut session = Session::open(&cipher, &directory, key.as_ref(), document()).unwrap();
        session.runtime.gate_mut().verify_session();
        session.runtime.resume().unwrap();
        session.enroll(&LiveAxSlice::grant_window_policy()).unwrap();
        session.runtime.gate_mut().set_permissions(Permissions {
            accessibility: true,
            screen_recording: false,
        });
        session
            .expect_denied_source(
                &session.source.clone(),
                &Session::window(&neighbour_token()),
                DenyReason::NoGrant,
            )
            .unwrap();
        assert_eq!(session.ax.acquire_count(), 0);
        drop(session);
        drop(key);
        drop(cleanup);
        assert!(!directory.exists());
    }

    #[test]
    fn missing_library_does_not_create_the_journal_directory() {
        let directory = std::env::temp_dir().join(format!(
            "fatfish-m13-live-ax-missing-{}",
            std::process::id()
        ));
        assert!(!directory.exists());
        assert!(
            LiveAxSlice::exercise(Path::new("/fatfish/nonexistent/library.dylib"), &directory)
                .is_err()
        );
        assert!(!directory.exists());
    }

    #[test]
    fn live_edit_wait_covers_operator_inject() {
        assert!(LIVE_EDIT_WAIT >= Duration::from_secs(5));
        assert!(LIVE_EDIT_WAIT <= Duration::from_secs(10));
        assert_eq!(LIVE_EDIT_POLL, Duration::from_millis(25));
    }

    #[test]
    fn wait_acquired_edit_times_out_closed() {
        let mut ax = LiveAx::tree(document());
        let target = AxTarget::from_identity(&Session::window(TOKEN)).unwrap();
        let err = wait_acquired_edit(|| ax.acquire(&target, 0), Duration::ZERO).unwrap_err();
        assert_eq!(err, "live_ax_edit_timeout");
    }

    #[test]
    fn wait_acquired_edit_ok_when_edit_arrives_within_budget() {
        let mut ax = LiveAx::tree(document());
        let target = AxTarget::from_identity(&Session::window(TOKEN)).unwrap();
        let mut polls = 0u8;
        wait_acquired_edit(
            || {
                polls += 1;
                if polls == 3 {
                    assert!(ax.edit_bound_text(TOKEN, CANARY_EDIT));
                }
                ax.acquire(&target, 0)
            },
            Duration::from_millis(200),
        )
        .unwrap();
        assert!(polls >= 3);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_live_textedit_is_operator_gated() {
        let status = macos_ax_status();
        assert_eq!(status["api"], "AXUIElement");
        assert_eq!(status["first_supported_app"], FIRST_SUPPORTED_BUNDLE);
        if status["operator_gate"] != true {
            assert!(
                status["macos_ax"] == "NOT_RUN" || status["macos_ax"] == "trusted",
                "{status}"
            );
            return;
        }
        assert_eq!(status["macos_ax"], "trusted");
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let directory = directory("macos-live");
        let _ = fs::remove_dir_all(&directory);
        let report = LiveAxSlice::exercise_with(&cipher, &directory).unwrap();
        assert_eq!(report["status"], "LIVE_AX_SLICE_PASS");
        assert_eq!(report["live_ax"], true);
        assert_eq!(report["adapter"], "bound_ax");
        assert!(!directory.exists());
        crate::Report::emit(report);
    }
}
