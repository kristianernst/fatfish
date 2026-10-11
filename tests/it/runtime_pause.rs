//! B2: pause barrier, stall/fail sink, capacity, deterministic races.

use fatfish_spikes::policy::admission::{
    DenyReason, ImageCaptureMode, MAX_ENCODED_IMAGE_BYTES, MAX_INPUT_PIXELS,
    MAX_STRUCTURED_TEXT_BYTES, MAX_TEXT_UTF8_BYTES, Want,
};
use fatfish_spikes::policy::epoch::{PolicyEpoch, SourceEpoch};
use fatfish_spikes::policy::identity::SourceIdentity;
use fatfish_spikes::policy::ids::{BootId, DeviceId, GapReason, Modality, SourceId};
use fatfish_spikes::policy::scripted::ScriptedGate;
use fatfish_spikes::runtime::adapter::{SYNTHETIC_PNG, approved_text};
use fatfish_spikes::runtime::sink::{
    IMAGE_ENCODING, IMAGE_PROJECTION, SYNTHETIC_BOOT, SYNTHETIC_DEVICE, TestSink, payload_digest,
    wall_utc,
};
use fatfish_spikes::runtime::{
    CaptureOutcome, CaptureRuntime, MAX_CANDIDATE_BYTES, MAX_ENCODED_IMAGES, MAX_HINTS,
    MAX_TEXT_IN_FLIGHT, PauseFailure, PausePoll,
};

fn source() -> SourceId {
    source_n(0x43)
}

fn source_n(n: u16) -> SourceId {
    SourceId::parse(&format!("00000000-0000-4000-8000-00000000{n:04x}")).unwrap()
}

fn notes(window: &str) -> SourceIdentity {
    SourceIdentity::Native {
        bundle_id: "com.fixture.notes".into(),
        process_instance_id: "p1".into(),
        window_token: window.into(),
    }
}

fn epoch(n: u64) -> SourceEpoch {
    let mut value = SourceEpoch::ZERO;
    for _ in 0..n {
        value = value.next().unwrap();
    }
    value
}

fn ready(identity: &SourceIdentity) -> CaptureRuntime {
    let mut runtime = CaptureRuntime::new(ScriptedGate::admitting());
    runtime.adapter_mut().set_resolved(identity.clone());
    runtime
}

fn ack(poll: PausePoll) -> bool {
    matches!(poll, PausePoll::Acknowledged { .. })
}

fn reopen(runtime: &mut CaptureRuntime) {
    runtime.gate_mut().verify_session();
    runtime.resume().unwrap();
}

#[test]
fn stored_pause_requires_fresh_verification_and_explicit_resume() {
    let identity = notes("w1");
    let mut sink = TestSink::new();
    sink.persist_pause(PolicyEpoch::MAX).unwrap();
    let mut runtime = CaptureRuntime::with_sink(ScriptedGate::admitting(), sink);
    runtime.adapter_mut().set_resolved(identity.clone());

    assert!(!runtime.gate().session_verified());
    assert_eq!(
        runtime.gate().policy_epoch(),
        PolicyEpoch::ZERO.next().unwrap()
    );
    assert_eq!(runtime.resume(), Err(DenyReason::SessionUnverified));
    assert_eq!(
        runtime.enqueue(source(), identity.clone(), Want::Text),
        Err(GapReason::Paused)
    );
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Denied(DenyReason::Paused)
    ));
    assert_eq!(runtime.adapter().acquire_count(), 0);

    runtime.gate_mut().verify_session();
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Denied(DenyReason::Paused)
    ));
    runtime.resume().unwrap();
    assert!(runtime.sink().paused_flag().is_none());
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Submitted(_)
    ));
}

#[test]
fn an_unpaused_store_does_not_open_a_closed_gate() {
    let identity = notes("w1");
    let mut runtime = CaptureRuntime::with_sink(ScriptedGate::closed(), TestSink::new());
    runtime.adapter_mut().set_resolved(identity.clone());
    let epoch = runtime.gate().policy_epoch();
    assert_eq!(runtime.sink().paused_flag(), Some(epoch));
    assert_eq!(runtime.poll_pause(), PausePoll::Acknowledged { epoch });
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Denied(DenyReason::Paused)
    ));
    assert_eq!(runtime.adapter().acquire_count(), 0);
}

#[test]
fn initial_paused_gate_drains_a_stalled_sink_before_ack() {
    let identity = notes("w1");
    let mut live = ready(&identity);
    live.sink_mut().stall(true);
    assert!(matches!(
        live.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Accepted(_)
    ));
    let bytes = live.accounts().reserved_bytes;
    assert!(bytes > 0);
    let sink = std::mem::replace(live.sink_mut(), TestSink::new());
    assert!(sink.paused_flag().is_none());

    let mut runtime = CaptureRuntime::with_sink(ScriptedGate::closed(), sink);
    let epoch = runtime.gate().policy_epoch();
    assert_eq!(runtime.poll_pause(), PausePoll::Pending { epoch });
    assert!(runtime.sink().paused_flag().is_none());
    assert_eq!(runtime.accounts().reserved_bytes, bytes);
    assert_eq!(runtime.begin_pause(), epoch);
    assert_eq!(runtime.poll_pause(), PausePoll::Pending { epoch });

    runtime.sink_mut().release_stall();
    assert_eq!(runtime.poll_pause(), PausePoll::Acknowledged { epoch });
    assert_eq!(runtime.sink().paused_flag(), Some(epoch));
    assert_eq!(runtime.accounts().reserved_bytes, 0);
    assert_eq!(runtime.sink().revoked_count(), 1);
    assert!(runtime.sink().is_empty());
}

