use super::*;
use crate::policy::admission::Want;
use crate::policy::identity::SourceIdentity;
use crate::policy::scripted::ScriptedGate;
use crate::runtime::adapter::approved_text;
use crate::runtime::{CaptureOutcome, CaptureRuntime, PausePoll};
use sha2::Digest;

const CANARY: &str = "fatfishkeychainjournalcanary48";

/// Persistent synthetic fixture for separate Keychain-backed process launches.
/// The caller owns key acquisition; no key is generated, replaced or persisted here.
pub fn exercise(
    library: &Path,
    directory: &Path,
    key: &[u8],
    create: bool,
) -> Result<Value, String> {
    let cipher = VerifiedCipher::load(library)?;
    exercise_with(&cipher, directory, key, create)
}

pub(super) fn exercise_with(
    cipher: &VerifiedCipher,
    directory: &Path,
    key: &[u8],
    create: bool,
) -> Result<Value, String> {
    let mut journal = Journal::open_with(cipher, directory, key, create)?;
    let directory = journal.directory.clone();
    let workspace = WorkspaceId::parse("personal").map_err(|_| "fixture_identity")?;
    if create {
        let source = SourceId::parse("00000000-0000-4000-8000-000000000048")
            .map_err(|_| "fixture_identity")?;
        let identity = SourceIdentity::Native {
            bundle_id: "org.fatfish.synthetic".into(),
            process_instance_id: "sp03".into(),
            window_token: "fixture".into(),
        };
        journal.register_source(&workspace, &source, &json!({"source_id":source.as_str(),"kind":"native","application":{"bundle_id":"org.fatfish.synthetic","process_instance_id":"sp03"},"identity_method":"native_process_window","source_token":"fixture","approved_label":null,"approved_locator":null}))?;
        let mut runtime = CaptureRuntime::with_sink(ScriptedGate::admitting(), journal);
        runtime.adapter_mut().set_resolved(identity.clone());
        runtime.adapter_mut().set_payload(approved_text(CANARY));
        runtime.gate_mut().verify_session();
        runtime.resume().map_err(|_| "fixture_resume_failed")?;
        let CaptureOutcome::Accepted(id) = runtime.capture(&source, &identity, Want::Text) else {
            return Err("fixture_not_accepted".into());
        };
        if !matches!(runtime.complete_accepted(&id), CaptureOutcome::Submitted(_)) {
            return Err("fixture_not_committed".into());
        }
        check_record(runtime.sink(), &workspace)?;
        scan(&directory)?;
        runtime.begin_pause();
        if !matches!(runtime.poll_pause(), PausePoll::Acknowledged { .. }) {
            return Err("fixture_pause_failed".into());
        }
        drop(runtime);
    } else {
        check_record(&journal, &workspace)?;
        drop(journal);
    }
    let before = scan(&directory)?;
    let mut wrong = Zeroizing::new([0u8; 32]);
    wrong.copy_from_slice(key);
    wrong[0] ^= 1;
    if !matches!(Journal::open_with(cipher, &directory, wrong.as_ref(), false),
        Err(reason) if reason == "sqlite_query_26")
    {
        return Err("wrong_key_did_not_fail_with_notadb".into());
    }
    if before != scan(&directory)? {
        return Err("wrong_key_modified_journal".into());
    }
    let reopened = Journal::open_with(cipher, &directory, key, false)?;
    check_record(&reopened, &workspace)?;
    if !reopened.is_paused() {
        return Err("journal_reopen_not_paused".into());
    }
    drop(reopened);
    scan(&directory)?;
    Ok(json!({"spike":"SP-03","kind":"keyed_journal_fixture",
        "status":"SYNTHETIC_KEYED_JOURNAL_PASS","restart_mode":!create,
        "committed_observations":1,"correct_key_reopen":true,"restart_paused":true,
        "wrong_key":"SQLITE_NOTADB","files_unchanged_by_wrong_key":true,
        "fixture_files_plaintext_scan":"pass","capture_enabled":false,
        "physical_lock":"NOT_RUN","release_approved":false}))
}

fn check_record(journal: &Journal, workspace: &WorkspaceId) -> Result<(), String> {
    let records = journal.search(workspace, CANARY, 10)?;
    if journal.inspect(workspace)?.observations != 1
        || records.len() != 1
        || records[0].text.as_deref().map(|text| text.as_str()) != Some(CANARY)
    {
        return Err("journal_canary_roundtrip_failed".into());
    }
    Ok(())
}

fn scan(directory: &Path) -> Result<Vec<Vec<u8>>, String> {
    let mut hashes = Vec::new();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        match fs::read(directory.join(format!("journal.db{suffix}"))) {
            Ok(bytes) => {
                if bytes.starts_with(b"SQLite format 3\0")
                    || bytes
                        .windows(CANARY.len())
                        .any(|part| part == CANARY.as_bytes())
                {
                    return Err("plaintext_in_journal_fixture".into());
                }
                hashes.push(Sha256::digest(&bytes).to_vec());
            }
            Err(error) if !suffix.is_empty() && error.kind() == std::io::ErrorKind::NotFound => {
                hashes.push(Vec::new());
            }
            Err(_) => return Err("journal_fixture_scan_failed".into()),
        }
    }
    Ok(hashes)
}
