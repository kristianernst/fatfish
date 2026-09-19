use super::*;
use crate::policy::admission::Want;
use crate::policy::identity::SourceIdentity;
use crate::policy::scripted::ScriptedGate;
use crate::runtime::{CaptureOutcome, CaptureRuntime, PausePoll};

/// Drives the test inspector on synthetic input and emits counts/booleans only.
/// The new fixture directory is removed after the process-only key is released.
pub fn exercise(library: &Path, directory: &Path) -> Result<Value, String> {
    let cipher = VerifiedCipher::load(library)?;
    exercise_with(&cipher, directory)
}

pub(super) fn exercise_with(cipher: &VerifiedCipher, directory: &Path) -> Result<Value, String> {
    let mut key = Zeroizing::new([0u8; 32]);
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(key.as_mut_slice()))
        .map_err(|_| "os_randomness_unavailable")?;
    let mut journal = Journal::open_with(cipher, directory, key.as_ref(), true)?;
    let cleanup = FixtureDirectory(journal.directory.clone());
    let workspace = WorkspaceId::parse("personal").map_err(|_| "fixture_identity")?;
    let source =
        SourceId::parse("00000000-0000-4000-8000-000000000043").map_err(|_| "fixture_identity")?;
    let identity = SourceIdentity::Native {
        bundle_id: "com.fixture.notes".into(),
        process_instance_id: "p1".into(),
        window_token: "w1".into(),
    };
    journal.register_source(&workspace,&source,&json!({"source_id":source.as_str(),"kind":"native","application":{"bundle_id":"com.fixture.notes","process_instance_id":"p1"},"identity_method":"native_process_window","source_token":"w1","approved_label":null,"approved_locator":null}))?;
    let mut runtime = CaptureRuntime::with_sink(ScriptedGate::admitting(), journal);
    runtime.adapter_mut().set_resolved(identity.clone());
    runtime.gate_mut().verify_session();
    runtime.resume().map_err(|_| "fixture_resume_failed")?;
    let CaptureOutcome::Accepted(id) = runtime.capture(&source, &identity, Want::Text) else {
        return Err("fixture_not_accepted".into());
    };
    let accepted_not_visible = runtime.sink().inspect(&workspace)?.observations == 0;
    if !matches!(runtime.complete_accepted(&id), CaptureOutcome::Submitted(_)) {
        return Err("fixture_not_committed".into());
    }
    let records = runtime.sink().search(&workspace, "synthetic", 10)?;
    let inert_text = records.len() == 1
        && records[0]
            .text
            .as_deref()
            .is_some_and(|s| s.as_str() == "synthetic");
    drop(records);
    let CaptureOutcome::Accepted(id) = runtime.capture(&source, &identity, Want::Text) else {
        return Err("fixture_not_accepted".into());
    };
    runtime.begin_pause();
    let paused = matches!(runtime.poll_pause(), PausePoll::Acknowledged { .. });
    let revoked = matches!(
        runtime.complete_accepted(&id),
        CaptureOutcome::Gap(GapReason::Paused)
    );
    let observations = runtime.sink().inspect(&workspace)?.observations;
    drop(runtime);
    let mut journal = Journal::open_with(cipher, &cleanup.0, key.as_ref(), false)?;
    let restart_paused = journal.is_paused();
    let affected = journal.preview_forget(&Forget::All)?;
    // The synthetic runtime already crossed the pause barrier before closing.
    journal.forget(&Forget::All, || Ok(()))?;
    let deleted = journal.search(&workspace, "synthetic", 10)?.is_empty();
    drop(journal);
    drop(key);
    fs::remove_dir_all(&cleanup.0).map_err(|_| "fixture_cleanup_failed")?;
    drop(cleanup);
    if !(accepted_not_visible
        && inert_text
        && paused
        && revoked
        && restart_paused
        && deleted
        && observations == 1
        && affected == 1)
    {
        return Err("journal_inspector_oracle_failed".into());
    }
    Ok(
        json!({"milestone":"M1.2","kind":"test_inspector","status":"SYNTHETIC_JOURNAL_PASS","accepted_not_visible":true,"committed_observations":observations,"keyword_search_and_inert_text":true,"pause_revoked_accepted":true,"restart_paused":true,"forget_affected":affected,"deleted_search_absent":true,"fixture_removed":true,"run_class":"fake_acquisition","acquisition_type":"fake","content_type":"synthetic","capture_enabled":false,"live_ax":false,"live_screencapture":false,"native_gates":"NOT_ESTABLISHED","release_approved":false}),
    )
}

struct FixtureDirectory(PathBuf);
impl Drop for FixtureDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