#[test]
fn initial_paused_gate_does_not_ack_if_persist_fails() {
    let mut sink = TestSink::new();
    sink.fail_pause_persist();
    let mut runtime = CaptureRuntime::with_sink(ScriptedGate::closed(), sink);
    let epoch = runtime.gate().policy_epoch();
    assert_eq!(
        runtime.poll_pause(),
        PausePoll::Failed {
            epoch,
            reason: PauseFailure::SinkFailed,
        }
    );
    assert!(runtime.sink().paused_flag().is_none());
    assert_eq!(runtime.begin_pause(), epoch);
    assert_eq!(
        runtime.poll_pause(),
        PausePoll::Failed {
            epoch,
            reason: PauseFailure::SinkFailed,
        }
    );
}

#[test]
fn storage_failure_during_completion_is_write_failed() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().stall(true);
    let CaptureOutcome::Accepted(id) = runtime.capture(&source(), &identity, Want::Text) else {
        panic!("expected accepted submission");
    };
    runtime.sink_mut().fail_next_write();
    assert!(matches!(
        runtime.complete_accepted(&id),
        CaptureOutcome::WriteFailed(failed) if failed == id
    ));
    assert!(runtime.sink().is_empty());
    assert_eq!(runtime.accounts().in_flight, 0);
    assert_eq!(runtime.sink().write_failed_count(), 1);
    assert!(matches!(
        runtime.complete_accepted(&id),
        CaptureOutcome::Gap(GapReason::AdapterUnavailable)
    ));
}

#[test]
fn failed_resume_persistence_closes_the_gate_and_retires_the_attempted_generation() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.adapter_mut().hold_next();
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Held
    ));
    let paused = runtime.begin_pause();
    assert!(ack(runtime.poll_pause()));
    runtime.gate_mut().verify_session();
    runtime.sink_mut().fail_resume_persist();

    assert_eq!(runtime.resume(), Err(DenyReason::StorageBlocked));
    assert!(!runtime.gate().session_verified());
    assert_eq!(runtime.sink().paused_flag(), Some(paused));
    let retired = runtime.begin_pause();
    assert!(retired > paused);
    assert_eq!(retired, runtime.gate().policy_epoch());
    assert_eq!(
        runtime.poll_pause(),
        PausePoll::Failed {
            epoch: retired,
            reason: PauseFailure::SinkFailed,
        }
    );
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Denied(DenyReason::Paused)
    ));
    assert_eq!(runtime.adapter().acquire_count(), 1);
    assert_eq!(
        runtime.enqueue(source(), identity.clone(), Want::Text),
        Err(GapReason::Paused)
    );
    assert!(matches!(
        runtime.late_callback(),
        CaptureOutcome::Denied(DenyReason::Paused)
    ));
    assert!(runtime.sink().is_empty());
    assert_eq!(runtime.resume(), Err(DenyReason::SessionUnverified));

    runtime.gate_mut().verify_session();
    runtime.resume().unwrap();
    assert!(runtime.sink().paused_flag().is_none());
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Submitted(_)
    ));
    assert!(runtime.sink().retained()[0].epochs.policy > retired);
}

#[test]
fn gen7_pause_resume_gen8_rejects_the_old_callback() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime
        .gate_mut()
        .enroll(source(), identity.clone(), epoch(7));
    runtime.adapter_mut().hold_next();

    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Held
    ));
    assert_eq!(runtime.gate().source_epoch(&source()).unwrap(), epoch(7));

    let paused = runtime.begin_pause();
    assert!(ack(runtime.poll_pause()));
    assert_eq!(runtime.sink().paused_flag(), Some(paused));
    assert_eq!(runtime.accounts().cancelled, 1);

    runtime.gate_mut().verify_session();
    runtime.resume().unwrap();
    assert!(runtime.sink().paused_flag().is_none());
    assert_eq!(runtime.gate().source_epoch(&source()).unwrap(), epoch(8));

    match runtime.late_callback() {
        CaptureOutcome::Denied(
            DenyReason::EpochChanged | DenyReason::Paused | DenyReason::SourceChanged,
        ) => {}
        other => panic!("{other:?}"),
    }
    assert!(runtime.sink().is_empty());

    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Submitted(_) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.sink().count(), 1);
    assert_eq!(
        runtime.sink().retained()[0].epochs.source,
        epoch(8),
        "the gen7 ticket was not relabeled"
    );
}

