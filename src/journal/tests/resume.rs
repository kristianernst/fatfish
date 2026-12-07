use super::*;

fn identity() -> SourceIdentity {
    SourceIdentity::Native {
        bundle_id: "com.fixture.notes".into(),
        process_instance_id: "p1".into(),
        window_token: "w1".into(),
    }
}

fn source() -> SourceId {
    SourceId::parse("00000000-0000-4000-8000-000000000043").unwrap()
}

fn setup(fixture: &Fixture) -> CaptureRuntime<Journal> {
    let mut journal = fixture.create();
    let metadata = json!({"source_id":source().as_str(),"kind":"native","application":{"bundle_id":"com.fixture.notes","process_instance_id":"p1"},"identity_method":"native_process_window","source_token":"w1","approved_label":null,"approved_locator":null});
    journal
        .register_source(&workspace(), &source(), &metadata)
        .unwrap();
    // Stored epochs remain provenance, even when recovery repairs only the flag.
    journal.persist_pause(PolicyEpoch::MAX).unwrap();
    runtime(journal)
}

fn runtime(journal: Journal) -> CaptureRuntime<Journal> {
    let mut runtime = CaptureRuntime::with_sink(ScriptedGate::admitting(), journal);
    runtime.adapter_mut().set_resolved(identity());
    runtime
}

fn stored_pause(journal: &Journal) -> Cell {
    journal
        .db
        .scalar("SELECT paused FROM control_state WHERE singleton=1", &[])
        .unwrap()
}

fn commit_after_fresh_resume(runtime: &mut CaptureRuntime<Journal>) {
    assert!(matches!(
        runtime.capture(&source(), &identity(), Want::Text),
        CaptureOutcome::Denied(DenyReason::Paused)
    ));
    assert_eq!(runtime.resume(), Err(DenyReason::SessionUnverified));
    runtime.gate_mut().verify_session();
    assert!(matches!(
        runtime.capture(&source(), &identity(), Want::Text),
        CaptureOutcome::Denied(DenyReason::Paused)
    ));
    assert_eq!(runtime.adapter().acquire_count(), 0);
    runtime.resume().unwrap();
    assert!(!runtime.sink().is_paused());
    assert_eq!(stored_pause(runtime.sink()), Cell::Integer(0));
    let CaptureOutcome::Accepted(id) = runtime.capture(&source(), &identity(), Want::Text) else {
        panic!("fresh resume must allow an admitted capture");
    };
    assert!(matches!(
        runtime.complete_accepted(&id),
        CaptureOutcome::Submitted(committed) if committed == id
    ));
    assert_eq!(runtime.adapter().acquire_count(), 1);
}

#[test]
fn failed_resume_reasserts_pause_after_a_committed_zero() {
    for point in ["resume", "resume_after_commit"] {
        let fixture = Fixture::new();
        let mut capture = setup(&fixture);
        let epoch_before = capture
            .sink()
            .db
            .scalar(
                "SELECT policy_epoch FROM control_state WHERE singleton=1",
                &[],
            )
            .unwrap();
        capture.gate_mut().verify_session();
        capture.sink_mut().fault = Some(Fault {
            point,
            crash: false,
        });
        assert_eq!(capture.resume(), Err(DenyReason::StorageBlocked));
        assert!(capture.sink().fault.is_none());
        assert!(capture.sink().is_paused());
        assert!(!capture.gate().session_verified());
        assert_eq!(stored_pause(capture.sink()), Cell::Integer(1));
        assert_eq!(
            capture
                .sink()
                .db
                .scalar(
                    "SELECT policy_epoch FROM control_state WHERE singleton=1",
                    &[]
                )
                .unwrap(),
            epoch_before
        );
        assert!(matches!(
            capture.capture(&source(), &identity(), Want::Text),
            CaptureOutcome::Denied(DenyReason::Paused)
        ));
        assert_eq!(capture.adapter().acquire_count(), 0);
        drop(capture);

        let journal = fixture.reopen();
        assert!(journal.is_paused());
        assert_eq!(stored_pause(&journal), Cell::Integer(1));
        commit_after_fresh_resume(&mut runtime(journal));
    }
}

#[test]
fn failed_resume_repair_keeps_reopened_recovery_closed_even_with_stored_zero() {
    let fixture = Fixture::new();
    let mut capture = setup(&fixture);
    commit_after_fresh_resume(&mut capture);
    capture.begin_pause();
    assert!(matches!(
        capture.poll_pause(),
        PausePoll::Acknowledged { .. }
    ));
    capture.sink().db.execute(
        "CREATE TRIGGER block_pause_repair BEFORE UPDATE OF paused ON control_state WHEN NEW.paused=1 BEGIN SELECT RAISE(ABORT,'synthetic_pause_repair_failure'); END",
        &[],
    ).unwrap();
    capture.sink_mut().fault = Some(Fault {
        point: "resume_after_commit",
        crash: false,
    });
    capture.gate_mut().verify_session();
    assert_eq!(capture.resume(), Err(DenyReason::StorageBlocked));
    assert!(capture.sink().is_paused());
    // The real resume write committed; the independent SQLite trigger blocks repair.
    assert_eq!(stored_pause(capture.sink()), Cell::Integer(0));
    assert!(matches!(
        capture.capture(&source(), &identity(), Want::Text),
        CaptureOutcome::Denied(DenyReason::Paused)
    ));
    assert_eq!(capture.adapter().acquire_count(), 1);
    drop(capture);

    let mut journal = fixture.reopen();
    assert_eq!(stored_pause(&journal), Cell::Integer(0));
    assert!(journal.is_paused());
    assert!(journal.inspect(&workspace()).unwrap().paused);
    assert_eq!(journal.timeline(&workspace(), 10).unwrap().len(), 1);
    let submission = submitted(&journal, CANARY, "personal", DATE, false);
    assert_eq!(
        journal.accept(submission, &allow),
        Acceptance::Terminal(Outcome::RejectedBeforeAccept(GapReason::Paused))
    );
    assert_eq!(journal.forget(&Forget::All, || Ok(())).unwrap(), 1);
    assert_eq!(count(&journal, "observations"), 0);
    let mut capture = runtime(journal);
    assert!(matches!(
        capture.poll_pause(),
        PausePoll::Failed {
            reason: crate::runtime::PauseFailure::SinkFailed,
            ..
        }
    ));
    assert_eq!(stored_pause(capture.sink()), Cell::Integer(0));
    commit_after_fresh_resume(&mut capture);
}

