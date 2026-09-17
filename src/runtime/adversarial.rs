//! Deterministic native race and fail-closed boundaries.
//! Hook: [`CaptureRuntime::revoke_uncommitted`]. Journal open refuses empty
//! and plaintext files; `Fault` points `index` and `delete` are injectable.

use std::fs::{self, File};
use std::io::Read;
use std::path::PathBuf;

use serde_json::json;
use zeroize::Zeroizing;

use crate::journal::{Forget, Journal};
use crate::policy::admission::{DenyReason, Want};
use crate::policy::authority::{Permissions, PolicyAuthority};
use crate::policy::clock::ManualClock;
use crate::policy::identity::SourceIdentity;
use crate::policy::ids::{GapReason, SourceId, WorkspaceId};
use crate::runtime::adapter::approved_text;
use crate::runtime::sink::TestSink;
use crate::runtime::{CaptureOutcome, CaptureRuntime};
use crate::storage::VerifiedCipher;

const BUNDLE: &str = "com.fixture.notes";
const CANARY: &str = "bra62boundarycanary";
const SOURCE: &str = "00000000-0000-4000-8000-000000000062";

fn source() -> SourceId {
    SourceId::parse(SOURCE).unwrap()
}

fn notes() -> SourceIdentity {
    SourceIdentity::Native {
        bundle_id: BUNDLE.into(),
        process_instance_id: "p1".into(),
        window_token: "w1".into(),
    }
}

fn grant_policy() -> String {
    json!({
        "schema_version": 1,
        "capture_enabled": true,
        "grants": [{
            "id": "fixture-notes-text",
            "workspace_id": "personal",
            "selector": {"kind": "native_app", "bundle_id": BUNDLE},
            "text": true
        }]
    })
    .to_string()
}

fn live_ready() -> CaptureRuntime<TestSink, PolicyAuthority<ManualClock>> {
    let identity = notes();
    let mut authority = PolicyAuthority::new(ManualClock::new(0));
    authority.activate_policy(&grant_policy()).unwrap();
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

struct JournalFixture {
    directory: PathBuf,
    cipher: VerifiedCipher,
    key: Zeroizing<[u8; 32]>,
}

impl JournalFixture {
    fn new() -> Self {
        let mut key = Zeroizing::new([0u8; 32]);
        File::open("/dev/urandom")
            .unwrap()
            .read_exact(key.as_mut_slice())
            .unwrap();
        Self {
            directory: fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(format!("fatfish-bra62-{}", random_leaf())),
            cipher: VerifiedCipher::test_fixture().unwrap(),
            key,
        }
    }

    fn journal(&self) -> Journal {
        let mut journal =
            Journal::open_with(&self.cipher, &self.directory, self.key.as_ref(), true).unwrap();
        journal
            .register_source(
                &WorkspaceId::parse("personal").unwrap(),
                &source(),
                &json!({
                    "source_id": SOURCE,
                    "kind": "native",
                    "application": {"bundle_id": BUNDLE, "process_instance_id": "p1"},
                    "identity_method": "native_process_window",
                    "source_token": "w1",
                    "approved_label": null,
                    "approved_locator": null
                }),
            )
            .unwrap();
        journal
    }
}

impl Drop for JournalFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn random_leaf() -> String {
    let mut bytes = [0u8; 8];
    File::open("/dev/urandom")
        .unwrap()
        .read_exact(&mut bytes)
        .unwrap();
    format!("{:x}", u64::from_le_bytes(bytes))
}

fn journal_runtime(journal: Journal) -> CaptureRuntime<Journal, PolicyAuthority<ManualClock>> {
    let identity = notes();
    let mut authority = PolicyAuthority::new(ManualClock::new(0));
    authority.activate_policy(&grant_policy()).unwrap();
    authority.set_permissions(Permissions {
        accessibility: true,
        screen_recording: false,
    });
    let mut runtime = CaptureRuntime::with_sink(authority, journal);
    runtime.adapter_mut().set_resolved(identity.clone());
    runtime.adapter_mut().set_payload(approved_text(CANARY));
    runtime.gate_mut().verify_session();
    runtime.resume().unwrap();
    runtime
}

#[test]
fn late_native_response_after_revoke_does_not_commit() {
    let identity = notes();
    let mut runtime = live_ready();
    runtime.adapter_mut().hold_next();
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Held
    ));
    runtime.revoke_uncommitted();
    assert!(matches!(
        runtime.late_callback(),
        CaptureOutcome::Denied(DenyReason::EpochChanged)
    ));
    assert!(runtime.sink().is_empty());
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Submitted(_)
    ));
    assert_eq!(runtime.sink().count(), 1);
}