#[test]
fn resume_stays_acknowledged_if_a_source_cannot_be_retired() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime
        .gate_mut()
        .enroll(source(), identity.clone(), SourceEpoch::MAX);
    runtime.begin_pause();
    assert!(ack(runtime.poll_pause()));
    runtime.gate_mut().verify_session();
    match runtime.resume() {
        Err(DenyReason::EpochExhausted) => {}
        other => panic!("{other:?}"),
    }
    assert!(runtime.sink().paused_flag().is_some());
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Denied(DenyReason::Paused) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn pause_discards_queued_hints_and_does_not_replay_them() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    for _ in 0..3 {
        runtime
            .enqueue(source(), identity.clone(), Want::Text)
            .unwrap();
    }
    assert_eq!(runtime.accounts().queued, 3);

    runtime.begin_pause();
    assert!(ack(runtime.poll_pause()));
    assert_eq!(runtime.accounts().queued, 0);
    assert_eq!(runtime.accounts().discarded, 3);
    assert_eq!(runtime.adapter().acquire_count(), 0);

    reopen(&mut runtime);
    assert!(runtime.step().is_none());
    assert!(runtime.sink().is_empty());
}

#[test]
fn stall_blocks_acknowledgment_until_quiesced() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().stall(true);
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Accepted(_)
    ));
    assert!(runtime.sink().is_empty());
    assert_eq!(runtime.accounts().in_flight, 1);

    let epoch = runtime.begin_pause();
    assert_eq!(runtime.poll_pause(), PausePoll::Pending { epoch });
    runtime.sink_mut().release_stall();
    assert_eq!(runtime.poll_pause(), PausePoll::Acknowledged { epoch });
    assert_eq!(runtime.sink().revoked_count(), 1);
    assert!(runtime.sink().is_empty());
}

#[test]
fn a_commit_that_finishes_before_the_barrier_may_remain() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.gate_mut().set_now_ns(1_000);
    runtime.sink_mut().stall(true);
    let CaptureOutcome::Accepted(id) = runtime.capture(&source(), &identity, Want::Text) else {
        panic!("expected accept");
    };
    assert!(matches!(
        runtime.complete_accepted(&id),
        CaptureOutcome::Submitted(_)
    ));
    runtime.begin_pause();
    assert!(ack(runtime.poll_pause()));
    assert_eq!(runtime.sink().count(), 1);
    let row = &runtime.sink().retained()[0];
    assert_eq!(row.monotonic_start_ns, 1_000);
    assert_eq!(row.monotonic_end_ns, 1_001);
    assert_eq!(row.modality, Modality::Text);
    assert_eq!(row.device, DeviceId::parse(SYNTHETIC_DEVICE).unwrap());
    assert_eq!(row.boot, BootId::parse(SYNTHETIC_BOOT).unwrap());
    assert!(row.wall_start_utc.ends_with('Z'));
    assert!(row.wall_end_utc.ends_with('Z'));
    assert!(row.wall_end_utc >= row.wall_start_utc);
    assert_ne!(row.wall_start_utc, wall_utc(row.monotonic_start_ns));
    let payload: serde_json::Value = serde_json::from_slice(&row.bytes).unwrap();
    assert_eq!(payload["blocks"][0]["text"], "synthetic");
}

#[test]
fn an_epoch_change_after_accept_cannot_commit() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().stall(true);
    let CaptureOutcome::Accepted(id) = runtime.capture(&source(), &identity, Want::Text) else {
        panic!("expected accept");
    };
    runtime.gate_mut().source_changed(&source());
    match runtime.complete_accepted(&id) {
        CaptureOutcome::Gap(GapReason::SourceChanged) => {}
        other => panic!("{other:?}"),
    }
    assert!(runtime.sink().is_empty());
}

#[test]
fn a_session_advance_after_accept_cannot_commit() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().stall(true);
    let CaptureOutcome::Accepted(id) = runtime.capture(&source(), &identity, Want::Text) else {
        panic!("expected accept");
    };
    runtime.gate_mut().verify_session();
    match runtime.complete_accepted(&id) {
        CaptureOutcome::Gap(GapReason::SessionUnverified) => {}
        other => panic!("{other:?}"),
    }
    assert!(runtime.sink().is_empty());
}

#[test]
fn an_epoch_change_after_accept_cannot_fail_as_write_failed() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().stall(true);
    let CaptureOutcome::Accepted(id) = runtime.capture(&source(), &identity, Want::Text) else {
        panic!("expected accept");
    };
    runtime.gate_mut().source_changed(&source());
    match runtime.fail_accepted(&id) {
        CaptureOutcome::Gap(GapReason::SourceChanged) => {}
        other => panic!("{other:?}"),
    }
    assert!(runtime.sink().is_empty());
}

#[test]
fn a_session_advance_after_accept_cannot_fail_as_write_failed() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().stall(true);
    let CaptureOutcome::Accepted(id) = runtime.capture(&source(), &identity, Want::Text) else {
        panic!("expected accept");
    };
    runtime.gate_mut().verify_session();
    match runtime.fail_accepted(&id) {
        CaptureOutcome::Gap(GapReason::SessionUnverified) => {}
        other => panic!("{other:?}"),
    }
    assert!(runtime.sink().is_empty());
}

