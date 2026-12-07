use super::*;
use crate::policy::admission::{ImageCaptureMode, TICKET_TTL_NS};
use crate::runtime::MAX_TRACKED_SUBMISSIONS;
use crate::runtime::adapter::approved_text;
use crate::runtime::sink::{DrainResult, Submission, SubmitResult};

fn setup(f: &Fixture) -> (Journal, SourceId, SourceIdentity) {
    let mut journal = f.create();
    let source = SourceId::parse("00000000-0000-4000-8000-000000000043").unwrap();
    let identity = SourceIdentity::Native {
        bundle_id: "com.fixture.notes".into(),
        process_instance_id: "p1".into(),
        window_token: "w1".into(),
    };
    let metadata = json!({"source_id":source.as_str(),"kind":"native","application":{"bundle_id":"com.fixture.notes","process_instance_id":"p1"},"identity_method":"native_process_window","source_token":"w1","approved_label":null,"approved_locator":null});
    journal
        .register_source(&workspace(), &source, &metadata)
        .unwrap();
    (journal, source, identity)
}

fn start<S: Sink>(sink: S, identity: &SourceIdentity) -> CaptureRuntime<S> {
    let mut runtime = CaptureRuntime::with_sink(ScriptedGate::admitting(), sink);
    runtime.adapter_mut().set_resolved(identity.clone());
    runtime.gate_mut().verify_session();
    runtime.resume().unwrap();
    runtime
}

fn fail_write(
    runtime: &mut CaptureRuntime<Journal>,
    source: &SourceId,
    identity: &SourceIdentity,
) -> SubmissionId {
    let CaptureOutcome::Accepted(id) = runtime.capture(source, identity, Want::Text) else {
        panic!("expected accepted candidate");
    };
    runtime.sink_mut().fault = Some(Fault {
        point: "before_commit",
        crash: false,
    });
    assert!(matches!(
        runtime.complete_accepted(&id),
        CaptureOutcome::WriteFailed(failed) if failed == id
    ));
    assert_eq!(runtime.accounts().reserved_bytes, 0);
    id
}

#[test]
fn durable_retry_reacquires_after_intake_and_commit_failures() {
    for intake_failure in [true, false] {
        let f = Fixture::new();
        let (journal, source, identity) = setup(&f);
        let mut runtime = start(journal, &identity);
        runtime
            .adapter_mut()
            .set_payload(approved_text("discardedretrycandidate"));
        let id = if intake_failure {
            runtime
                .sink()
                .db
                .execute("ALTER TABLE sources RENAME TO unavailable_sources", &[])
                .unwrap();
            let CaptureOutcome::WriteFailed(id) = runtime.capture(&source, &identity, Want::Text)
            else {
                panic!("expected intake storage failure");
            };
            runtime
                .sink()
                .db
                .execute("ALTER TABLE unavailable_sources RENAME TO sources", &[])
                .unwrap();
            id
        } else {
            fail_write(&mut runtime, &source, &identity)
        };
        assert_eq!(runtime.accounts().reserved_bytes, 0);
        assert_eq!(count(runtime.sink(), "observations"), 0);
        assert_eq!(count(runtime.sink(), "payloads"), 0);
        // Polling a consumed terminal outcome does not discard its retry key.
        assert!(matches!(
            runtime.complete_accepted(&id),
            CaptureOutcome::Gap(GapReason::AdapterUnavailable)
        ));
        runtime.gate_mut().set_now_ns(TICKET_TTL_NS + 1);
        runtime.gate_mut().source_changed(&source);
        runtime
            .adapter_mut()
            .set_payload(approved_text("freshretrycandidate"));
        runtime.adapter_mut().hold_next();
        assert!(matches!(
            runtime.retry_capture(&id, &source, &identity, Want::Text),
            CaptureOutcome::Held
        ));
        assert_eq!(runtime.adapter().acquire_count(), 2);
        assert!(matches!(
            runtime.complete_held(),
            CaptureOutcome::Accepted(retried) if retried == id
        ));
        let pending = &runtime.sink().pending[&id];
        assert_eq!(pending.monotonic_start_ns, TICKET_TTL_NS + 1);
        assert_eq!(
            pending.epochs.source,
            runtime.gate().source_epoch(&source).unwrap()
        );
        assert!(matches!(
            runtime.complete_accepted(&id),
            CaptureOutcome::Submitted(committed) if committed == id
        ));
        assert_eq!(count(runtime.sink(), "observations"), 1);
        assert_eq!(count(runtime.sink(), "payloads"), 1);
        assert_eq!(
            runtime
                .sink()
                .search(&workspace(), "freshretrycandidate", 10)
                .unwrap()
                .len(),
            1
        );
        assert!(
            runtime
                .sink()
                .search(&workspace(), "discardedretrycandidate", 10)
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            runtime.retry_capture(&id, &source, &identity, Want::Text),
            CaptureOutcome::Gap(GapReason::AdapterUnavailable)
        ));
        assert_eq!(runtime.adapter().acquire_count(), 2);
    }
}

