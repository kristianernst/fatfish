//! Independent M1.3 call-ins. Public CaptureRuntime / LiveAx / Journal only.
//! Bound trees are not live AX. This module does not walk Accessibility.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::policy::admission::Want;
use crate::policy::authority::{Permissions, PolicyAuthority};
use crate::policy::clock::ManualClock;
use crate::policy::gate::Gate;
use crate::policy::identity::SourceIdentity;
use crate::policy::ids::{GapReason, SourceId, SubmissionId};
use crate::runtime::adapter::approved_text;
use crate::runtime::ax::{AxTarget, LiveAx, app_tree, macos_ax_status, text_area};
use crate::runtime::sink::{Sink, TestSink};
use crate::runtime::{CaptureOutcome, CaptureRuntime, PausePoll};

#[cfg(test)]
use std::fs::{self, File};
#[cfg(test)]
use std::io::Read;
#[cfg(test)]
use std::path::{Path, PathBuf};
#[cfg(test)]
use zeroize::Zeroizing;

#[cfg(test)]
use crate::journal::{Forget, Journal};
#[cfg(test)]
use crate::policy::ids::WorkspaceId;
#[cfg(test)]
use crate::storage::VerifiedCipher;

const DOCS: &str = include_str!("../../tests/fixtures/m13-callins.json");

type MemoryRt = CaptureRuntime<TestSink, PolicyAuthority<ManualClock>>;
#[cfg(test)]
type JournalRt = CaptureRuntime<Journal, PolicyAuthority<ManualClock>>;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Acquisition {
    Fake,
    BoundAxTree,
    LiveAx,
}

#[derive(Clone, Debug, Deserialize)]
struct Doc {
    name: String,
    acquisition_type: Acquisition,
    content_type: String,
    live_ax: bool,
    bundle_id: String,
    process_instance_id: String,
    window_token: String,
    neighbor_token: String,
    canary: String,
    canary_edit: String,
    forbidden: String,
    source_id: String,
}

pub struct M13Callins;

impl M13Callins {
    pub fn fixtures() -> Result<Value, String> {
        let macos = macos_ax_status();
        let mut paths = Vec::new();
        for doc in documents(&macos)? {
            paths.push(json!({
                "name": doc.name,
                "acquisition_type": doc.acquisition_type,
                "content_type": "synthetic",
                "live_ax": false,
                "tree": tree_report(&doc)?,
                "hooks": memory_hooks(&doc)?,
            }));
        }
        Ok(json!({
            "kind": "m13_callins",
            "status": "M13_CALLINS_PASS",
            "live_ax": false,
            "live_screencapture": false,
            "capture_enabled": false,
            "macos_ax": macos["macos_ax"],
            "macos_ax_reason": macos["reason"],
            "paths": paths
        }))
    }

    #[cfg(test)]
    #[cfg(test)]
    pub(crate) fn exercise_hooks(cipher: &VerifiedCipher, root: &Path) -> Result<Value, String> {
        let macos = macos_ax_status();
        let mut paths = Vec::new();
        for doc in documents(&macos)? {
            paths.push(journal_hooks(cipher, root, &doc)?);
        }
        if paths.iter().any(|path| path["ok"] != true) {
            return Err("callin_hooks_failed".into());
        }
        Ok(json!({
            "kind": "m13_callin_hooks",
            "status": "M13_CALLIN_HOOKS_PASS",
            "live_ax": false,
            "paths": paths
        }))
    }
}

fn documents(macos: &Value) -> Result<Vec<Doc>, String> {
    let docs: Vec<Doc> = serde_json::from_str(DOCS).map_err(|e| e.to_string())?;
    docs.iter().try_for_each(|doc| honesty(doc, macos))?;
    Ok(docs)
}

fn honesty(doc: &Doc, macos: &Value) -> Result<(), String> {
    if doc.content_type != "synthetic" {
        return Err("callin_content_must_be_synthetic".into());
    }
    match doc.acquisition_type {
        Acquisition::Fake | Acquisition::BoundAxTree if doc.live_ax => {
            Err("illegal_live_ax_flag".into())
        }
        Acquisition::LiveAx if doc.live_ax && macos["macos_ax"] == "trusted" => Ok(()),
        Acquisition::LiveAx => Err("live_ax_not_proven".into()),
        Acquisition::Fake | Acquisition::BoundAxTree => Ok(()),
    }
}