#[test]
fn a_pause_revoke_is_delivered_after_the_barrier() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().stall(true);
    let CaptureOutcome::Accepted(id) = runtime.capture(&source(), &identity, Want::Text) else {
        panic!("expected accept");
    };
    runtime.begin_pause();
    runtime.sink_mut().release_stall();
    assert!(ack(runtime.poll_pause()));
    match runtime.complete_accepted(&id) {
        CaptureOutcome::Gap(GapReason::Paused) => {}
        other => panic!("{other:?}"),
    }
    assert!(runtime.sink().is_empty());
}

#[test]
fn a_canceled_hold_does_not_block_capture_after_resume() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.adapter_mut().hold_next();
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Held
    ));
    runtime.begin_pause();
    assert!(ack(runtime.poll_pause()));
    reopen(&mut runtime);
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Submitted(_) => {}
        other => panic!("{other:?}"),
    }
    match runtime.late_callback() {
        CaptureOutcome::Denied(_) | CaptureOutcome::Gap(_) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_late_callback_does_not_steal_a_later_hold() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.adapter_mut().hold_next();
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Held
    ));
    runtime.begin_pause();
    assert!(ack(runtime.poll_pause()));
    reopen(&mut runtime);
    runtime.adapter_mut().hold_next();
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Held
    ));
    match runtime.late_callback() {
        CaptureOutcome::Denied(_) => {}
        other => panic!("{other:?}"),
    }
    assert!(
        runtime.accounts().reserved_bytes > 0,
        "late deny must not release the later hold"
    );
    match runtime.complete_held() {
        CaptureOutcome::Submitted(_) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.sink().count(), 1);
}

#[test]
fn resume_while_running_does_not_move_epochs() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    let epoch = runtime.gate().policy_epoch();
    runtime.resume().unwrap();
    assert_eq!(runtime.gate().policy_epoch(), epoch);
}

#[test]
fn a_failed_accepted_write_is_storage_blocked() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().stall(true);
    let CaptureOutcome::Accepted(id) = runtime.capture(&source(), &identity, Want::Text) else {
        panic!("expected accept");
    };
    match runtime.fail_accepted(&id) {
        CaptureOutcome::WriteFailed(failed) => assert_eq!(failed, id),
        other => panic!("{other:?}"),
    }
    runtime.sink_mut().stall(false);
    match runtime.retry_write(&id) {
        CaptureOutcome::Submitted(retried) => assert_eq!(retried, id),
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.sink().count(), 1);
}

#[test]
fn a_write_failure_after_pause_is_revoked() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().stall(true);
    let CaptureOutcome::Accepted(id) = runtime.capture(&source(), &identity, Want::Text) else {
        panic!("expected accept");
    };
    runtime.begin_pause();
    match runtime.fail_accepted(&id) {
        CaptureOutcome::Gap(GapReason::Paused) => {}
        other => panic!("{other:?}"),
    }
    assert!(ack(runtime.poll_pause()));
    match runtime.complete_accepted(&id) {
        CaptureOutcome::Gap(GapReason::AdapterUnavailable) => {}
        other => panic!("{other:?}"),
    }
    match runtime.retry_write(&id) {
        CaptureOutcome::Gap(GapReason::AdapterUnavailable) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_queued_pause_revoke_is_consumed_by_fail() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().stall(true);
    let CaptureOutcome::Accepted(id) = runtime.capture(&source(), &identity, Want::Text) else {
        panic!("expected accept");
    };
    runtime.begin_pause();
    runtime.sink_mut().release_stall();
    assert!(ack(runtime.poll_pause()));
    match runtime.fail_accepted(&id) {
        CaptureOutcome::Gap(GapReason::Paused) => {}
        other => panic!("{other:?}"),
    }
    match runtime.complete_accepted(&id) {
        CaptureOutcome::Gap(GapReason::AdapterUnavailable) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_failed_write_keeps_the_submission_id() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().fail_next_write();
    let CaptureOutcome::WriteFailed(failed) = runtime.capture(&source(), &identity, Want::Text)
    else {
        panic!("expected write failed");
    };
    match runtime.retry_write(&failed) {
        CaptureOutcome::Submitted(id) => assert_eq!(id, failed),
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.sink().count(), 1);
}

#[test]
fn fresh_retry_drops_the_synthetic_buffer_and_reacquires() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime
        .adapter_mut()
        .set_payload(approved_text("oldcandidate"));
    runtime.sink_mut().fail_next_write();
    let CaptureOutcome::WriteFailed(id) = runtime.capture(&source(), &identity, Want::Text) else {
        panic!("expected write failed");
    };
    assert!(runtime.accounts().reserved_bytes > 0);
    let fresh = approved_text("freshcandidate");
    runtime.adapter_mut().set_payload(fresh.clone());
    assert!(matches!(
        runtime.retry_capture(&id, &source(), &identity, Want::Text),
        CaptureOutcome::Submitted(retried) if retried == id
    ));
    assert_eq!(runtime.adapter().acquire_count(), 2);
    assert_eq!(runtime.sink().count(), 1);
    assert_eq!(runtime.sink().retained()[0].bytes, fresh);
    assert_eq!(runtime.accounts().reserved_bytes, 0);
}

