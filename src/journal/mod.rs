//! Single-threaded encrypted journal. Stored provenance never grants capture authority.

mod intake;
mod keyed_probe;
mod model;
mod probe;
mod read;
mod runtime;
mod schema;
#[cfg(test)]
mod tests;

pub use keyed_probe::{exercise as keyed_probe, hold_close, hold_open, hold_sample};
pub use model::{Acceptance, Forget, Inspection, JournalSubmission, Outcome, Payload, Record};
pub use probe::exercise;

use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Instant;

use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::{Zeroize, Zeroizing};

use crate::policy::document::CompiledPolicy;
use crate::policy::epoch::{Epochs, PolicyEpoch};
use crate::policy::ids::{DeviceId, GapReason, Modality, SourceId, SubmissionId, WorkspaceId};
use crate::storage::{Cell, Connection, Param, VerifiedCipher};

const STORE_QUOTA: u64 = 8 * 1024 * 1024 * 1024;
const FREE_RESERVE: u64 = 2 * 1024 * 1024 * 1024;
const WAL_CEILING: u64 = 64 * 1024 * 1024;
const DIGEST_SCHEME_VERSION: i64 = 1;
const MAX_PENDING_GAPS: usize = 32;
const GAP_FLUSH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
const SCHEMA: &str = include_str!("../../contracts/m12/001_journal.sql");
const EXTENSION: &str = include_str!("maintenance.sql");
pub(crate) type Live<'a> = &'a dyn Fn(&SourceId, Epochs) -> Result<(), GapReason>;

pub struct Journal {
    db: Connection,
    directory: PathBuf,
    _lock: File,
    digest_key: Zeroizing<[u8; 32]>,
    owner_principal_id: String,
    pending: BTreeMap<SubmissionId, JournalSubmission>,
    outcomes: VecDeque<(SubmissionId, Outcome)>,
    pending_gaps: Vec<(DeviceId, GapReason, String)>,
    next_gap_flush: Instant,
    paused: bool,
    maintenance_failed: bool,
    revoked: u64,
    write_failed: u64,
    #[cfg(test)]
    fault: Option<Fault>,
}

impl Journal {
    pub fn create(library: &Path, directory: &Path, key: &[u8]) -> Result<Self, String> {
        let cipher = VerifiedCipher::load(library)?;
        Self::open_with(&cipher, directory, key, true)
    }

    pub fn open(library: &Path, directory: &Path, key: &[u8]) -> Result<Self, String> {
        let cipher = VerifiedCipher::load(library)?;
        Self::open_with(&cipher, directory, key, false)
    }

    pub(crate) fn open_with(
        cipher: &VerifiedCipher,
        directory: &Path,
        key: &[u8],
        create: bool,
    ) -> Result<Self, String> {
        if key.len() != 32 || !directory.is_absolute() {
            return Err("journal_key_or_path_invalid".into());
        }
        if create {
            DirBuilder::new()
                .mode(0o700)
                .create(directory)
                .map_err(|_| "journal_directory_must_be_new")?;
        } else if !fs::symlink_metadata(directory).is_ok_and(|m| m.is_dir()) {
            return Err("journal_missing_no_reset".into());
        }
        let directory = fs::canonicalize(directory).map_err(|_| "journal_directory_unavailable")?;
        let path = directory.join("journal.db");
        if create {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .map_err(|_| "journal_file_reservation_failed")?;
        } else {
            refuse_missing_or_empty_journal(&path)?;
        }
        let lock = match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(create)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(directory.join("writer.lock"))
        {
            Ok(lock) => lock,
            Err(_) => return Err("journal_file_unavailable_no_reset".into()),
        };
        // SAFETY: set FD_CLOEXEC so a lock-probe child cannot inherit this fd.
        unsafe {
            libc::fcntl(lock.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
        }
        // SAFETY: the file descriptor stays open for the journal's entire lifetime.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err("journal_writer_already_open".into());
        }
        if !create {
            refuse_plaintext_journal(&path)?;
        }
        let db = cipher.open(&path, key, false)?;
        let owner_principal_id = if create {
            let owner = random_id()?;
            transaction(&db, || {
                execute_script(&db, SCHEMA)?;
                execute_script(&db, EXTENSION)?;
                db.execute(
                    "INSERT INTO schema_meta VALUES('owner_principal_id', ?1)",
                    &[Param::Text(&owner)],
                )
            })?;
            owner
        } else {
            // There is no shipped version to upgrade yet. Never reinterpret an
            // illustrative v1 database or overwrite an interrupted initialization.
            if db.scalar(
                "SELECT value FROM schema_meta WHERE key='schema_version'",
                &[],
            )? != Cell::Text("2".into())
            {
                return Err("journal_schema_version_blocked".into());
            }
            db.query(
                "SELECT cleanup_pending FROM journal_maintenance WHERE singleton=1",
                &[],
            )?;
            match db.scalar(
                "SELECT value FROM schema_meta WHERE key='owner_principal_id'",
                &[],
            )? {
                Cell::Text(value) if (8..=128).contains(&value.len()) => value,
                _ => return Err("journal_schema_version_blocked".into()),
            }
        };
        runtime::stored_pause(&db)?;
        let digest_key = derive_key(key);
        let mut journal = Self {
            db,
            directory,
            _lock: lock,
            digest_key,
            owner_principal_id,
            pending: BTreeMap::new(),
            outcomes: VecDeque::new(),
            pending_gaps: Vec::new(),
            next_gap_flush: Instant::now(),
            // A failed resume may leave durable zero even if pause repair cannot write.
            // Every opened handle requires a fresh live resume; stored zero never grants it.
            paused: true,
            maintenance_failed: false,
            revoked: 0,
            write_failed: 0,
            #[cfg(test)]
            fault: None,
        };
        if journal.expire(&now_utc()).is_err() {
            // Authentication/version checks already succeeded. Keep recovery and
            // deletion available even when storage cannot complete maintenance.
            journal.paused = true;
            journal.write_failed += 1;
        }
        Ok(journal)
    }