fn tree_report(doc: &Doc) -> Result<Value, String> {
    match doc.acquisition_type {
        Acquisition::Fake => Ok(Value::Null),
        Acquisition::LiveAx => Err("callin_refuses_unproven_live_ax".into()),
        Acquisition::BoundAxTree => {
            let mut ax = LiveAx::tree(tree(doc)?);
            let bound = text_of(&ax.acquire(&target(doc)?, 0).map_err(|_| "callin_bound")?)?;
            let neighbor = text_of(
                &ax.acquire(&neighbor(doc)?, 0)
                    .map_err(|_| "callin_neighbor")?,
            )?;
            if bound != doc.canary || neighbor != doc.forbidden {
                return Err("callin_tree_mismatch".into());
            }
            if !ax.edit_bound_text(&doc.window_token, &doc.canary_edit) {
                return Err("callin_edit_failed".into());
            }
            let edited = text_of(&ax.acquire(&target(doc)?, 0).map_err(|_| "callin_edit")?)?;
            if edited != doc.canary_edit {
                return Err("callin_edit_mismatch".into());
            }
            Ok(json!({
                "bound_not_frontmost": true,
                "independent_edit": true,
                "forbidden_present_on_neighbor": true
            }))
        }
    }
}

fn memory_hooks(doc: &Doc) -> Result<Value, String> {
    let (mut runtime, mut ax) = ready_memory(doc)?;
    runtime.sink_mut().stall(true);
    let id = accept(&mut runtime, ax.as_mut(), doc)?;
    activate(&mut runtime, doc, false)?;
    let revoked = revoke(&mut runtime, &id);
    activate(&mut runtime, doc, true)?;
    runtime.sink_mut().stall(true);
    let id = accept(&mut runtime, ax.as_mut(), doc)?;
    runtime.begin_pause();
    runtime.sink_mut().release_stall();
    let paused = matches!(runtime.poll_pause(), PausePoll::Acknowledged { .. });
    let pause_revoked = revoke(&mut runtime, &id);
    if revoked && paused && pause_revoked {
        Ok(json!({"pause": true, "revoke": true, "pause_revoked": true}))
    } else {
        Err("callin_memory_hooks_failed".into())
    }
}

#[cfg(test)]
fn journal_hooks(cipher: &VerifiedCipher, root: &Path, doc: &Doc) -> Result<Value, String> {
    let directory = root.join(&doc.name);
    let _ = fs::remove_dir_all(&directory);
    let mut key = Zeroizing::new([0u8; 32]);
    File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(key.as_mut_slice()))
        .map_err(|_| "os_randomness_unavailable")?;
    let cleanup = FixtureDirectory(directory.clone());
    let (mut runtime, mut ax) = open_journal(cipher, &directory, key.as_ref(), doc)?;
    resume(&mut runtime)?;
    enroll(&mut runtime, doc)?;
    commit(&mut runtime, ax.as_mut(), doc)?;
    edit(ax.as_mut(), &mut runtime, doc)?;
    commit(&mut runtime, ax.as_mut(), doc)?;
    let id = accept(&mut runtime, ax.as_mut(), doc)?;
    persist_activate(&mut runtime, doc, false)?;
    let revoked = revoke(&mut runtime, &id);
    persist_activate(&mut runtime, doc, true)?;
    let id = accept(&mut runtime, ax.as_mut(), doc)?;
    let paused = pause(&mut runtime);
    let pause_revoked = revoke(&mut runtime, &id);
    let workspace = WorkspaceId::parse("personal").map_err(|_| "callin_identity")?;
    let source = SourceId::parse(&doc.source_id).map_err(|_| "callin_identity")?;
    let tree = ax.as_ref().and_then(LiveAx::tree_root);
    drop(runtime);
    let (mut runtime, mut ax) = reopen(cipher, &cleanup.0, key.as_ref(), doc, tree)?;
    let restart_paused = runtime.sink().is_paused();
    resume(&mut runtime)?;
    commit(&mut runtime, ax.as_mut(), doc)?;
    drop(runtime);
    drop(ax);
    let mut journal = Journal::open_with(cipher, &cleanup.0, key.as_ref(), false)?;
    let affected = forget(&mut journal, &workspace, &source)?;
    let deleted = journal.search(&workspace, &doc.canary, 10)?.is_empty()
        && journal.search(&workspace, &doc.canary_edit, 10)?.is_empty();
    let enrolled = journal.source_registered(&workspace, &source)?;
    drop(journal);
    drop(key);
    fs::remove_dir_all(&cleanup.0).map_err(|_| "fixture_cleanup_failed")?;
    drop(cleanup);
    let ok = revoked
        && paused
        && pause_revoked
        && restart_paused
        && deleted
        && enrolled
        && affected == 3;
    Ok(json!({
        "name": doc.name,
        "acquisition_type": doc.acquisition_type,
        "live_ax": false,
        "pause": paused,
        "revoke": revoked,
        "pause_revoked": pause_revoked,
        "restart_paused": restart_paused,
        "forget_affected": affected,
        "ok": ok
    }))
}