#[test]
fn sink_failure_is_not_a_successful_pause() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().fail_pause_persist();
    let epoch = runtime.begin_pause();
    assert_eq!(
        runtime.poll_pause(),
        PausePoll::Failed {
            epoch,
            reason: PauseFailure::SinkFailed,
        }
    );
    assert!(runtime.sink().paused_flag().is_none());
}

#[test]
fn abandoning_a_stalled_barrier_is_not_a_successful_pause() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().stall(true);
    runtime.capture(&source(), &identity, Want::Text);
    let epoch = runtime.begin_pause();
    assert_eq!(runtime.poll_pause(), PausePoll::Pending { epoch });
    assert_eq!(
        runtime.abandon_pause(),
        PausePoll::Failed {
            epoch,
            reason: PauseFailure::NotQuiesced,
        }
    );
    assert!(runtime.sink().paused_flag().is_none());
}

#[test]
fn a_full_data_queue_cannot_block_pause() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    for _ in 0..MAX_HINTS {
        runtime
            .enqueue(source(), identity.clone(), Want::Text)
            .unwrap();
    }
    assert_eq!(
        runtime.enqueue(source(), identity.clone(), Want::Text),
        Err(GapReason::QueueFull)
    );
    assert_eq!(runtime.accounts().queue_full, 1);
    runtime.begin_pause();
    assert!(ack(runtime.poll_pause()));
    assert_eq!(runtime.accounts().queued, 0);
    assert_eq!(runtime.accounts().discarded, MAX_HINTS as u64);
}

#[test]
fn a_full_queue_drops_automatic_images_before_refusing_text() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    for i in 0..MAX_HINTS {
        runtime
            .enqueue(
                source_n(i as u16),
                identity.clone(),
                Want::Image(ImageCaptureMode::AutomaticNative),
            )
            .unwrap();
    }
    runtime
        .enqueue(source(), identity.clone(), Want::Text)
        .unwrap();
    assert_eq!(runtime.accounts().queued, MAX_HINTS);
    assert_eq!(runtime.accounts().discarded, 1);
    assert_eq!(runtime.accounts().queue_full, 0);
    assert_eq!(
        runtime.enqueue(
            source_n(0x51),
            identity.clone(),
            Want::Image(ImageCaptureMode::AutomaticNative)
        ),
        Err(GapReason::QueueFull)
    );
}

#[test]
fn queued_plus_in_flight_bytes_are_reserved_together() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime
        .adapter_mut()
        .set_payload_len(MAX_CANDIDATE_BYTES / 2 + 1);
    runtime.adapter_mut().hold_next();
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Held
    ));
    assert!(runtime.accounts().reserved_bytes > MAX_CANDIDATE_BYTES / 2);
    match runtime.capture(&source_n(0x50), &identity, Want::Text) {
        CaptureOutcome::Gap(GapReason::QueueFull) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.adapter().acquire_count(), 1);
    assert_eq!(runtime.accounts().admitted, 1);
    assert_eq!(runtime.accounts().in_flight, 1);
}

#[test]
fn a_payload_over_the_candidate_budget_never_reaches_admission() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime
        .adapter_mut()
        .set_payload_len(MAX_CANDIDATE_BYTES + 1);
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Gap(GapReason::QueueFull) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.accounts().admitted, 0);
    assert_eq!(runtime.adapter().acquire_count(), 0);
}

#[test]
fn text_in_flight_cap_counts_accepted_work() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().stall(true);
    for n in 1..=MAX_TEXT_IN_FLIGHT as u16 {
        assert!(matches!(
            runtime.capture(&source_n(n), &identity, Want::Text),
            CaptureOutcome::Accepted(_)
        ));
    }
    match runtime.capture(
        &source_n(MAX_TEXT_IN_FLIGHT as u16 + 1),
        &identity,
        Want::Text,
    ) {
        CaptureOutcome::Gap(GapReason::QueueFull) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.accounts().admitted, MAX_TEXT_IN_FLIGHT as u64);
    assert_eq!(runtime.accounts().in_flight, MAX_TEXT_IN_FLIGHT);
    runtime.begin_pause();
    runtime.sink_mut().release_stall();
    assert!(ack(runtime.poll_pause()));
}

#[test]
fn a_source_already_in_flight_cannot_start_another_read() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().stall(true);
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Accepted(_)
    ));
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Gap(GapReason::QueueFull) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.accounts().admitted, 1);
    assert_eq!(runtime.adapter().acquire_count(), 1);
}

#[test]
fn pause_is_not_recorded_as_queue_full() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().stall(true);
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Accepted(_)
    ));
    runtime.begin_pause();
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Denied(DenyReason::Paused) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.accounts().queue_full, 0);
}

