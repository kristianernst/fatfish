use super::*;

/// Soft WAL checkpoint threshold: once `journal.db-wal` reaches 4 MiB after a commit,
/// attempt a non-blocking `TRUNCATE` checkpoint so WAL stays bounded even while a
/// persistent RPC reader is open (idle between queries).
pub(super) const WAL_SOFT_CHECKPOINT_BYTES: u64 = 4 * 1024 * 1024;

impl Journal {
    pub(super) fn commit_transaction(
        &mut self,
        submission: &JournalSubmission,
    ) -> Result<Outcome, CommitError> {
        // In a batch, `begin_batch` already expired and reserved capacity for every item.
        let (begin, commit) = if self.batch {
            // Outside a transaction a savepoint would open and commit its own.
            if !self.batch_open() {
                return Err(CommitError::Storage);
            }
            ("SAVEPOINT item", "RELEASE item")
        } else {
            self.expire_if_due(&self.now())?;
            self.ensure_capacity(self.new_payload_bytes(submission)?)?;
            ("BEGIN IMMEDIATE", "COMMIT")
        };
        self.db.execute(begin, &[])?;
        let result = self.write_observation(submission);
        match result {
            Ok(value) => match self.db.execute(commit, &[]) {
                Ok(()) => {
                    if !self.batch {
                        self.maybe_soft_checkpoint();
                    }
                    Ok(value)
                }
                Err(error) => {
                    self.rollback_item();
                    Err(CommitError::StorageCause(error))
                }
            },
            Err(error) => {
                self.rollback_item();
                Err(error)
            }
        }
    }

    /// Undoes only this item: its savepoint in a batch, else its transaction.
    fn rollback_item(&self) {
        if self.batch {
            let _ = self.db.execute("ROLLBACK TO item", &[]);
            let _ = self.db.execute("RELEASE item", &[]);
        } else {
            let _ = self.db.execute("ROLLBACK", &[]);
        }
    }

    /// Opens one write transaction for a batch; `incoming` (its input size) sizes the one
    /// capacity check for all of it. Until `commit_batch`, each item commits as a savepoint
    /// inside it, so a failed item rolls back alone and nothing of the batch is durable
    /// before its one COMMIT.
    pub fn begin_batch(&mut self, incoming: u64) -> Result<(), String> {
        self.expire_if_due(&self.now())?;
        self.ensure_capacity(incoming)?;
        self.db.execute("BEGIN IMMEDIATE", &[])?;
        self.batch = true;
        self.batch_stored_image = false;
        Ok(())
    }

    /// Whether the batch transaction is still open. SQLite rolls it back by itself after
    /// some errors (SQLITE_FULL, SQLITE_IOERR).
    pub fn batch_open(&self) -> bool {
        !self.db.is_autocommit()
    }

    /// Commits the batch. On failure none of it is stored.
    pub fn commit_batch(&mut self) -> Result<(), String> {
        self.batch = false;
        let stored_image = std::mem::take(&mut self.batch_stored_image);
        let result = self
            .check_fault("batch_commit")
            .and_then(|()| self.db.execute("COMMIT", &[]));
        if result.is_err() {
            let _ = self.db.execute("ROLLBACK", &[]);
        } else {
            if stored_image {
                let _ = self.evict_image_ring(self.image_ring_cap);
            }
            self.maybe_soft_checkpoint();
        }
        self.flush_gaps();
        result
    }

    /// Best-effort non-blocking WAL truncate checkpoint when WAL size crosses 4 MiB.
    /// Ignores busy/locked results (with `busy_timeout=0`) so active readers never stall writers.
    pub(super) fn maybe_soft_checkpoint(&self) {
        if self.wal_len() >= WAL_SOFT_CHECKPOINT_BYTES {
            let _ = self.truncate_wal();
        }
    }

    /// Rolls back an open batch transaction cleanly and resets `batch` state.
    pub(crate) fn abort_batch(&mut self) {
        self.batch = false;
        self.batch_stored_image = false;
        let _ = self.db.execute("ROLLBACK", &[]);
    }