#[cfg(test)]
fn pause<S: Sink, G: Gate>(runtime: &mut CaptureRuntime<S, G>) -> bool {
    runtime.begin_pause();
    matches!(runtime.poll_pause(), PausePoll::Acknowledged { .. })
}

fn revoke<S: Sink, G: Gate>(runtime: &mut CaptureRuntime<S, G>, id: &SubmissionId) -> bool {
    matches!(
        runtime.complete_accepted(id),
        CaptureOutcome::Gap(GapReason::Paused | GapReason::PolicyExcluded)
    )
}

#[cfg(test)]
fn forget(
    journal: &mut Journal,
    workspace: &WorkspaceId,
    source: &SourceId,
) -> Result<u64, String> {
    let scope = Forget::Source {
        workspace: workspace.clone(),
        source: source.clone(),
    };
    let affected = journal.preview_forget(&scope)?;
    journal.forget(&scope, || Ok(()))?;
    Ok(affected)
}

fn ready_memory(doc: &Doc) -> Result<(MemoryRt, Option<LiveAx>), String> {
    let mut runtime = CaptureRuntime::with_sink(gate(doc)?, TestSink::new());
    runtime.adapter_mut().set_resolved(identity(doc));
    runtime
        .adapter_mut()
        .set_payload(approved_text(&doc.canary));
    resume(&mut runtime)?;
    Ok((runtime, ax(doc)?))
}

#[cfg(test)]
fn open_journal(
    cipher: &VerifiedCipher,
    directory: &Path,
    key: &[u8],
    doc: &Doc,
) -> Result<(JournalRt, Option<LiveAx>), String> {
    let journal = Journal::open_with(cipher, directory, key, true)?;
    let mut runtime = CaptureRuntime::with_sink(gate(doc)?, journal);
    runtime.adapter_mut().set_resolved(identity(doc));
    runtime
        .adapter_mut()
        .set_payload(approved_text(&doc.canary));
    Ok((runtime, ax(doc)?))
}

#[cfg(test)]
fn reopen(
    cipher: &VerifiedCipher,
    directory: &Path,
    key: &[u8],
    doc: &Doc,
    tree: Option<crate::runtime::ax::AxNode>,
) -> Result<(JournalRt, Option<LiveAx>), String> {
    let journal = Journal::open_with(cipher, directory, key, false)?;
    let mut gate = PolicyAuthority::new(ManualClock::new(0));
    if let Ok(json) = journal.approved_policy() {
        let _ = gate.activate_policy(&json);
    }
    gate.set_permissions(Permissions {
        accessibility: true,
        screen_recording: false,
    });
    let mut runtime = CaptureRuntime::with_sink(gate, journal);
    runtime.adapter_mut().set_resolved(identity(doc));
    runtime
        .adapter_mut()
        .set_payload(approved_text(&doc.canary_edit));
    Ok((runtime, tree.map(LiveAx::tree).or(ax(doc)?)))
}

fn gate(doc: &Doc) -> Result<PolicyAuthority<ManualClock>, String> {
    let mut gate = PolicyAuthority::new(ManualClock::new(0));
    gate.activate_policy(&policy(doc, true))
        .map_err(|_| "callin_policy")?;
    gate.set_permissions(Permissions {
        accessibility: true,
        screen_recording: false,
    });
    Ok(gate)
}

fn resume<S: Sink>(
    runtime: &mut CaptureRuntime<S, PolicyAuthority<ManualClock>>,
) -> Result<(), String> {
    runtime.gate_mut().verify_session();
    runtime.resume().map_err(|_| "callin_resume".into())
}