    pub(crate) fn directory(&self) -> &Path {
        &self.directory
    }

    /// Trusted enrollment/control input, never called by a submission or a reader.
    pub fn register_source(
        &mut self,
        workspace: &WorkspaceId,
        source: &SourceId,
        approved_source: &Value,
    ) -> Result<(), String> {
        if approved_source["source_id"] != source.as_str() {
            return Err("source_registration_mismatch".into());
        }
        let kind = approved_source["kind"]
            .as_str()
            .ok_or("source_kind_missing")?;
        let encoded = Zeroizing::new(
            serde_json::to_string(approved_source).map_err(|_| "source_registration_invalid")?,
        );
        self.cancel_where(|s| s.source == *source);
        transaction(&self.db, || {
            self.db.execute(
                "INSERT INTO workspaces VALUES(?1,?1,?2) ON CONFLICT DO NOTHING",
                &[
                    Param::Text(workspace.as_str()),
                    Param::Text(&self.owner_principal_id),
                ],
            )?;
            self.db.execute("INSERT INTO sources VALUES(?1,?2,?3,?4) ON CONFLICT(source_id) DO UPDATE SET approved_identity_json=excluded.approved_identity_json WHERE sources.workspace_id=excluded.workspace_id AND sources.kind=excluded.kind",
                &[Param::Text(source.as_str()), Param::Text(workspace.as_str()), Param::Text(kind), Param::Text(&encoded)])?;
            self.check_scope(workspace, source, approved_source)?
                .then_some(())
                .ok_or_else(|| "journal_scope_mismatch".into())
        })
    }

    /// Trusted enrollment/control input. Only an activatable document is stored;
    /// provenance in this column never grants a live lease by itself.
    pub fn persist_policy(&mut self, json: &str) -> Result<(), String> {
        self.check_fault("persist")?;
        CompiledPolicy::compile(json).map_err(|_| "policy_not_activatable")?;
        transaction(&self.db, || {
            self.db.execute(
                "UPDATE control_state SET approved_policy_json=?1 WHERE singleton=1",
                &[Param::Text(json)],
            )?;
            match self.db.scalar(
                "SELECT approved_policy_json FROM control_state WHERE singleton=1",
                &[],
            )? {
                Cell::Text(stored) if stored == json => Ok(()),
                _ => Err("journal_control_write_not_applied".into()),
            }
        })
    }

    pub fn latest_source(&self, workspace: &WorkspaceId) -> Result<Option<SourceId>, String> {
        match self.db.scalar(
            "SELECT source_id FROM sources WHERE workspace_id=?1 ORDER BY rowid DESC LIMIT 1",
            &[Param::Text(workspace.as_str())],
        )? {
            Cell::Text(id) => Ok(Some(
                SourceId::parse(&id).map_err(|err| err.code().to_string())?,
            )),
            Cell::Null => Ok(None),
            _ => Err("journal_column_type".into()),
        }
    }

    #[cfg(test)]
    pub(crate) fn inject_storage_fault(&mut self, point: &'static str) {
        self.fault = Some(Fault {
            point,
            crash: false,
        });
    }