#[test]
fn successful_resume_does_not_resume_capture_automatically_on_reopen() {
    let fixture = Fixture::new();
    let mut capture = setup(&fixture);
    commit_after_fresh_resume(&mut capture);
    assert_eq!(stored_pause(capture.sink()), Cell::Integer(0));
    drop(capture);

    let journal = fixture.reopen();
    assert_eq!(stored_pause(&journal), Cell::Integer(0));
    assert!(journal.is_paused());
    assert_eq!(journal.timeline(&workspace(), 10).unwrap().len(), 1);
    let mut capture = runtime(journal);
    assert!(matches!(
        capture.poll_pause(),
        PausePoll::Acknowledged { .. }
    ));
    assert_eq!(stored_pause(capture.sink()), Cell::Integer(1));
    commit_after_fresh_resume(&mut capture);
    assert_eq!(count(capture.sink(), "observations"), 2);
}

#[test]
fn missing_or_invalid_control_state_cannot_acknowledge_pause_or_resume() {
    for missing in [false, true] {
        let fixture = Fixture::new();
        let mut journal = fixture.create();
        if missing {
            journal
                .db
                .execute("DELETE FROM control_state", &[])
                .unwrap();
            assert_eq!(
                journal.persist_pause(PolicyEpoch::ZERO),
                Err(GapReason::StorageBlocked)
            );
            assert_eq!(journal.persist_resume(), Err(GapReason::StorageBlocked));
            assert!(journal.is_paused());
        } else {
            journal
                .db
                .execute("PRAGMA ignore_check_constraints=ON", &[])
                .unwrap();
            journal
                .db
                .execute("UPDATE control_state SET paused=2", &[])
                .unwrap();
        }
        drop(journal);
        assert!(
            Journal::open_with(
                &fixture.cipher,
                &fixture.directory,
                fixture.key.as_ref(),
                false
            )
            .is_err()
        );
    }
}

#[test]
fn synthetic_runtime_commits_aborts_pauses_and_stays_paused_on_restart() {
    let f = Fixture::new();
    let mut journal = f.create();
    let identity = SourceIdentity::Native {
        bundle_id: "com.fixture.notes".into(),
        process_instance_id: "p1".into(),
        window_token: "w1".into(),
    };
    let source = SourceId::parse("00000000-0000-4000-8000-000000000043").unwrap();
    let mut memory = CaptureRuntime::new(ScriptedGate::admitting());
    memory.adapter_mut().set_resolved(identity.clone());
    assert!(matches!(
        memory.capture(&source, &identity, Want::Text),
        CaptureOutcome::Submitted(_)
    ));
    let retained = &memory.sink().retained()[0];
    let source_metadata = json!({"source_id":source.as_str(),"kind":"native","application":{"bundle_id":"com.fixture.notes","process_instance_id":"p1"},"identity_method":"native_process_window","source_token":"w1","approved_label":null,"approved_locator":null});
    journal
        .register_source(&retained.workspace, &source, &source_metadata)
        .unwrap();
    let scope = retained.workspace.clone();
    let mut runtime = CaptureRuntime::with_sink(ScriptedGate::admitting(), journal);
    runtime.adapter_mut().set_resolved(identity.clone());
    assert!(matches!(
        runtime.capture(&source, &identity, Want::Text),
        CaptureOutcome::Denied(DenyReason::Paused)
    ));
    runtime.gate_mut().verify_session();
    runtime.resume().unwrap();
    let CaptureOutcome::Accepted(id) = runtime.capture(&source, &identity, Want::Text) else {
        panic!("journal submission not accepted");
    };
    assert_eq!(runtime.sink().inspect(&scope).unwrap().observations, 0);
    assert!(matches!(
        runtime.complete_accepted(&id),
        CaptureOutcome::Submitted(_)
    ));
    assert_eq!(runtime.sink().inspect(&scope).unwrap().observations, 1);
    let CaptureOutcome::Accepted(id) = runtime.capture(&source, &identity, Want::Text) else {
        panic!("journal submission not accepted");
    };
    runtime.begin_pause();
    assert!(matches!(
        runtime.poll_pause(),
        PausePoll::Acknowledged { .. }
    ));
    assert!(matches!(
        runtime.complete_accepted(&id),
        CaptureOutcome::Gap(GapReason::Paused)
    ));
    assert!(matches!(
        runtime.complete_accepted(&id),
        CaptureOutcome::Gap(GapReason::AdapterUnavailable)
    ));
    assert_eq!(runtime.sink().inspect(&scope).unwrap().observations, 1);
    drop(runtime);
    let journal = f.reopen();
    assert!(journal.is_paused());
    let mut runtime = CaptureRuntime::with_sink(ScriptedGate::admitting(), journal);
    runtime.adapter_mut().set_resolved(identity.clone());
    assert!(matches!(
        runtime.capture(&source, &identity, Want::Text),
        CaptureOutcome::Denied(DenyReason::Paused)
    ));
    assert_eq!(runtime.adapter().acquire_count(), 0);
}