#[cfg(test)]
fn enroll(
    runtime: &mut CaptureRuntime<Journal, PolicyAuthority<ManualClock>>,
    doc: &Doc,
) -> Result<(), String> {
    let workspace = WorkspaceId::parse("personal").map_err(|_| "callin_identity")?;
    let source = SourceId::parse(&doc.source_id).map_err(|_| "callin_identity")?;
    runtime.sink_mut().register_source(
        &workspace,
        &source,
        &json!({
            "source_id": source.as_str(),
            "kind": "native",
            "application": {
                "bundle_id": doc.bundle_id,
                "process_instance_id": doc.process_instance_id
            },
            "identity_method": "native_process_window",
            "source_token": doc.window_token,
            "approved_label": null,
            "approved_locator": null
        }),
    )?;
    persist_activate(runtime, doc, true)
}

fn activate(
    runtime: &mut CaptureRuntime<TestSink, PolicyAuthority<ManualClock>>,
    doc: &Doc,
    grant: bool,
) -> Result<(), String> {
    runtime
        .gate_mut()
        .activate_policy(&policy(doc, grant))
        .map_err(|_| "callin_policy".into())
}

#[cfg(test)]
fn persist_activate(
    runtime: &mut CaptureRuntime<Journal, PolicyAuthority<ManualClock>>,
    doc: &Doc,
    grant: bool,
) -> Result<(), String> {
    let json = policy(doc, grant);
    runtime.sink_mut().persist_policy(&json)?;
    runtime
        .gate_mut()
        .activate_policy(&json)
        .map_err(|_| "callin_policy".into())
}

fn accept<S: Sink>(
    runtime: &mut CaptureRuntime<S, PolicyAuthority<ManualClock>>,
    ax: Option<&mut LiveAx>,
    doc: &Doc,
) -> Result<SubmissionId, String> {
    match capture(runtime, ax, doc)? {
        CaptureOutcome::Accepted(id) => Ok(id),
        other => Err(format!("callin_not_accepted:{other:?}")),
    }
}

#[cfg(test)]
fn commit<S: Sink>(
    runtime: &mut CaptureRuntime<S, PolicyAuthority<ManualClock>>,
    ax: Option<&mut LiveAx>,
    doc: &Doc,
) -> Result<(), String> {
    let id = accept(runtime, ax, doc)?;
    match runtime.complete_accepted(&id) {
        CaptureOutcome::Submitted(_) => Ok(()),
        other => Err(format!("callin_not_committed:{other:?}")),
    }
}

fn capture<S: Sink>(
    runtime: &mut CaptureRuntime<S, PolicyAuthority<ManualClock>>,
    ax: Option<&mut LiveAx>,
    doc: &Doc,
) -> Result<CaptureOutcome, String> {
    let source = SourceId::parse(&doc.source_id).map_err(|_| "callin_identity")?;
    let identity = identity(doc);
    match doc.acquisition_type {
        Acquisition::Fake => Ok(runtime.capture(&source, &identity, Want::Text)),
        Acquisition::BoundAxTree => {
            let ax = ax.ok_or("callin_ax")?;
            let target = AxTarget::from_identity(&identity).ok_or("callin_identity")?;
            let now = runtime.gate().now_ns();
            Ok(runtime.capture_authorized(&source, &identity, || ax.acquire(&target, now)))
        }
        Acquisition::LiveAx => Err("callin_refuses_unproven_live_ax".into()),
    }
}

#[cfg(test)]
fn edit(
    ax: Option<&mut LiveAx>,
    runtime: &mut CaptureRuntime<Journal, PolicyAuthority<ManualClock>>,
    doc: &Doc,
) -> Result<(), String> {
    match doc.acquisition_type {
        Acquisition::Fake => {
            runtime
                .adapter_mut()
                .set_payload(approved_text(&doc.canary_edit));
            Ok(())
        }
        Acquisition::BoundAxTree => ax
            .ok_or("callin_ax")?
            .edit_bound_text(&doc.window_token, &doc.canary_edit)
            .then_some(())
            .ok_or_else(|| "callin_edit_failed".into()),
        Acquisition::LiveAx => Err("callin_refuses_unproven_live_ax".into()),
    }
}

fn ax(doc: &Doc) -> Result<Option<LiveAx>, String> {
    match doc.acquisition_type {
        Acquisition::BoundAxTree => Ok(Some(LiveAx::tree(tree(doc)?))),
        Acquisition::Fake | Acquisition::LiveAx => Ok(None),
    }
}

