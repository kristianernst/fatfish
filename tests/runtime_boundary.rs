//! B1: the fake adapter crosses the policy boundary and nowhere else.

use fatfish_spikes::policy::admission::{DenyReason, Want};
use fatfish_spikes::policy::epoch::{Epochs, PolicyEpoch, SourceEpoch};
use fatfish_spikes::policy::identity::SourceIdentity;
use fatfish_spikes::policy::ids::{
    BootId, DeviceId, GapReason, GrantId, Modality, RetentionClass, SourceId, SubmissionId,
    WorkspaceId,
};
use fatfish_spikes::policy::scripted::ScriptedGate;
use fatfish_spikes::runtime::sink::{
    DrainResult, SYNTHETIC_BOOT, SYNTHETIC_DEVICE, Sink, Submission, SubmitResult, TEXT_ENCODING,
    TEXT_PROJECTION, payload_digest, wall_utc,
};
use fatfish_spikes::runtime::{CaptureOutcome, CaptureRuntime};
use zeroize::Zeroize;

fn source() -> SourceId {
    SourceId::parse("00000000-0000-4000-8000-000000000043").unwrap()
}

fn notes(window: &str) -> SourceIdentity {
    SourceIdentity::Native {
        bundle_id: "com.fixture.notes".into(),
        process_instance_id: "p1".into(),
        window_token: window.into(),
    }
}

fn ready(identity: SourceIdentity) -> CaptureRuntime {
    let mut runtime = CaptureRuntime::new(ScriptedGate::admitting());
    runtime.adapter_mut().set_resolved(identity);
    runtime
}

#[test]
fn a_fresh_gate_never_reaches_the_adapter() {
    let identity = notes("w1");
    let mut runtime = CaptureRuntime::new(ScriptedGate::closed());
    runtime.adapter_mut().set_resolved(identity.clone());

    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Denied(DenyReason::NoActivePolicy) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.adapter().acquire_count(), 0);
    assert!(runtime.sink().is_empty());
    assert_eq!(runtime.accounts().denied, 1);
    assert_eq!(runtime.accounts().admitted, 0);
}

#[test]
fn a_denied_source_never_invokes_acquisition() {
    let identity = notes("w1");
    let mut runtime = CaptureRuntime::new(ScriptedGate::denying(DenyReason::ExplicitDeny));
    runtime.adapter_mut().set_resolved(identity.clone());

    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Denied(DenyReason::ExplicitDeny) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.adapter().acquire_count(), 0);
    assert!(runtime.sink().is_empty());
}

#[test]
fn synthetic_acquisition_delivers_in_memory() {
    let identity = notes("w1");
    let mut runtime = ready(identity.clone());

    let first = match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Submitted(id) => id,
        other => panic!("{other:?}"),
    };
    assert_eq!(runtime.adapter().acquire_count(), 1);
    assert_eq!(runtime.sink().count(), 1);
    let row = &runtime.sink().retained()[0];
    let payload: serde_json::Value = serde_json::from_slice(&row.bytes).unwrap();
    assert_eq!(payload["schema_version"], 1);
    assert_eq!(payload["encoding"], "UTF-8");
    assert_eq!(payload["stage"], "approved_projection");
    assert_eq!(payload["offset_unit"], "utf8_bytes");
    assert_eq!(payload["blocks"][0]["text"], "synthetic");
    assert_eq!(row.identity, identity);
    assert_eq!(row.encoding, TEXT_ENCODING);
    assert_eq!(row.projection_version, TEXT_PROJECTION);
    assert_eq!(
        row.keyed_digest,
        payload_digest(&row.workspace, Modality::Text, TEXT_ENCODING, &row.bytes,)
    );
    assert_eq!(row.monotonic_start_ns, 0);
    assert_eq!(row.monotonic_end_ns, 1);
    assert_eq!(row.modality, Modality::Text);
    assert_eq!(row.device, DeviceId::parse(SYNTHETIC_DEVICE).unwrap());
    assert_eq!(row.boot, BootId::parse(SYNTHETIC_BOOT).unwrap());
    assert!(row.wall_start_utc.contains('T'));
    assert!(row.wall_end_utc.contains('T'));
    assert!(row.wall_start_utc.ends_with('Z'));
    assert!(row.wall_end_utc.ends_with('Z'));
    assert!(row.wall_end_utc >= row.wall_start_utc);
    assert_ne!(row.wall_start_utc, wall_utc(row.monotonic_start_ns));
    assert_eq!(row.source, source());
    assert_eq!(row.workspace, WorkspaceId::parse("personal").unwrap());
    assert_eq!(row.grants, vec![GrantId::parse("fixture-text").unwrap()]);
    assert_eq!(row.retention, RetentionClass::Text);
    assert_eq!(row.id, first);
    assert!(SubmissionId::parse(first.as_str()).is_ok());
    let second = match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Submitted(id) => id,
        other => panic!("{other:?}"),
    };
    assert_ne!(second, first);
    assert_eq!(runtime.sink().retained()[1].id, second);
}