#[test]
fn reviewed_images_are_not_submitted() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    match runtime.capture(
        &source(),
        &identity,
        Want::Image(ImageCaptureMode::Reviewed),
    ) {
        CaptureOutcome::Gap(GapReason::AdapterUnavailable) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.adapter().acquire_count(), 0);
    assert!(runtime.sink().is_empty());
    assert_eq!(runtime.accounts().admitted, 0);
}

#[test]
fn encoded_image_cap_is_separate_from_text() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().stall(true);
    for n in 1..=MAX_ENCODED_IMAGES as u16 {
        assert!(matches!(
            runtime.capture(
                &source_n(n),
                &identity,
                Want::Image(ImageCaptureMode::AutomaticNative)
            ),
            CaptureOutcome::Accepted(_)
        ));
    }
    match runtime.capture(
        &source_n(MAX_ENCODED_IMAGES as u16 + 1),
        &identity,
        Want::Image(ImageCaptureMode::AutomaticNative),
    ) {
        CaptureOutcome::Gap(GapReason::QueueFull) => {}
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        runtime.capture(&source_n(0x20), &identity, Want::Text),
        CaptureOutcome::Accepted(_)
    ));
}

#[test]
fn an_automatic_image_carries_payload_descriptors() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    match runtime.capture(
        &source(),
        &identity,
        Want::Image(ImageCaptureMode::AutomaticNative),
    ) {
        CaptureOutcome::Submitted(_) => {}
        other => panic!("{other:?}"),
    }
    let row = &runtime.sink().retained()[0];
    assert_eq!(row.identity, identity);
    assert_eq!(row.encoding, IMAGE_ENCODING);
    assert_eq!(row.projection_version, IMAGE_PROJECTION);
    assert_eq!(row.bytes.as_slice(), SYNTHETIC_PNG);
    assert!(row.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(row.modality, Modality::Image);
    assert_eq!(row.device, DeviceId::parse(SYNTHETIC_DEVICE).unwrap());
    assert_eq!(row.boot, BootId::parse(SYNTHETIC_BOOT).unwrap());
    assert_eq!(
        row.monotonic_end_ns,
        row.monotonic_start_ns.saturating_add(1)
    );
    assert!(row.wall_start_utc.ends_with('Z'));
    assert!(row.wall_end_utc.ends_with('Z'));
    assert_ne!(row.wall_start_utc, wall_utc(row.monotonic_start_ns));
    assert_eq!(
        row.keyed_digest,
        payload_digest(&row.workspace, Modality::Image, IMAGE_ENCODING, &row.bytes)
    );
}

#[test]
fn a_second_hold_does_not_overwrite_the_outstanding_callback() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.adapter_mut().hold_next();
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Held
    ));
    runtime.adapter_mut().hold_next();
    match runtime.capture(&source_n(0x51), &identity, Want::Text) {
        CaptureOutcome::Gap(GapReason::QueueFull) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.adapter().acquire_count(), 1);
    assert_eq!(runtime.accounts().admitted, 1);
}

#[test]
fn max_utf8_text_fits_inside_the_structured_cap() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime
        .adapter_mut()
        .set_payload(approved_text(&"a".repeat(MAX_TEXT_UTF8_BYTES)));
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Submitted(_) => {}
        other => panic!("{other:?}"),
    }
    let row = &runtime.sink().retained()[0];
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&row.bytes).unwrap()["blocks"][0]["text"]
            .as_str()
            .unwrap()
            .len(),
        MAX_TEXT_UTF8_BYTES
    );
}

#[test]
fn a_candidate_over_the_ticket_allowance_is_a_size_limit() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime
        .adapter_mut()
        .set_payload(approved_text(&"a".repeat(MAX_TEXT_UTF8_BYTES + 1)));
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Gap(GapReason::SizeLimit) => {}
        other => panic!("{other:?}"),
    }
    assert!(runtime.sink().is_empty());
    assert_eq!(runtime.adapter().acquire_count(), 1);
}

#[test]
fn malformed_approved_text_is_a_size_limit() {
    let identity = notes("w1");
    for payload in [b"not-json".to_vec(), b"{\"blocks\":[]}".to_vec()] {
        let mut runtime = ready(&identity);
        runtime.adapter_mut().set_payload(payload);
        match runtime.capture(&source(), &identity, Want::Text) {
            CaptureOutcome::Gap(GapReason::SizeLimit) => {}
            other => panic!("{other:?}"),
        }
        assert!(runtime.sink().is_empty());
        assert_eq!(runtime.adapter().acquire_count(), 1);
    }
}

#[test]
fn structured_payload_over_cap_is_a_size_limit() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime
        .adapter_mut()
        .set_payload_len(MAX_STRUCTURED_TEXT_BYTES + 1);
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Gap(GapReason::SizeLimit) => {}
        other => panic!("{other:?}"),
    }
    assert!(runtime.sink().is_empty());
    assert_eq!(runtime.adapter().acquire_count(), 1);
}