fn policy(doc: &Doc, grant: bool) -> String {
    let selector = match doc.acquisition_type {
        Acquisition::Fake => json!({"kind": "native_app", "bundle_id": doc.bundle_id}),
        Acquisition::BoundAxTree | Acquisition::LiveAx => json!({
            "kind": "native_window",
            "bundle_id": doc.bundle_id,
            "window_token": doc.window_token
        }),
    };
    json!({
        "schema_version": 1,
        "capture_enabled": true,
        "grants": if grant {
            json!([{
                "id": format!("callin-{}", doc.name),
                "workspace_id": "personal",
                "selector": selector,
                "text": true
            }])
        } else {
            json!([])
        },
        "denies": []
    })
    .to_string()
}

fn identity(doc: &Doc) -> SourceIdentity {
    SourceIdentity::Native {
        bundle_id: doc.bundle_id.clone(),
        process_instance_id: doc.process_instance_id.clone(),
        window_token: doc.window_token.clone(),
    }
}

fn target(doc: &Doc) -> Result<AxTarget, String> {
    AxTarget::from_identity(&identity(doc)).ok_or_else(|| "callin_identity".into())
}

fn neighbor(doc: &Doc) -> Result<AxTarget, String> {
    AxTarget::from_identity(&SourceIdentity::Native {
        bundle_id: doc.bundle_id.clone(),
        process_instance_id: doc.process_instance_id.clone(),
        window_token: doc.neighbor_token.clone(),
    })
    .ok_or_else(|| "callin_identity".into())
}

fn tree(doc: &Doc) -> Result<crate::runtime::ax::AxNode, String> {
    Ok(app_tree(
        doc.process_instance_id.parse().map_err(|_| "callin_pid")?,
        &doc.bundle_id,
        vec![
            (doc.window_token.clone(), false, text_area(&doc.canary)),
            (doc.neighbor_token.clone(), true, text_area(&doc.forbidden)),
        ],
    ))
}

fn text_of(candidate: &crate::runtime::adapter::Candidate) -> Result<String, String> {
    serde_json::from_slice::<Value>(candidate.bytes())
        .ok()
        .and_then(|value| value["blocks"][0]["text"].as_str().map(str::to_owned))
        .ok_or_else(|| "callin_text".into())
}

#[cfg(test)]
struct FixtureDirectory(PathBuf);
#[cfg(test)]
impl Drop for FixtureDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixtures_are_honest_and_not_live_ax() {
        let report = M13Callins::fixtures().unwrap();
        assert_eq!(report["status"], "M13_CALLINS_PASS");
        assert_eq!(report["live_ax"], false);
        let paths = report["paths"].as_array().unwrap();
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0]["acquisition_type"], "fake");
        assert_eq!(paths[1]["acquisition_type"], "bound_ax_tree");
        assert_eq!(paths[1]["live_ax"], false);
        assert_eq!(paths[1]["tree"]["independent_edit"], true);
        crate::Report::emit(report);
    }

    #[test]
    fn honesty_rejects_live_ax_on_fake_and_tree() {
        let macos = macos_ax_status();
        for acquisition_type in [Acquisition::Fake, Acquisition::BoundAxTree] {
            let mut doc = documents(&macos).unwrap().remove(0);
            doc.acquisition_type = acquisition_type;
            doc.live_ax = true;
            assert_eq!(honesty(&doc, &macos).unwrap_err(), "illegal_live_ax_flag");
        }
        let mut doc = documents(&macos).unwrap().remove(0);
        doc.acquisition_type = Acquisition::LiveAx;
        doc.live_ax = true;
        assert_eq!(honesty(&doc, &macos).unwrap_err(), "live_ax_not_proven");
    }

    #[test]
    fn hooks_pause_revoke_restart_and_forget() {
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "fatfish-m13-callins-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let report = M13Callins::exercise_hooks(&cipher, &root).unwrap();
        assert_eq!(report["status"], "M13_CALLIN_HOOKS_PASS");
        for path in report["paths"].as_array().unwrap() {
            assert_eq!(path["ok"], true);
            assert_eq!(path["forget_affected"], 3);
        }
        let _ = fs::remove_dir_all(&root);
        crate::Report::emit(report);
    }
}