    pub fn approved_policy(&self) -> Result<String, String> {
        match self.db.scalar(
            "SELECT approved_policy_json FROM control_state WHERE singleton=1",
            &[],
        )? {
            Cell::Text(json) => Ok(json),
            _ => Err("journal_control_state_invalid".into()),
        }
    }

    pub fn source_registered(
        &self,
        workspace: &WorkspaceId,
        source: &SourceId,
    ) -> Result<bool, String> {
        Ok(self.approved_identity(workspace, source)?.is_some())
    }

    pub fn unregister_source(
        &mut self,
        workspace: &WorkspaceId,
        source: &SourceId,
    ) -> Result<(), String> {
        transaction(&self.db, || {
            self.db.execute(
                "DELETE FROM sources WHERE source_id=?1 AND workspace_id=?2",
                &[
                    Param::Text(source.as_str()),
                    Param::Text(workspace.as_str()),
                ],
            )?;
            Ok(())
        })
    }

    pub fn approved_identity(
        &self,
        workspace: &WorkspaceId,
        source: &SourceId,
    ) -> Result<Option<Value>, String> {
        let rows = Zeroizing::new(self.db.query(
            "SELECT approved_identity_json FROM sources WHERE source_id=?1 AND workspace_id=?2",
            &[
                Param::Text(source.as_str()),
                Param::Text(workspace.as_str()),
            ],
        )?);
        match rows.first().and_then(|row| row.first()) {
            Some(Cell::Text(json)) => Ok(Some(
                serde_json::from_str(json).map_err(|_| "stored_identity_invalid")?,
            )),
            None => Ok(None),
            Some(_) => Err("journal_column_type".into()),
        }
    }

    pub fn accept(&mut self, mut submission: JournalSubmission, live: Live<'_>) -> Acceptance {
        self.flush_gaps();
        let checked = self.validate_submission(&mut submission, live);
        if let Err(reason) = checked {
            if reason == GapReason::StorageBlocked {
                self.write_failed += 1;
                return Acceptance::Terminal(Outcome::WriteFailed);
            }
            // Rejected metadata is never used as the content of a gap.
            self.record_gap(&submission, reason);
            return Acceptance::Terminal(Outcome::RejectedBeforeAccept(reason));
        }
        match self.existing(&submission) {
            Ok(Some(id)) => {
                return Acceptance::Terminal(Outcome::Superseded { observation_id: id });
            }
            Err(_) => {
                self.write_failed += 1;
                return Acceptance::Terminal(Outcome::WriteFailed);
            }
            Ok(None) => {}
        }
        let image_fits = if submission.payloads.len() == 2 {
            match self.payload_budget_after_cleanup(&submission) {
                Ok(fits) => fits,
                Err(_) => {
                    self.write_failed += 1;
                    return Acceptance::Terminal(Outcome::WriteFailed);
                }
            }
        } else {
            true
        };
        if !image_fits {
            submission
                .payloads
                .retain(|payload| payload.modality == Modality::Text);
            let reps = submission.metadata["representations"]
                .as_array_mut()
                .expect("validated representations");
            for rep in reps.iter_mut().filter(|rep| rep["kind"] == "image") {
                model::erase_json(rep);
            }
            reps.retain(|rep| rep["kind"] == "text");
            submission.metadata["modality_status"]["image"] = json!("suppressed");
            submission.metadata["temporal_relation"] = json!("single_modality");
            submission.metadata["capture_group_id"] = Value::Null;
        }
        if self.pending.contains_key(&submission.id)
            || self.outcomes.iter().any(|(id, _)| id == &submission.id)
        {
            return Acceptance::Terminal(Outcome::RejectedBeforeAccept(GapReason::SourceChanged));
        }
        let bytes: usize = self.pending.values().map(JournalSubmission::byte_len).sum();
        let images = self
            .pending
            .values()
            .filter(|s| s.payloads.iter().any(|p| p.modality == Modality::Image))
            .count();
        if self.pending.len() + self.outcomes.len() >= 32
            || (images >= 2
                && submission
                    .payloads
                    .iter()
                    .any(|p| p.modality == Modality::Image))
            || bytes.saturating_add(submission.byte_len()) > 32 * 1024 * 1024
        {
            self.record_gap(&submission, GapReason::QueueFull);
            return Acceptance::Terminal(Outcome::RejectedBeforeAccept(GapReason::QueueFull));
        }
        let id = submission.id.clone();
        self.pending.insert(id.clone(), submission);
        Acceptance::Accepted(id)
    }

