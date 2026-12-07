//! Independent M1.3 call-ins. Public CaptureRuntime / LiveAx only.
//! Bound trees are not live AX. This module does not walk Accessibility
//! and does not open a second journal writer.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::policy::admission::Want;
use crate::policy::authority::{Permissions, PolicyAuthority};
use crate::policy::clock::ManualClock;
use crate::policy::gate::Gate;
use crate::policy::identity::SourceIdentity;
use crate::policy::ids::{GapReason, SourceId, SubmissionId};
use crate::runtime::adapter::approved_text;
use crate::runtime::ax::{
    AxTarget, LiveAx, app_tree, macos_ax_status, parse_process_bind, text_area,
};
use crate::runtime::sink::{Sink, TestSink};
use crate::runtime::{CaptureOutcome, CaptureRuntime, PausePoll};

const DOCS: &str = include_str!("../../tests/fixtures/m13-callins.json");

type MemoryRt = CaptureRuntime<TestSink, PolicyAuthority<ManualClock>>;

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
            "journal_hooks": ["CaptureRuntime::begin_pause", "CaptureRuntime::resume", "Journal::forget", "Forget::Source"],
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
    let (mut runtime, mut ax) = ready(doc)?;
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
    runtime.gate_mut().verify_session();
    let resume = runtime.resume().is_ok();
    let recapture = matches!(
        capture(&mut runtime, ax.as_mut(), doc)?,
        CaptureOutcome::Submitted(_) | CaptureOutcome::Accepted(_)
    );
    if revoked && paused && pause_revoked && resume && recapture {
        Ok(json!({
            "pause": true,
            "revoke": true,
            "pause_revoked": true,
            "resume": true,
            "forget": "Journal::forget"
        }))
    } else {
        Err("callin_memory_hooks_failed".into())
    }
}

fn revoke<S: Sink, G: Gate>(runtime: &mut CaptureRuntime<S, G>, id: &SubmissionId) -> bool {
    matches!(
        runtime.complete_accepted(id),
        CaptureOutcome::Gap(GapReason::Paused | GapReason::PolicyExcluded)
    )
}

fn ready(doc: &Doc) -> Result<(MemoryRt, Option<LiveAx>), String> {
    let mut runtime = CaptureRuntime::with_sink(gate(doc)?, TestSink::new());
    runtime.adapter_mut().set_resolved(identity(doc));
    runtime
        .adapter_mut()
        .set_payload(approved_text(&doc.canary));
    runtime.gate_mut().verify_session();
    runtime.resume().map_err(|_| "callin_resume")?;
    Ok((runtime, ax(doc)?))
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

fn activate(runtime: &mut MemoryRt, doc: &Doc, grant: bool) -> Result<(), String> {
    runtime
        .gate_mut()
        .activate_policy(&policy(doc, grant))
        .map_err(|_| "callin_policy".into())
}

fn accept(
    runtime: &mut MemoryRt,
    ax: Option<&mut LiveAx>,
    doc: &Doc,
) -> Result<SubmissionId, String> {
    match capture(runtime, ax, doc)? {
        CaptureOutcome::Accepted(id) => Ok(id),
        other => Err(format!("callin_not_accepted:{other:?}")),
    }
}

fn capture(
    runtime: &mut MemoryRt,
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
        parse_process_bind(&doc.process_instance_id)
            .ok_or("callin_pid")?
            .pid,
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
        assert_eq!(paths[0]["hooks"]["pause"], true);
        assert_eq!(paths[0]["hooks"]["resume"], true);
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
        let untrusted = json!({"macos_ax": "NOT_RUN", "reason": "host_not_macos"});
        assert_eq!(honesty(&doc, &untrusted).unwrap_err(), "live_ax_not_proven");
    }
}