#[test]
fn a_changed_identity_is_refused_before_acquisition() {
    let admitted = notes("w1");
    let neighbour = notes("w2");
    let mut runtime = ready(neighbour.clone());
    match runtime.capture(&source(), &admitted, Want::Text) {
        CaptureOutcome::Denied(DenyReason::SourceChanged) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.adapter().acquire_count(), 0);
    assert!(runtime.sink().is_empty());
    assert_eq!(runtime.accounts().admitted, 1);
    assert_eq!(runtime.gate().outstanding_count(), 0);
    match runtime.capture(&source(), &neighbour, Want::Text) {
        CaptureOutcome::Submitted(_) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.gate().outstanding_count(), 0);
}

#[test]
fn a_late_held_callback_is_discarded_after_pause() {
    let identity = notes("w1");
    let mut runtime = ready(identity.clone());
    runtime.adapter_mut().hold_next();

    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Held
    ));
    assert_eq!(runtime.adapter().acquire_count(), 1);
    assert!(runtime.sink().is_empty());

    let _paused = runtime.gate_mut().pause();
    match runtime.complete_held() {
        CaptureOutcome::Denied(DenyReason::Paused) => {}
        other => panic!("{other:?}"),
    }
    assert!(runtime.sink().is_empty());
    assert_eq!(runtime.accounts().discarded, 1);
}

#[test]
fn an_expired_ticket_cannot_be_retained() {
    let identity = notes("w1");
    let mut runtime = ready(identity.clone());
    runtime.adapter_mut().hold_next();
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Held
    ));
    runtime.gate_mut().set_now_ns(2_000_000_000);
    match runtime.complete_held() {
        CaptureOutcome::Denied(DenyReason::TicketExpired) => {}
        other => panic!("{other:?}"),
    }
    assert!(runtime.sink().is_empty());
}

#[test]
fn a_second_hold_does_not_drop_the_first() {
    let identity = notes("w1");
    let mut runtime = ready(identity.clone());
    runtime.adapter_mut().hold_next();
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Held
    ));
    runtime.adapter_mut().hold_next();
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Gap(GapReason::QueueFull) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.adapter().acquire_count(), 1);
    match runtime.complete_held() {
        CaptureOutcome::Submitted(_) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.sink().count(), 1);
}

#[test]
fn held_acquisition_records_both_clocks() {
    let identity = notes("w1");
    let mut runtime = ready(identity.clone());
    runtime.adapter_mut().hold_next();
    runtime.gate_mut().set_now_ns(1_000);
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Held
    ));
    runtime.gate_mut().set_now_ns(5_000);
    match runtime.complete_held() {
        CaptureOutcome::Submitted(_) => {}
        other => panic!("{other:?}"),
    }
    let row = &runtime.sink().retained()[0];
    assert_eq!(row.monotonic_start_ns, 1_000);
    assert_eq!(row.monotonic_end_ns, 5_000);
    assert_eq!(row.modality, Modality::Text);
    assert!(row.wall_start_utc.contains('T'));
    assert!(row.wall_end_utc.contains('T'));
    assert!(row.wall_start_utc.ends_with('Z'));
    assert!(row.wall_end_utc.ends_with('Z'));
    assert!(row.wall_end_utc >= row.wall_start_utc);
    assert_ne!(row.wall_start_utc, wall_utc(row.monotonic_start_ns));
    assert_eq!(wall_utc(0), "1970-01-01T00:00:00.000000000Z");
    assert_eq!(wall_utc(1_000_000_000), "1970-01-01T00:00:01.000000000Z");
}

#[test]
fn resume_needs_a_fresh_session() {
    let identity = notes("w1");
    let mut runtime = ready(identity.clone());
    runtime.gate_mut().pause();
    match runtime.gate_mut().resume() {
        Err(DenyReason::SessionUnverified) => {}
        other => panic!("{other:?}"),
    }
    runtime.gate_mut().verify_session();
    runtime.gate_mut().resume().unwrap();
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Submitted(_) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn resume_advances_enrolled_source_epochs() {
    let identity = notes("w1");
    let mut runtime = ready(identity.clone());
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Submitted(_) => {}
        other => panic!("{other:?}"),
    }
    let before = runtime.gate().source_epoch(&source()).unwrap();
    runtime.gate_mut().pause();
    runtime.gate_mut().verify_session();
    runtime.gate_mut().resume().unwrap();
    let after = before.next().unwrap();
    assert_eq!(runtime.gate().source_epoch(&source()).unwrap(), after);
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Submitted(_) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.sink().retained()[1].epochs.source, after);
}

#[test]
fn resume_stays_paused_if_a_source_cannot_be_retired() {
    for epoch in [SourceEpoch::MAX, SourceEpoch::MAX.pred().unwrap()] {
        let identity = notes("w1");
        let mut runtime = ready(identity.clone());
        runtime.gate_mut().enroll(source(), identity.clone(), epoch);
        runtime.gate_mut().pause();
        runtime.gate_mut().verify_session();
        match runtime.gate_mut().resume() {
            Err(DenyReason::EpochExhausted) => {}
            other => panic!("{epoch:?} {other:?}"),
        }
        match runtime.capture(&source(), &identity, Want::Text) {
            CaptureOutcome::Denied(DenyReason::Paused) => {}
            other => panic!("{epoch:?} {other:?}"),
        }
    }
}