    fn write_observation(
        &mut self,
        submission: &JournalSubmission,
    ) -> Result<Outcome, CommitError> {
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
                    let dhash = match &payload.dhash {
                        Some(bytes) => Param::Blob(bytes),
                        None => Param::Null,
                    };
                    self.db.execute(
                        "INSERT INTO payloads(payload_id,workspace_id,modality,projection_version,encoding,digest_scheme_version,keyed_digest,data,encoded_bytes,created_at_utc,dhash) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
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
                            dhash,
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
        let wall_start = canonical(&submission.wall_start_utc)?;
        let obs_expires = expiry(&wall_end, TEXT_RETENTION_DAYS)?;
        let policy_epoch = json_counter(&envelope.0["authorization"]["policy_epoch"])?;
        let source_epoch = json_counter(&envelope.0["authorization"]["source_epoch"])?;
        let session_epoch = json_counter(&envelope.0["authorization"]["session_epoch"])?;
        let columns = compact::Columns {
            observation_id: &observation,
            workspace_id: submission.workspace.as_str(),
            source_id: submission.source.as_str(),
            device_id: submission.device.as_str(),
            device_sequence: sequence,
            boot_id: submission.boot.as_str(),
            adapter_submission_id: submission.id.as_str(),
            policy_epoch,
            source_epoch,
            session_epoch,
            wall_start_utc: &wall_start,
            wall_end_utc: &wall_end,
            monotonic_start_ns: submission.monotonic_start_ns as i64,
            monotonic_end_ns: submission.monotonic_end_ns as i64,
            clock_domain_id: &clock_domain,
        };
        let mut stored = model::SensitiveJson(envelope.0.clone());
        compact::compact(&mut stored.0, &columns);
        let serialized =
            Zeroizing::new(serde_json::to_string(&stored.0).map_err(|_| CommitError::Storage)?);
        compact::insert(
            &self.db,
            "observations",
            &columns,
            &serialized,
            &obs_expires,
        )?;
        let is_pinned_note_image = submission
            .appshot_meta
            .as_ref()
            .is_some_and(|meta| meta.pinned)
            && envelope.0["source"]["agent"]["feeder"].as_str() == Some(Feeder::Note.id());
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
            let retention_days = if modality == "text" || is_pinned_note_image {
                TEXT_RETENTION_DAYS
            } else {
                IMAGE_RETENTION_DAYS
            };
            let expires = expiry(&wall_end, retention_days)?;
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
        if let Some(meta) = &submission.appshot_meta {
            let pinned = i64::from(meta.pinned);
            match &meta.tiled_dhash {
                Some(dhash) => self.db.execute(
                    "INSERT INTO appshot_meta VALUES(?1,?2,?3)",
                    &[
                        Param::Text(&observation),
                        Param::Blob(dhash),
                        Param::Integer(pinned),
                    ],
                )?,
                None => self.db.execute(
                    "INSERT INTO appshot_meta VALUES(?1,NULL,?2)",
                    &[Param::Text(&observation), Param::Integer(pinned)],
                )?,
            }
        }
        self.db.execute(
            "UPDATE control_state SET next_device_sequence=?1 WHERE singleton=1",
            &[Param::Integer(next)],
        )?;
        self.check_fault("before_commit")?;
        Ok(Outcome::Committed {
            observation_id: observation,
            device_sequence: sequence as u64,
        })
    }

    pub(super) fn existing(
        &self,
        submission: &JournalSubmission,
    ) -> Result<Option<String>, String> {
        self.observation_for(&submission.workspace, &submission.source, &submission.id)
    }

    /// The stored observation for a source's submission id, if any.
    ///
    /// Note: intentionally queries only live `observations` (not forget tombstones) so manual
    /// re-ingest flows such as `engine::tests::init_ingest_search_forget_round_trip` preserve
    /// their exact contract. Background feeders check [`Self::is_tombstoned`] /
    /// [`Self::is_ref_tombstoned`] to avoid re-importing forgotten history within 30 days.
    pub fn observation_for(
        &self,
        workspace: &WorkspaceId,
        source: &SourceId,
        id: &SubmissionId,
    ) -> Result<Option<String>, String> {
        let rows = self.db.query("SELECT observation_id FROM observations WHERE workspace_id=?1 AND source_id=?2 AND adapter_submission_id=?3", &[Param::Text(workspace.as_str()),Param::Text(source.as_str()),Param::Text(id.as_str())])?;
        rows.first()
            .map(|row| text(&row[0]).map(str::to_owned))
            .transpose()
    }

    /// True when `(source, id)` has an active (unexpired) 30-day forget tombstone in `schema_meta`.
    /// Immediately treats `expires_at_utc <= now` as expired even before the hourly physical sweep.
    pub fn is_tombstoned(&self, source: &SourceId, id: &SubmissionId) -> Result<bool, String> {
        let now = canonical(&self.now())?;
        let key = evict::tombstone_key(source.as_str(), id.as_str());
        match self.db.scalar(
            "SELECT value FROM schema_meta WHERE key=?1",
            &[Param::Text(&key)],
        )? {
            Cell::Text(expires_at) => Ok(expires_at.as_str() > now.as_str()),
            Cell::Null => Ok(false),
            _ => Err("journal_column_type".into()),
        }
    }

    /// Convenience wrapper over [`Self::is_tombstoned`] for a feeder's external ref.
    pub fn is_ref_tombstoned(
        &self,
        source: &SourceId,
        feeder: Feeder,
        reference: &str,
    ) -> Result<bool, String> {
        let id = self.ref_submission_id(feeder, reference);
        self.is_tombstoned(source, &id)
    }

    /// Keyed permanent tombstone key in `schema_meta` for the normalized body of a `feed-markdown`
    /// section (`tombstone:mdbody:<source_id>:<32-hex>`). Stores zero plaintext in `schema_meta`.
    pub(crate) fn md_body_tombstone_key(&self, source_id: &str, text: &str) -> Option<String> {
        let body = markdown_tombstone_body(text);
        if body.is_empty() {
            return None;
        }
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(self.submission_key.as_ref())
            .expect("fixed HMAC key");
        for part in [b"mdbody".as_slice(), body.as_bytes()] {
            mac.update(&(part.len() as u64).to_be_bytes());
            mac.update(part);
        }
        let tag = mac.finalize().into_bytes();
        let hex: String = tag[..16].iter().map(|b| format!("{b:02x}")).collect();
        Some(format!(
            "{}mdbody:{source_id}:{hex}",
            evict::TOMBSTONE_PREFIX
        ))
    }

    /// True when the normalized body of a `feed-markdown` section has an active forget tombstone
    /// in `schema_meta` (suppressing re-import across file renames and heading edits).
    pub fn is_md_body_tombstoned(&self, source: &SourceId, text: &str) -> Result<bool, String> {
        let Some(key) = self.md_body_tombstone_key(source.as_str(), text) else {
            return Ok(false);
        };
        let now = canonical(&self.now())?;
        match self.db.scalar(
            "SELECT value FROM schema_meta WHERE key=?1",
            &[Param::Text(&key)],
        )? {
            Cell::Text(expires_at) => Ok(expires_at.as_str() > now.as_str()),
            Cell::Null => Ok(false),
            _ => Err("journal_column_type".into()),
        }
    }

    /// Keyed highest known revision number for a `feed-markdown` base ref (`schema_meta`),
    /// returning `0` when unseen. Survives 30-day expiry of earlier revisions and `Forget::All`
    /// while storing zero plaintext ref text in `schema_meta.key`.
    pub fn md_head(&self, source: &SourceId, base_ref: &str) -> Result<u32, String> {
        let id = self.ref_submission_id(Feeder::Note, base_ref);
        let key = format!("mdhead:{}:{}", source.as_str(), id.as_str());
        match self.db.scalar(
            "SELECT value FROM schema_meta WHERE key=?1",
            &[Param::Text(&key)],
        )? {
            Cell::Text(v) => v.parse::<u32>().map_err(|_| "journal_column_type".into()),
            Cell::Null => Ok(0),
            _ => Err("journal_column_type".into()),
        }
    }

    /// Monotonically advances `mdhead:<source>:<sub_id(base_ref)>` inside the caller's open
    /// write transaction.
    pub(crate) fn record_md_head_in_tx(
        &self,
        source: &SourceId,
        base_ref: &str,
        rev: u32,
    ) -> Result<(), String> {
        let current = self.md_head(source, base_ref)?;
        if rev <= current {
            return Ok(());
        }
        let id = self.ref_submission_id(Feeder::Note, base_ref);
        let key = format!("mdhead:{}:{}", source.as_str(), id.as_str());
        let encoded = rev.to_string();
        self.db.execute(
            "INSERT INTO schema_meta(key, value) VALUES(?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            &[Param::Text(&key), Param::Text(&encoded)],
        )
    }

    pub(super) fn check_scope(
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

    pub(super) fn digest(&self, workspace: &WorkspaceId, payload: &Payload) -> [u8; 32] {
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

    /// A keyed UUIDv8 for a feeder's ref: the same ref sent again dedupes as
    /// `Superseded`, and the id alone reveals nothing about the ref.
    pub fn ref_submission_id(&self, feeder: Feeder, reference: &str) -> SubmissionId {
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(self.submission_key.as_ref())
            .expect("fixed HMAC key");
        let feeder = feeder.id();
        for part in [feeder.as_bytes(), reference.as_bytes()] {
            mac.update(&(part.len() as u64).to_be_bytes());
            mac.update(part);
        }
        let mut id = [0u8; 16];
        id.copy_from_slice(&mac.finalize().into_bytes()[..16]);
        id[6] = (id[6] & 0x0f) | 0x80;
        id[8] = (id[8] & 0x3f) | 0x80;
        let h: String = id.iter().map(|b| format!("{b:02x}")).collect();
        let uuid = format!(
            "{}-{}-{}-{}-{}",
            &h[..8],
            &h[8..12],
            &h[12..16],
            &h[16..20],
            &h[20..]
        );
        SubmissionId::parse(&uuid).expect("uuid shape")
    }

    pub(super) fn record_gap(&mut self, submission: &JournalSubmission, reason: GapReason) {
        self.queue_gap(&submission.device, reason);
        self.flush_gaps();
    }

    fn queue_gap(&mut self, device: &DeviceId, reason: GapReason) {
        if reason == GapReason::StorageBlocked {
            return;
        }
        let now = canonical(&self.now()).expect("current UTC date");
        if let Some((_, _, wall)) = self
            .pending_gaps
            .iter_mut()
            .find(|(id, gap, _)| id == device && *gap == reason)
        {
            *wall = now;
        } else if self.pending_gaps.len() < MAX_PENDING_GAPS {
            self.pending_gaps.push((device.clone(), reason, now));
        }
    }

    pub(super) fn flush_gaps(&mut self) {
        let now = Instant::now();
        // Gaps flush in their own transaction, after the batch commits.
        if self.batch || self.pending_gaps.is_empty() || now < self.next_gap_flush {
            return;
        }
        // Rate-limit failed checks too. Diagnostics never spend the control reserve.
        self.next_gap_flush = now + GAP_FLUSH_INTERVAL;
        let cutoff = expiry(&self.now(), -7).expect("current UTC date");
        self.pending_gaps.retain(|(_, _, wall)| *wall > cutoff);
        if self.pending_gaps.is_empty() || self.ensure_capacity(0).is_err() {
            return;
        }
        let result = transaction(&self.db, || {
            for (device, reason, wall) in &self.pending_gaps {
                let reason = serde_json::to_value(reason).map_err(|_| "gap_reason_invalid")?;
                // One latest writer-time point per pair; no inferred continuous gap.
                self.db.execute(
                    "INSERT INTO coverage_gaps VALUES(?1,?2,?3,?3,?4,'all',NULL)",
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

    fn ensure_capacity(&mut self, incoming: u64) -> Result<(), String> {
        self.check_fault("capacity")?;
        let allowance = incoming.saturating_mul(4) + 1024 * 1024;
        let wal_tight = self.wal_len().saturating_add(allowance) >= wal_ceiling();
        let quota_tight = !self.payload_budget(incoming)?;
        if wal_tight || quota_tight {
            if quota_tight {
                let _ = self.expire(&self.now());
            }
            if !self.checkpoint()? && wal_tight {
                return Err("journal_wal_reader_blocked".into());
            }
            if !self.payload_budget(incoming)? {
                return Err("journal_storage_reserve".into());
            }
        }
        Ok(())
    }

    pub(super) fn wal_len(&self) -> u64 {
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

    pub(super) fn payload_budget_after_cleanup(
        &mut self,
        submission: &JournalSubmission,
    ) -> Result<bool, String> {
        // Retention and reclaimable WAL take priority over suppressing evidence.
        self.expire(&self.now())?;
        let incoming = self.new_payload_bytes(submission)?;
        if !self.payload_budget(incoming)? {
            self.checkpoint()?;
        }
        self.payload_budget(incoming)
    }

    pub(super) fn payload_budget(&self, incoming: u64) -> Result<bool, String> {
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

    pub(super) fn check_fault(&mut self, point: &str) -> Result<(), String> {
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
        #[cfg(test)]
        if let Some((at, hits)) = self.rollback.as_mut()
            && *at == point
        {
            *hits -= 1;
            if *hits == 0 {
                self.rollback = None;
                // Stands in for SQLite rolling the whole transaction back by itself.
                self.db.execute("ROLLBACK", &[])?;
                return Err("injected_sqlite_rollback".into());
            }
        }
        let _ = point;
        Ok(())
    }
}

/// Normalizes a Markdown section's text for content tombstoning so renaming a file OR
/// editing a section's ATX heading (`#`/`##`/`###`) does not resurrect forgotten body text.
/// Strips a single leading ATX heading line when non-empty body text follows; falls back to
/// the trimmed full text for heading-only or intro sections.
pub(crate) fn markdown_tombstone_body(text: &str) -> &str {
    let trimmed = text.trim();
    if let Some((first, rest)) = trimmed.split_once('\n') {
        let lead = first.trim_start();
        let hashes = lead.bytes().take_while(|&b| b == b'#').count();
        if (1..=3).contains(&hashes)
            && lead
                .as_bytes()
                .get(hashes)
                .is_some_and(|&b| b == b' ' || b == b'\t')
        {
            let body = rest.trim();
            if !body.is_empty() {
                return body;
            }
        }
    }
    trimmed
}