#[test]
fn revoke_uncommitted_does_not_persist_pause() {
    let identity = notes();
    let mut runtime = live_ready();
    runtime
        .enqueue(source(), identity.clone(), Want::Text)
        .unwrap();
    runtime.revoke_uncommitted();
    assert!(runtime.sink().paused_flag().is_none());
    assert!(runtime.step().is_none());
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Submitted(_)
    ));
}

#[test]
fn restart_after_permission_change_stays_denied() {
    let fixture = JournalFixture::new();
    let identity = notes();
    let workspace = WorkspaceId::parse("personal").unwrap();
    let mut runtime = journal_runtime(fixture.journal());
    runtime.adapter_mut().hold_next();
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Held
    ));
    runtime.gate_mut().set_permissions(Permissions::default());
    runtime.revoke_uncommitted();
    assert!(matches!(
        runtime.late_callback(),
        CaptureOutcome::Denied(DenyReason::EpochChanged)
    ));
    drop(runtime);

    let journal = Journal::open_with(
        &fixture.cipher,
        &fixture.directory,
        fixture.key.as_ref(),
        false,
    )
    .unwrap();
    assert!(journal.is_paused());
    assert_eq!(journal.inspect(&workspace).unwrap().observations, 0);
    let mut runtime = CaptureRuntime::with_sink(PolicyAuthority::new(ManualClock::new(0)), journal);
    runtime.adapter_mut().set_resolved(identity.clone());
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Denied(DenyReason::Paused)
    ));
    assert_eq!(runtime.adapter().acquire_count(), 0);
    runtime.gate_mut().verify_session();
    runtime.resume().unwrap();
    runtime.gate_mut().activate_policy(&grant_policy()).unwrap();
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Denied(DenyReason::PermissionMissing)
    ));
    assert_eq!(runtime.adapter().acquire_count(), 0);
}

#[test]
fn forget_drops_queued_held_and_late_without_resurrection() {
    let fixture = JournalFixture::new();
    let identity = notes();
    let workspace = WorkspaceId::parse("personal").unwrap();
    let mut runtime = journal_runtime(fixture.journal());
    let CaptureOutcome::Accepted(id) = runtime.capture(&source(), &identity, Want::Text) else {
        panic!("expected accept");
    };
    assert!(matches!(
        runtime.complete_accepted(&id),
        CaptureOutcome::Submitted(_)
    ));
    assert_eq!(runtime.sink().inspect(&workspace).unwrap().observations, 1);
    runtime
        .enqueue(source(), identity.clone(), Want::Text)
        .unwrap();
    runtime.adapter_mut().hold_next();
    assert!(matches!(
        runtime.capture(&source(), &identity, Want::Text),
        CaptureOutcome::Held
    ));
    runtime.revoke_uncommitted();
    assert_eq!(
        runtime.sink_mut().forget(&Forget::All, || Ok(())).unwrap(),
        1
    );
    assert!(runtime.step().is_none());
    assert!(matches!(
        runtime.late_callback(),
        CaptureOutcome::Denied(DenyReason::EpochChanged)
    ));
    assert!(matches!(
        runtime.complete_held(),
        CaptureOutcome::Gap(GapReason::AdapterUnavailable)
    ));
    assert!(
        runtime
            .sink()
            .search(&workspace, CANARY, 10)
            .unwrap()
            .is_empty()
    );
    drop(runtime);
    let journal = Journal::open_with(
        &fixture.cipher,
        &fixture.directory,
        fixture.key.as_ref(),
        false,
    )
    .unwrap();
    assert!(journal.search(&workspace, CANARY, 10).unwrap().is_empty());
}