    pub fn commit_accepted(&mut self, id: &SubmissionId, live: Live<'_>) -> Option<Outcome> {
        if let Some(index) = self.outcomes.iter().position(|(pending, _)| pending == id) {
            return self.outcomes.remove(index).map(|(_, outcome)| outcome);
        }
        let submission = self.pending.remove(id)?;
        if self.paused {
            self.revoked += 1;
            self.record_gap(&submission, GapReason::Paused);
            return Some(Outcome::RevokedInFlight(GapReason::Paused));
        }
        if let Err(reason) = live(&submission.source, submission.epochs) {
            self.revoked += 1;
            self.record_gap(&submission, reason);
            return Some(Outcome::RevokedInFlight(reason));
        }
        let result = self.commit_transaction(&submission, live);
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(CommitError::Revoked(reason)) => {
                self.revoked += 1;
                self.record_gap(&submission, reason);
                Outcome::RevokedInFlight(reason)
            }
            Err(CommitError::Storage) => {
                self.write_failed += 1;
                self.record_gap(&submission, GapReason::StorageBlocked);
                Outcome::WriteFailed
            }
        };
        // `submission` owns zeroizing buffers, including failed/dropped modalities.
        drop(submission);
        Some(outcome)
    }

    fn commit_transaction(
        &mut self,
        submission: &JournalSubmission,
        live: Live<'_>,
    ) -> Result<Outcome, CommitError> {
        self.expire(&now_utc())?;
        self.ensure_capacity(self.new_payload_bytes(submission)?)?;
        self.db.execute("BEGIN IMMEDIATE", &[])?;
        let result = self.write_observation(submission, live);
        match result {
            Ok(value) => match self.db.execute("COMMIT", &[]) {
                Ok(()) => Ok(value),
                Err(_) => {
                    let _ = self.db.execute("ROLLBACK", &[]);
                    Err(CommitError::Storage)
                }
            },
            Err(error) => {
                let _ = self.db.execute("ROLLBACK", &[]);
                Err(error)
            }
        }
    }

    fn write_observation(
        &mut self,
        submission: &JournalSubmission,
        live: Live<'_>,
    ) -> Result<Outcome, CommitError> {
        if let Some(id) = self.existing(submission)? {
            return Ok(Outcome::Superseded { observation_id: id });
        }
        if !self.check_scope(
            &submission.workspace,
            &submission.source,
            &submission.metadata["source"],
        )? {
            return Err(CommitError::Revoked(GapReason::SourceChanged));
        }
        let sequence = integer(self.db.scalar(
            "SELECT next_device_sequence FROM control_state WHERE singleton=1",
            &[],
        )?)?;
        let next = sequence.checked_add(1).ok_or(CommitError::Storage)?;
        let observation = random_id()?;
        let mut envelope = model::SensitiveJson(submission.metadata.clone());
        envelope.0["observation_id"] = json!(observation);
        envelope.0["device_sequence"] = json!(sequence.to_string());
        envelope.0["authorization"]["class"] = json!("capture");
        let wall_end = canonical(&submission.wall_end_utc)?;
        let clock_domain = submission.metadata["time"]["clock_domain_id"]
            .as_str()
            .ok_or(CommitError::Storage)?
            .to_owned();
        for payload in &submission.payloads {
            let modality = modality_name(payload.modality);
            let payload_id = match self.existing_payload(&submission.workspace, payload)? {
                Some(id) => id,
                None => {
                    let digest = self.digest(&submission.workspace, payload);
                    let payload_id = random_id()?;
                    self.db.execute(
                        "INSERT INTO payloads VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                        &[
                            Param::Text(&payload_id),
                            Param::Text(submission.workspace.as_str()),
                            Param::Text(modality),
                            Param::Text(&payload.projection_version),
                            Param::Text(&payload.encoding),
                            Param::Integer(DIGEST_SCHEME_VERSION),
                            Param::Blob(&digest),
                            Param::Blob(&payload.bytes),
                            Param::Integer(payload.bytes.len() as i64),
                            Param::Text(&wall_end),
                        ],
                    )?;
                    if payload.modality == Modality::Text {
                        let body =
                            schema::text_body(&payload.bytes).map_err(|_| CommitError::Storage)?;
                        self.db.execute("INSERT INTO text_search(payload_id,workspace_id,body) VALUES(?1,?2,?3)",
                            &[Param::Text(&payload_id),Param::Text(submission.workspace.as_str()),Param::Text(&body)])?;
                        self.check_fault("index")?;
                    }
                    payload_id
                }
            };
            let representation = envelope.0["representations"]
                .as_array_mut()
                .ok_or(CommitError::Storage)?
                .iter_mut()
                .find(|r| r["kind"] == modality)
                .ok_or(CommitError::Storage)?;
            representation["payload_id"] = json!(payload_id);
            representation["representation_id"] = json!(random_id()?);
        }
        self.check_fault("after_payloads")?;
        schema::validate_envelope(&envelope.0).map_err(|_| CommitError::Storage)?;
        let serialized =
            Zeroizing::new(serde_json::to_string(&envelope.0).map_err(|_| CommitError::Storage)?);
        self.db.execute(
            "INSERT INTO observations VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
            &[
                Param::Text(&observation),
                Param::Text(submission.workspace.as_str()),
                Param::Text(submission.source.as_str()),
                Param::Text(submission.device.as_str()),
                Param::Integer(sequence),
                Param::Text(submission.boot.as_str()),
                Param::Text(submission.id.as_str()),
                Param::Integer(submission.epochs.policy.get() as i64),
                Param::Integer(submission.epochs.source.get() as i64),
                Param::Integer(submission.epochs.session.get() as i64),
                Param::Text(&canonical(&submission.wall_start_utc)?),
                Param::Text(&wall_end),
                Param::Integer(submission.monotonic_start_ns as i64),
                Param::Integer(submission.monotonic_end_ns as i64),
                Param::Text(&clock_domain),
                Param::Text(&serialized),
            ],
        )?;
        let representations = envelope.0["representations"]
            .as_array()
            .ok_or(CommitError::Storage)?;
        for representation in representations {
            let representation_id = json_text(&representation["representation_id"])?.to_owned();
            let modality = json_text(&representation["kind"])?.to_owned();
            let payload_id = json_text(&representation["payload_id"])?.to_owned();
            let time = &representation["time"];
            let wall_start = canonical(json_text(&time["wall_start"])?)?;
            let captured_end = canonical(json_text(&time["wall_end"])?)?;
            let monotonic_start = json_counter(&time["monotonic_start_ns"])?;
            let monotonic_end = json_counter(&time["monotonic_end_ns"])?;
            let captured_domain = json_text(&time["clock_domain_id"])?.to_owned();
            let expires = expiry(&wall_end, if modality == "text" { 30 } else { 7 })?;
            self.db.execute(
                "INSERT INTO observation_payloads VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                &[
                    Param::Text(&observation),
                    Param::Text(submission.workspace.as_str()),
                    Param::Text(&representation_id),
                    Param::Text(&modality),
                    Param::Text(&payload_id),
                    Param::Text(&wall_start),
                    Param::Text(&captured_end),
                    Param::Integer(monotonic_start),
                    Param::Integer(monotonic_end),
                    Param::Text(&captured_domain),
                    Param::Text(&expires),
                ],
            )?;
        }
        self.db.execute(
            "INSERT INTO observation_expiry VALUES(?1,?2)",
            &[
                Param::Text(&observation),
                Param::Text(&expiry(&wall_end, 30)?),
            ],
        )?;
        self.db.execute(
            "UPDATE control_state SET next_device_sequence=?1 WHERE singleton=1",
            &[Param::Integer(next)],
        )?;
        self.check_fault("before_commit")?;
        // Policy mutation and this transaction run on the same actor. The
        // validator is called after the writes, while BEGIN IMMEDIATE is held.
        live(&submission.source, submission.epochs).map_err(CommitError::Revoked)?;
        Ok(Outcome::Committed {
            observation_id: observation,
            device_sequence: sequence as u64,
        })
    }

    fn existing(&self, submission: &JournalSubmission) -> Result<Option<String>, String> {
        let rows = self.db.query("SELECT observation_id FROM observations WHERE workspace_id=?1 AND source_id=?2 AND adapter_submission_id=?3", &[Param::Text(submission.workspace.as_str()),Param::Text(submission.source.as_str()),Param::Text(submission.id.as_str())])?;
        rows.first()
            .map(|row| text(&row[0]).map(str::to_owned))
            .transpose()
    }

    fn check_scope(
        &self,
        workspace: &WorkspaceId,
        source: &SourceId,
        approved: &Value,
    ) -> Result<bool, String> {
        let rows = Zeroizing::new(self.db.query(
            "SELECT approved_identity_json FROM sources WHERE source_id=?1 AND workspace_id=?2",
            &[
                Param::Text(source.as_str()),
                Param::Text(workspace.as_str()),
            ],
        )?);
        let Some(stored) = rows.first().and_then(|r| r.first()) else {
            return Ok(false);
        };
        let value = model::SensitiveJson(
            serde_json::from_str(text(stored)?).map_err(|_| "stored_identity_invalid")?,
        );
        Ok(value.0 == *approved)
    }

    fn digest(&self, workspace: &WorkspaceId, payload: &Payload) -> [u8; 32] {
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(self.digest_key.as_ref())
            .expect("fixed HMAC key");
        for part in [
            workspace.as_str().as_bytes(),
            modality_name(payload.modality).as_bytes(),
            payload.projection_version.as_bytes(),
            payload.encoding.as_bytes(),
            payload.bytes.as_slice(),
        ] {
            mac.update(&(part.len() as u64).to_be_bytes());
            mac.update(part);
        }
        mac.finalize().into_bytes().into()
    }

    fn record_gap(&mut self, submission: &JournalSubmission, reason: GapReason) {
        self.queue_gap(&submission.device, reason);
        self.flush_gaps();
    }

    fn queue_gap(&mut self, device: &DeviceId, reason: GapReason) {
        if reason == GapReason::StorageBlocked {
            return;
        }
        if let Some((_, _, wall)) = self
            .pending_gaps
            .iter_mut()
            .find(|(id, gap, _)| id == device && *gap == reason)
        {
            *wall = canonical(&now_utc()).expect("current UTC date");
        } else if self.pending_gaps.len() < MAX_PENDING_GAPS {
            self.pending_gaps.push((
                device.clone(),
                reason,
                canonical(&now_utc()).expect("current UTC date"),
            ));
        }
    }

    fn flush_gaps(&mut self) {
        let now = Instant::now();
        if self.pending_gaps.is_empty() || now < self.next_gap_flush {
            return;
        }
        // Rate-limit failed checks too. Diagnostics never spend the control reserve.
        self.next_gap_flush = now + GAP_FLUSH_INTERVAL;
        let cutoff = expiry(&now_utc(), -7).expect("current UTC date");
        self.pending_gaps.retain(|(_, _, wall)| *wall > cutoff);
        if self.pending_gaps.is_empty() || self.ensure_capacity(0).is_err() {
            return;
        }
        let result = transaction(&self.db, || {
            for (device, reason, wall) in &self.pending_gaps {
                let reason = serde_json::to_value(reason).map_err(|_| "gap_reason_invalid")?;
                // One latest writer-time point per pair; no inferred continuous gap.
                self.db.execute(
                    "INSERT INTO coverage_gaps VALUES(?1,?2,?3,?3,?4,'all')",
                    &[
                        Param::Text(&random_id()?),
                        Param::Text(device.as_str()),
                        Param::Text(wall),
                        Param::Text(reason.as_str().ok_or("gap_reason_invalid")?),
                    ],
                )?;
            }
            Ok(())
        });
        if result.is_ok() {
            self.pending_gaps.clear();
        }
    }

    fn cancel_where(&mut self, matches: impl Fn(&JournalSubmission) -> bool) -> usize {
        let outcomes = self.revoke_pending(GapReason::SourceChanged, matches);
        let count = outcomes.len();
        self.outcomes.extend(outcomes);
        count
    }

    pub fn take_outcomes(&mut self) -> impl Iterator<Item = (SubmissionId, Outcome)> + '_ {
        self.outcomes.drain(..)
    }

    pub fn revoke_pending(
        &mut self,
        reason: GapReason,
        matches: impl Fn(&JournalSubmission) -> bool,
    ) -> Vec<(SubmissionId, Outcome)> {
        let ids: Vec<_> = self
            .pending
            .iter()
            .filter(|(_, s)| matches(s))
            .map(|(id, _)| id.clone())
            .collect();
        self.revoked += ids.len() as u64;
        ids.into_iter()
            .map(|id| {
                if let Some(submission) = self.pending.remove(&id) {
                    self.queue_gap(&submission.device, reason);
                }
                (id, Outcome::RevokedInFlight(reason))
            })
            .collect()
    }

    fn ensure_capacity(&mut self, incoming: u64) -> Result<(), String> {
        self.check_fault("capacity")?;
        let allowance = incoming.saturating_mul(4) + 1024 * 1024;
        let wal_tight = self.wal_len().saturating_add(allowance) >= WAL_CEILING;
        let quota_tight = !self.payload_budget(incoming)?;
        if wal_tight || quota_tight {
            if !self.checkpoint()? && wal_tight {
                return Err("journal_wal_reader_blocked".into());
            }
            if !self.payload_budget(incoming)? {
                return Err("journal_storage_reserve".into());
            }
        }
        Ok(())
    }

    fn wal_len(&self) -> u64 {
        fs::metadata(self.directory.join("journal.db-wal"))
            .map(|m| m.len())
            .unwrap_or(0)
    }

    fn existing_payload(
        &self,
        workspace: &WorkspaceId,
        payload: &Payload,
    ) -> Result<Option<String>, String> {
        let digest = self.digest(workspace, payload);
        let found = self.db.query("SELECT payload_id FROM payloads WHERE workspace_id=?1 AND modality=?2 AND projection_version=?3 AND encoding=?4 AND digest_scheme_version=?5 AND keyed_digest=?6",
            &[Param::Text(workspace.as_str()),Param::Text(modality_name(payload.modality)),Param::Text(&payload.projection_version),Param::Text(&payload.encoding),Param::Integer(DIGEST_SCHEME_VERSION),Param::Blob(&digest)])?;
        found
            .first()
            .map(|row| text(&row[0]).map(str::to_owned))
            .transpose()
    }

    fn new_payload_bytes(&self, submission: &JournalSubmission) -> Result<u64, String> {
        let mut incoming = 0;
        for payload in &submission.payloads {
            if self
                .existing_payload(&submission.workspace, payload)?
                .is_none()
            {
                incoming += payload.bytes.len() as u64;
            }
        }
        Ok(incoming)
    }

    fn payload_budget_after_cleanup(
        &mut self,
        submission: &JournalSubmission,
    ) -> Result<bool, String> {
        // Retention and reclaimable WAL take priority over suppressing evidence.
        self.expire(&now_utc())?;
        let incoming = self.new_payload_bytes(submission)?;
        if !self.payload_budget(incoming)? {
            self.checkpoint()?;
        }
        self.payload_budget(incoming)
    }

    fn payload_budget(&self, incoming: u64) -> Result<bool, String> {
        // Space for pages, indexes and WAL; control and deletion bypass this gate.
        let allowance = incoming.saturating_mul(4) + 1024 * 1024;
        let used = directory_bytes(&self.directory)?.saturating_sub(self.reusable_bytes()?);
        Ok(used.saturating_add(allowance) <= STORE_QUOTA
            && free_bytes(&self.directory)? >= FREE_RESERVE.saturating_add(allowance))
    }

    fn reusable_bytes(&self) -> Result<u64, String> {
        let pages = self.pragma_u64("PRAGMA freelist_count")?;
        let page_size = self.pragma_u64("PRAGMA page_size")?;
        let db = fs::metadata(self.directory.join("journal.db"))
            .map(|m| m.len())
            .unwrap_or(0);
        Ok(pages.saturating_mul(page_size).min(db))
    }

    fn pragma_u64(&self, sql: &'static str) -> Result<u64, String> {
        match self.db.scalar(sql, &[])? {
            Cell::Integer(value) if value >= 0 => Ok(value as u64),
            Cell::Text(value) => value.parse().map_err(|_| "journal_column_type".into()),
            Cell::Integer(_) | Cell::Blob(_) | Cell::Null => Err("journal_column_type".into()),
        }
    }

    fn check_fault(&mut self, point: &str) -> Result<(), String> {
        #[cfg(test)]
        if let Some(fault) = self.fault
            && fault.point == point
        {
            self.fault = None;
            if fault.crash {
                kill_test_process();
            }
            return Err("injected_storage_fault".into());
        }
        let _ = point;
        Ok(())
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        // SAFETY: this fd holds the exclusive writer lock for the journal lifetime.
        unsafe {
            libc::flock(self._lock.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

#[cfg(test)]
#[derive(Clone, Copy)]
struct Fault {
    point: &'static str,
    crash: bool,
}

#[cfg(test)]
fn kill_test_process() -> ! {
    // SAFETY: this test-only fault kills its own subprocess; SIGKILL creates no core dump.
    unsafe {
        libc::kill(libc::getpid(), libc::SIGKILL);
    }
    std::process::exit(74)
}

enum CommitError {
    Revoked(GapReason),
    Storage,
}
impl From<String> for CommitError {
    fn from(_: String) -> Self {
        Self::Storage
    }
}

/// Stat only. Opening the DB file would drop a live writer's POSIX locks.
fn refuse_missing_or_empty_journal(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|_| "journal_missing_no_reset")?;
    if !meta.is_file() || meta.len() == 0 {
        return Err("journal_missing_no_reset".into());
    }
    Ok(())
}

/// Call only when no live writer holds this store, or after taking `writer.lock`.
fn refuse_plaintext_journal(path: &Path) -> Result<(), String> {
    let mut header = [0u8; 16];
    let read = File::open(path)
        .and_then(|mut file| file.read(&mut header))
        .map_err(|_| "journal_file_unavailable_no_reset")?;
    if header[..read].starts_with(b"SQLite format 3") {
        return Err("journal_plaintext_refused".into());
    }
    Ok(())
}

fn derive_key(key: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(b"fatfish/journal/payload-digest/v1");
    Zeroizing::new(mac.finalize().into_bytes().into())
}

fn transaction<T>(db: &Connection, body: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    db.execute("BEGIN IMMEDIATE", &[])?;
    match body().and_then(|result| {
        db.execute("COMMIT", &[])?;
        Ok(result)
    }) {
        Ok(result) => Ok(result),
        Err(error) => {
            let _ = db.execute("ROLLBACK", &[]);
            Err(error)
        }
    }
}

fn execute_script(db: &Connection, sql: &str) -> Result<(), String> {
    let sql = sql
        .lines()
        .filter(|line| !line.trim_start().starts_with("--"))
        .collect::<Vec<_>>()
        .join("\n");
    for statement in sql.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        db.execute(statement, &[])?;
    }
    Ok(())
}

fn json_text(value: &Value) -> Result<&str, CommitError> {
    value.as_str().ok_or(CommitError::Storage)
}

fn json_counter(value: &Value) -> Result<i64, CommitError> {
    value
        .as_str()
        .and_then(|value| value.parse().ok())
        .ok_or(CommitError::Storage)
}

fn text(cell: &Cell) -> Result<&str, String> {
    match cell {
        Cell::Text(value) => Ok(value),
        _ => Err("journal_column_type".into()),
    }
}
fn integer(cell: Cell) -> Result<i64, String> {
    match cell {
        Cell::Integer(value) => Ok(value),
        _ => Err("journal_column_type".into()),
    }
}
fn modality_name(modality: Modality) -> &'static str {
    match modality {
        Modality::Text => "text",
        Modality::Image => "image",
    }
}
fn canonical(value: &str) -> Result<String, String> {
    let parsed = OffsetDateTime::parse(value, &Rfc3339)
        .map_err(|_| "journal_wall_time_invalid")?
        .to_offset(time::UtcOffset::UTC);
    Ok(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:09}Z",
        parsed.year(),
        u8::from(parsed.month()),
        parsed.day(),
        parsed.hour(),
        parsed.minute(),
        parsed.second(),
        parsed.nanosecond()
    ))
}
fn expiry(value: &str, days: i64) -> Result<String, String> {
    let parsed = OffsetDateTime::parse(value, &Rfc3339).map_err(|_| "journal_wall_time_invalid")?;
    let expires = parsed
        .checked_add(Duration::days(days))
        .ok_or("journal_expiry_overflow")?;
    canonical(
        &expires
            .format(&Rfc3339)
            .map_err(|_| "journal_expiry_overflow")?,
    )
}
fn now_utc() -> String {
    #[cfg(test)]
    return "2026-09-15T00:00:00.000000000Z".into();
    #[cfg(not(test))]
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .expect("current UTC date")
}
fn random_id() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|_| "os_randomness_unavailable")?;
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    ))
}
fn directory_bytes(directory: &Path) -> Result<u64, String> {
    fs::read_dir(directory)
        .map_err(|_| "journal_stat_failed")?
        .try_fold(0u64, |sum, entry| {
            let entry = entry.map_err(|_| "journal_stat_failed")?;
            let metadata = entry.metadata().map_err(|_| "journal_stat_failed")?;
            if !metadata.is_file() {
                return Err("journal_unexpected_directory_entry".into());
            }
            sum.checked_add(metadata.len())
                .ok_or_else(|| "journal_size_overflow".into())
        })
}
fn free_bytes(directory: &Path) -> Result<u64, String> {
    let path = std::ffi::CString::new(directory.as_os_str().as_encoded_bytes())
        .map_err(|_| "journal_path_invalid")?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: NUL-terminated path and writable stat output; read only on success.
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err("journal_stat_failed".into());
    }
    // SAFETY: statvfs initialized the output above.
    let stat = unsafe { stat.assume_init() };
    u64::try_from(u128::from(stat.f_bavail) * u128::from(stat.f_frsize))
        .map_err(|_| "journal_size_overflow".into())
}