#[test]
fn an_image_over_the_input_pixel_cap_is_a_size_limit() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.adapter_mut().set_input_pixels(MAX_INPUT_PIXELS + 1);
    match runtime.capture(
        &source(),
        &identity,
        Want::Image(ImageCaptureMode::AutomaticNative),
    ) {
        CaptureOutcome::Gap(GapReason::SizeLimit) => {}
        other => panic!("{other:?}"),
    }
    assert!(runtime.sink().is_empty());
    assert!(runtime.adapter().payload_len() <= MAX_ENCODED_IMAGE_BYTES);
    assert_eq!(runtime.adapter().acquire_count(), 1);
}

#[test]
fn raw_plus_encoded_image_over_budget_is_queue_full() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.adapter_mut().set_input_pixels(MAX_INPUT_PIXELS);
    runtime
        .adapter_mut()
        .set_payload_len(MAX_ENCODED_IMAGE_BYTES);
    match runtime.capture(
        &source(),
        &identity,
        Want::Image(ImageCaptureMode::AutomaticNative),
    ) {
        CaptureOutcome::Gap(GapReason::QueueFull) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.adapter().acquire_count(), 0);
    assert_eq!(runtime.accounts().admitted, 0);
}

#[test]
fn retry_held_payloads_count_against_the_candidate_budget() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    let payload = approved_text(&"a".repeat(MAX_TEXT_UTF8_BYTES));
    let chunk = payload.len();
    runtime.adapter_mut().set_payload(payload);
    runtime.sink_mut().fail_next_write();
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::WriteFailed(_) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.accounts().reserved_bytes, chunk);
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Gap(GapReason::QueueFull) => {}
        other => panic!("{other:?}"),
    }
    match runtime.capture(&source_n(2), &identity, Want::Text) {
        CaptureOutcome::Submitted(_) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.accounts().reserved_bytes, chunk);
    assert_eq!(runtime.accounts().admitted, 2);
}