#[test]
fn ambiguous_commit_ack_retries_the_same_id_without_another_observation() {
    let f = Fixture::new();
    let (journal, source, identity) = setup(&f);
    let mut runtime = start(AmbiguousAck { journal }, &identity);
    runtime
        .adapter_mut()
        .set_payload(approved_text("alreadydurablecandidate"));
    let CaptureOutcome::Accepted(id) = runtime.capture(&source, &identity, Want::Text) else {
        panic!("expected accepted candidate");
    };
    assert!(matches!(
        runtime.complete_accepted(&id),
        CaptureOutcome::WriteFailed(failed) if failed == id
    ));
    let first = runtime.sink().journal.timeline(&workspace(), 10).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(runtime.accounts().reserved_bytes, 0);
    runtime.gate_mut().set_now_ns(TICKET_TTL_NS + 1);
    runtime
        .adapter_mut()
        .set_payload(approved_text("reacquiredbutdeduplicated"));
    assert!(matches!(
        runtime.retry_capture(&id, &source, &identity, Want::Text),
        CaptureOutcome::Submitted(committed) if committed == id
    ));
    assert_eq!(runtime.adapter().acquire_count(), 2);
    let journal = &runtime.sink().journal;
    let after = journal.timeline(&workspace(), 10).unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(
        after[0].envelope["observation_id"],
        first[0].envelope["observation_id"]
    );
    assert_eq!(
        after[0].envelope["device_sequence"],
        first[0].envelope["device_sequence"]
    );
    assert_eq!(count(journal, "payloads"), 1);
    assert_eq!(count(journal, "observation_payloads"), 1);
    assert_eq!(
        journal
            .search(&workspace(), "alreadydurablecandidate", 10)
            .unwrap()
            .len(),
        1
    );
    assert!(
        journal
            .search(&workspace(), "reacquiredbutdeduplicated", 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn durable_retry_cannot_replay_expired_revoked_or_denied_authority() {
    let f = Fixture::new();
    let (journal, source, identity) = setup(&f);
    let mut runtime = start(journal, &identity);
    let id = fail_write(&mut runtime, &source, &identity);
    runtime.adapter_mut().hold_next();
    assert!(matches!(
        runtime.retry_capture(&id, &source, &identity, Want::Text),
        CaptureOutcome::Held
    ));
    assert!(matches!(
        runtime.retry_capture(&id, &source, &identity, Want::Text),
        CaptureOutcome::Gap(GapReason::AdapterUnavailable)
    ));
    runtime.gate_mut().set_now_ns(TICKET_TTL_NS + 1);
    assert!(matches!(
        runtime.complete_held(),
        CaptureOutcome::Denied(DenyReason::TicketExpired)
    ));
    assert!(matches!(
        runtime.retry_capture(&id, &source, &identity, Want::Text),
        CaptureOutcome::Gap(GapReason::AdapterUnavailable)
    ));
    assert_eq!(runtime.adapter().acquire_count(), 2);
    assert_eq!(runtime.accounts().reserved_bytes, 0);

    let CaptureOutcome::Accepted(id) = runtime.capture(&source, &identity, Want::Text) else {
        panic!("expected accepted candidate");
    };
    assert!(!runtime.discard_retry(&id));
    assert!(matches!(
        runtime.retry_capture(&id, &source, &identity, Want::Text),
        CaptureOutcome::Gap(GapReason::AdapterUnavailable)
    ));
    runtime.gate_mut().source_changed(&source);
    assert!(matches!(
        runtime.complete_accepted(&id),
        CaptureOutcome::Gap(GapReason::SourceChanged)
    ));
    assert!(matches!(
        runtime.retry_capture(&id, &source, &identity, Want::Text),
        CaptureOutcome::Gap(GapReason::AdapterUnavailable)
    ));
    assert_eq!(runtime.adapter().acquire_count(), 3);

    let id = fail_write(&mut runtime, &source, &identity);
    runtime.adapter_mut().hold_next();
    assert!(matches!(
        runtime.retry_capture(&id, &source, &identity, Want::Text),
        CaptureOutcome::Held
    ));
    runtime.begin_pause();
    assert!(matches!(
        runtime.poll_pause(),
        PausePoll::Acknowledged { .. }
    ));
    runtime.gate_mut().verify_session();
    runtime.resume().unwrap();
    assert!(matches!(runtime.late_callback(), CaptureOutcome::Denied(_)));
    assert!(matches!(
        runtime.retry_capture(&id, &source, &identity, Want::Text),
        CaptureOutcome::Gap(GapReason::AdapterUnavailable)
    ));
    assert_eq!(runtime.adapter().acquire_count(), 5);
    assert_eq!(runtime.accounts().reserved_bytes, 0);

    let id = fail_write(&mut runtime, &source, &identity);
    *runtime.gate_mut() = ScriptedGate::denying(DenyReason::NoGrant);
    assert!(matches!(
        runtime.retry_capture(&id, &source, &identity, Want::Text),
        CaptureOutcome::Denied(DenyReason::NoGrant)
    ));
    assert_eq!(runtime.adapter().acquire_count(), 6);
    assert_eq!(count(runtime.sink(), "observations"), 0);
    assert_eq!(count(runtime.sink(), "payloads"), 0);
}

#[test]
fn durable_retry_keys_preserve_scope_and_are_bounded_without_eviction() {
    let f = Fixture::new();
    let (journal, source, identity) = setup(&f);
    let mut runtime = start(journal, &identity);
    let ids: Vec<_> = (0..MAX_TRACKED_SUBMISSIONS)
        .map(|_| fail_write(&mut runtime, &source, &identity))
        .collect();
    let acquired = runtime.adapter().acquire_count();
    let unknown = SubmissionId::parse("00000000-0000-4000-8000-000000000099").unwrap();
    assert!(matches!(
        runtime.retry_capture(&unknown, &source, &identity, Want::Text),
        CaptureOutcome::Gap(GapReason::AdapterUnavailable)
    ));
    assert!(matches!(
        runtime.capture(&source, &identity, Want::Text),
        CaptureOutcome::Gap(GapReason::QueueFull)
    ));
    let other_source = SourceId::parse("00000000-0000-4000-8000-000000000044").unwrap();
    assert!(matches!(
        runtime.retry_capture(&ids[0], &other_source, &identity, Want::Text),
        CaptureOutcome::Gap(GapReason::SourceChanged)
    ));
    assert!(matches!(
        runtime.retry_capture(
            &ids[0],
            &source,
            &identity,
            Want::Image(ImageCaptureMode::AutomaticNative)
        ),
        CaptureOutcome::Gap(GapReason::SourceChanged)
    ));
    assert_eq!(runtime.adapter().acquire_count(), acquired);
    // The oldest id remains retryable even after the registry filled.
    assert!(matches!(
        runtime.retry_capture(&ids[0], &source, &identity, Want::Text),
        CaptureOutcome::Accepted(retried) if retried == ids[0]
    ));
    assert!(matches!(
        runtime.complete_accepted(&ids[0]),
        CaptureOutcome::Submitted(committed) if committed == ids[0]
    ));
    let last = fail_write(&mut runtime, &source, &identity);
    assert!(runtime.discard_retry(&ids[1]));
    assert!(!runtime.discard_retry(&ids[1]));
    assert!(matches!(
        runtime.retry_capture(&ids[1], &source, &identity, Want::Text),
        CaptureOutcome::Gap(GapReason::AdapterUnavailable)
    ));
    let _ = fail_write(&mut runtime, &source, &identity);
    runtime.begin_pause();
    assert!(matches!(
        runtime.poll_pause(),
        PausePoll::Acknowledged { .. }
    ));
    runtime.gate_mut().verify_session();
    runtime.resume().unwrap();
    assert!(matches!(
        runtime.retry_capture(&last, &source, &identity, Want::Text),
        CaptureOutcome::Gap(GapReason::AdapterUnavailable)
    ));
    assert!(matches!(
        runtime.capture(&source, &identity, Want::Text),
        CaptureOutcome::Accepted(_)
    ));
}

// Simulate a lost success acknowledgment without retaining a ticket or payload.
struct AmbiguousAck {
    journal: Journal,
}

impl Sink for AmbiguousAck {
    fn submit(
        &mut self,
        submission: Submission,
        live: Live<'_>,
    ) -> Result<SubmitResult, GapReason> {
        self.journal.submit(submission, live)
    }
    fn complete(&mut self, id: &SubmissionId, live: Live<'_>) -> DrainResult {
        match self.journal.complete(id, live) {
            DrainResult::Committed => DrainResult::WriteFailed,
            result => result,
        }
    }
    fn request_revoke_at_or_below(&mut self, epoch: PolicyEpoch) {
        self.journal.request_revoke_at_or_below(epoch);
    }
    fn quiesced(&self, epoch: PolicyEpoch) -> bool {
        self.journal.quiesced(epoch)
    }
    fn persist_pause(&mut self, epoch: PolicyEpoch) -> Result<(), GapReason> {
        self.journal.persist_pause(epoch)
    }
    fn persist_resume(&mut self) -> Result<(), GapReason> {
        self.journal.persist_resume()
    }
    fn paused_flag(&self) -> Option<PolicyEpoch> {
        self.journal.paused_flag()
    }
    fn in_flight_count(&self) -> usize {
        self.journal.in_flight_count()
    }
    fn has_in_flight(&self, source: &SourceId) -> bool {
        self.journal.has_in_flight(source)
    }
    fn text_in_flight(&self) -> usize {
        self.journal.text_in_flight()
    }
    fn image_in_flight(&self) -> usize {
        self.journal.image_in_flight()
    }
    fn in_flight_bytes(&self) -> usize {
        self.journal.in_flight_bytes()
    }
}