#[test]
fn an_exhausted_source_epoch_cannot_be_admitted() {
    let identity = notes("w1");
    let mut runtime = ready(identity.clone());
    runtime
        .gate_mut()
        .enroll(source(), identity.clone(), SourceEpoch::MAX);
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Denied(DenyReason::EpochExhausted) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.adapter().acquire_count(), 0);
    assert!(runtime.sink().is_empty());
}

#[test]
fn a_source_cannot_be_admitted_into_the_epoch_ceiling() {
    let identity = notes("w1");
    let neighbour = notes("w2");
    let mut runtime = ready(identity.clone());
    runtime
        .gate_mut()
        .enroll(source(), identity.clone(), SourceEpoch::MAX.pred().unwrap());
    match runtime.capture(&source(), &neighbour, Want::Text) {
        CaptureOutcome::Denied(DenyReason::EpochExhausted) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.adapter().acquire_count(), 0);
    assert!(runtime.sink().is_empty());
    assert_eq!(
        runtime.gate().source_epoch(&source()).unwrap(),
        SourceEpoch::MAX
    );
}

#[test]
fn enroll_cannot_rewind_a_retired_generation() {
    let identity = notes("w1");
    let mut runtime = ready(identity.clone());
    runtime
        .gate_mut()
        .enroll(source(), identity.clone(), SourceEpoch::ZERO);
    runtime.adapter_mut().hold_next();
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Held
    ));
    runtime.gate_mut().source_changed(&source());
    runtime
        .gate_mut()
        .enroll(source(), identity.clone(), SourceEpoch::ZERO);
    match runtime.complete_held() {
        CaptureOutcome::Denied(DenyReason::SourceChanged | DenyReason::EpochChanged) => {}
        other => panic!("{other:?}"),
    }
    assert!(runtime.sink().is_empty());
}

#[test]
fn a_missing_adapter_identity_is_adapter_unavailable() {
    let identity = notes("w1");
    let mut runtime = CaptureRuntime::new(ScriptedGate::admitting());
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Gap(GapReason::AdapterUnavailable) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.adapter().acquire_count(), 0);
    runtime.adapter_mut().set_resolved(identity.clone());
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Submitted(_) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_custom_sink_preserves_rejections_and_write_failures() {
    for reason in [
        GapReason::PolicyExcluded,
        GapReason::SourceChanged,
        GapReason::SizeLimit,
        GapReason::StorageBlocked,
    ] {
        let identity = notes("w1");
        let mut runtime =
            CaptureRuntime::with_sink(ScriptedGate::admitting(), RejectingSink(reason));
        runtime.adapter_mut().set_resolved(identity.clone());
        match runtime.capture(&source(), &identity, Want::Text) {
            CaptureOutcome::Gap(actual) if reason != GapReason::StorageBlocked => {
                assert_eq!(actual, reason);
            }
            CaptureOutcome::WriteFailed(_) if reason == GapReason::StorageBlocked => {}
            other => panic!("{reason:?}: {other:?}"),
        }
        assert_eq!(runtime.adapter().acquire_count(), 1);
        assert_eq!(runtime.accounts().in_flight, 0);
        assert_eq!(runtime.accounts().reserved_bytes, 0);
    }
}

struct RejectingSink(GapReason);

impl Sink for RejectingSink {
    fn submit(
        &mut self,
        mut submission: Submission,
        live: &dyn Fn(&SourceId, Epochs) -> Result<(), GapReason>,
    ) -> Result<SubmitResult, GapReason> {
        assert_eq!(live(&submission.source, submission.epochs), Ok(()));
        submission.bytes.zeroize();
        Err(self.0)
    }

    fn complete(
        &mut self,
        _id: &SubmissionId,
        _live: &dyn Fn(&SourceId, Epochs) -> Result<(), GapReason>,
    ) -> DrainResult {
        DrainResult::Absent
    }

    fn request_revoke_at_or_below(&mut self, _epoch: PolicyEpoch) {}

    fn quiesced(&self, _epoch: PolicyEpoch) -> bool {
        true
    }

    fn persist_pause(&mut self, _epoch: PolicyEpoch) -> Result<(), GapReason> {
        Err(GapReason::StorageBlocked)
    }

    fn persist_resume(&mut self) -> Result<(), GapReason> {
        Err(GapReason::StorageBlocked)
    }

    fn paused_flag(&self) -> Option<PolicyEpoch> {
        None
    }

    fn in_flight_count(&self) -> usize {
        0
    }

    fn has_in_flight(&self, _source: &SourceId) -> bool {
        false
    }

    fn text_in_flight(&self) -> usize {
        0
    }

    fn image_in_flight(&self) -> usize {
        0
    }

    fn in_flight_bytes(&self) -> usize {
        0
    }
}