#[test]
fn a_stale_retry_does_not_pin_the_source() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().fail_next_write();
    let CaptureOutcome::WriteFailed(failed) = runtime.capture(&source(), &identity, Want::Text)
    else {
        panic!("expected write failed");
    };
    runtime.gate_mut().source_changed(&source());
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Submitted(_) => {}
        other => panic!("{other:?}"),
    }
    match runtime.retry_write(&failed) {
        CaptureOutcome::Gap(GapReason::AdapterUnavailable) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn retry_held_images_count_against_the_image_cap() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    for n in 1..=MAX_ENCODED_IMAGES as u16 {
        runtime.sink_mut().fail_next_write();
        match runtime.capture(
            &source_n(n),
            &identity,
            Want::Image(ImageCaptureMode::AutomaticNative),
        ) {
            CaptureOutcome::WriteFailed(_) => {}
            other => panic!("{n} {other:?}"),
        }
    }
    match runtime.capture(
        &source_n(MAX_ENCODED_IMAGES as u16 + 1),
        &identity,
        Want::Image(ImageCaptureMode::AutomaticNative),
    ) {
        CaptureOutcome::Gap(GapReason::QueueFull) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(runtime.accounts().admitted, MAX_ENCODED_IMAGES as u64);
}

#[test]
fn pause_drops_retry_held_payloads() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().fail_next_write();
    let CaptureOutcome::WriteFailed(failed) = runtime.capture(&source(), &identity, Want::Text)
    else {
        panic!("expected write failed");
    };
    assert!(runtime.accounts().reserved_bytes > 0);
    runtime.begin_pause();
    assert!(ack(runtime.poll_pause()));
    assert_eq!(runtime.accounts().reserved_bytes, 0);
    match runtime.retry_write(&failed) {
        CaptureOutcome::Gap(GapReason::AdapterUnavailable) => {}
        other => panic!("{other:?}"),
    }
    reopen(&mut runtime);
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Submitted(_) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn pause_drops_retry_held_payloads_even_while_stalled() {
    let identity = notes("w1");
    let mut runtime = ready(&identity);
    runtime.sink_mut().stall(true);
    runtime.sink_mut().fail_next_write();
    let CaptureOutcome::WriteFailed(failed) = runtime.capture(&source(), &identity, Want::Text)
    else {
        panic!("expected write failed");
    };
    assert!(runtime.accounts().reserved_bytes > 0);
    runtime.begin_pause();
    assert!(ack(runtime.poll_pause()));
    assert_eq!(runtime.accounts().reserved_bytes, 0);
    match runtime.retry_write(&failed) {
        CaptureOutcome::Gap(GapReason::AdapterUnavailable) => {}
        other => panic!("{other:?}"),
    }
    reopen(&mut runtime);
    match runtime.capture(&source(), &identity, Want::Text) {
        CaptureOutcome::Accepted(_) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn randomized_lifecycles_obey_the_pause_contract() {
    const SEED: u64 = 0x43_B2;
    const N: u32 = 2_000;
    let mut rng = XorShift(SEED);
    let mut acked = 0u32;
    let mut stalled = 0u32;
    let mut failed = 0u32;
    let mut queue_full = 0u32;
    let mut late_after_ack = 0u32;

    for scenario in 0..N {
        let identity = notes("w1");
        let mut runtime = ready(&identity);
        runtime
            .gate_mut()
            .enroll(source(), identity.clone(), epoch(7));
        let mut model = Model::default();
        for _ in 0..12 {
            match rng.pick(9) {
                0 => {
                    if runtime
                        .enqueue(source(), identity.clone(), Want::Text)
                        .is_err()
                    {
                        queue_full += 1;
                    }
                }
                1 => {
                    runtime.step();
                }
                2 => {
                    if rng.pick(4) == 0 {
                        runtime.adapter_mut().hold_next();
                    }
                    if rng.pick(5) == 0 {
                        runtime.sink_mut().stall(true);
                    }
                    let _ = runtime.capture(&source(), &identity, Want::Text);
                }
                3 => {
                    if matches!(model.pause, ModelPause::Running) {
                        if runtime.sink().in_flight_count() > 0 {
                            stalled += 1;
                        }
                        runtime.begin_pause();
                        model.pause = ModelPause::Draining;
                    }
                }
                4 => match runtime.poll_pause() {
                    PausePoll::Acknowledged { epoch } => {
                        if !matches!(model.pause, ModelPause::Acknowledged { .. }) {
                            acked += 1;
                            model.acks.push((epoch, runtime.sink().count()));
                            model.pause = ModelPause::Acknowledged { epoch };
                        }
                    }
                    PausePoll::Failed { .. } => {
                        failed += 1;
                        model.pause = ModelPause::Failed;
                    }
                    PausePoll::Pending { .. } | PausePoll::Idle => {}
                },
                5 => {
                    runtime.sink_mut().release_stall();
                    let id = runtime.sink().in_flight_ids().next().cloned();
                    if let Some(id) = id {
                        let _ = runtime.complete_accepted(&id);
                    }
                }
                6 => match runtime.late_callback() {
                    CaptureOutcome::Submitted(_) | CaptureOutcome::Accepted(_) => {
                        if matches!(model.pause, ModelPause::Acknowledged { .. }) {
                            panic!("scenario {scenario}: late retain after ack");
                        }
                    }
                    CaptureOutcome::Denied(_)
                    | CaptureOutcome::Gap(_)
                    | CaptureOutcome::Held
                    | CaptureOutcome::WriteFailed(_) => {
                        if matches!(model.pause, ModelPause::Acknowledged { .. }) {
                            late_after_ack += 1;
                        }
                    }
                },
                7 => {
                    let draining = matches!(model.pause, ModelPause::Draining);
                    match runtime.abandon_pause() {
                        PausePoll::Failed {
                            reason: PauseFailure::NotQuiesced,
                            ..
                        } => {
                            failed += 1;
                            if matches!(model.pause, ModelPause::Draining) {
                                model.pause = ModelPause::Failed;
                            }
                        }
                        PausePoll::Acknowledged { .. } if draining => {
                            panic!("scenario {scenario}: abandon became ack");
                        }
                        _ => {}
                    }
                }
                8 => {
                    if matches!(
                        model.pause,
                        ModelPause::Acknowledged { .. } | ModelPause::Failed
                    ) {
                        runtime.gate_mut().verify_session();
                        if runtime.resume().is_ok() {
                            model.pause = ModelPause::Running;
                        }
                    }
                }
                _ => unreachable!(),
            }
        }
        check_oracle(&runtime, &model, scenario);
    }

    assert!(acked >= 50, "acked={acked}");
    assert!(stalled >= 10, "stalled={stalled}");
    assert!(failed >= 10, "failed={failed}");
    assert!(queue_full >= 10, "queue_full={queue_full}");
    assert!(late_after_ack >= 5, "late_after_ack={late_after_ack}");
}

fn check_oracle(runtime: &CaptureRuntime, model: &Model, scenario: u32) {
    for (epoch, at) in &model.acks {
        for retained in runtime.sink().retained().iter().skip(*at) {
            assert!(
                retained.epochs.policy > *epoch,
                "scenario {scenario}: old-epoch commit after ack"
            );
        }
    }
    match model.pause {
        ModelPause::Acknowledged { epoch } => {
            assert_eq!(
                runtime.sink().paused_flag(),
                Some(epoch),
                "scenario {scenario}: ack without persist"
            );
        }
        ModelPause::Failed | ModelPause::Draining | ModelPause::Running => {
            assert!(
                runtime.sink().paused_flag().is_none(),
                "scenario {scenario}: pause flag set while not acknowledged"
            );
        }
    }
}

#[derive(Clone, Copy, Default)]
enum ModelPause {
    #[default]
    Running,
    Draining,
    Acknowledged {
        epoch: PolicyEpoch,
    },
    Failed,
}

#[derive(Default)]
struct Model {
    pause: ModelPause,
    acks: Vec<(PolicyEpoch, usize)>,
}

struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn pick(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}
