use super::*;
use crate::runtime::sink::{DrainResult, Sink, Submission, SubmitResult, payload_digest};

pub(super) fn stored_pause(db: &Connection) -> Result<bool, String> {
    match db.scalar("SELECT paused FROM control_state WHERE singleton=1", &[])? {
        Cell::Integer(0) => Ok(false),
        Cell::Integer(1) => Ok(true),
        _ => Err("journal_control_state_invalid".into()),
    }
}

fn stored_pause_state(db: &Connection) -> Result<(bool, i64), String> {
    let rows = db.query(
        "SELECT paused, policy_epoch FROM control_state WHERE singleton=1",
        &[],
    )?;
    match rows.as_slice() {
        [row] => match (&row[0], &row[1]) {
            (Cell::Integer(0), Cell::Integer(epoch)) => Ok((false, *epoch)),
            (Cell::Integer(1), Cell::Integer(epoch)) => Ok((true, *epoch)),
            _ => Err("journal_control_state_invalid".into()),
        },
        _ => Err("journal_control_state_invalid".into()),
    }
}

fn require_pause(db: &Connection, expected: bool) -> Result<(), String> {
    if stored_pause(db)? == expected {
        Ok(())
    } else {
        Err("journal_control_write_not_applied".into())
    }
}

impl Journal {
    fn runtime_submission(&self, mut s: Submission) -> Result<JournalSubmission, GapReason> {
        let result = (|| {
            let metadata = schema::from_runtime(&s).map_err(|_| GapReason::PolicyExcluded)?;
            if s.keyed_digest != payload_digest(&s.workspace, s.modality, s.encoding, &s.bytes) {
                return Err(GapReason::PolicyExcluded);
            }
            let payload = self.prepare_payload(
                &s.workspace,
                s.modality,
                s.encoding,
                s.projection_version,
                std::mem::take(&mut s.bytes),
            );
            Ok(JournalSubmission {
                id: s.id.clone(),
                workspace: s.workspace.clone(),
                source: s.source.clone(),
                epochs: s.epochs,
                device: s.device.clone(),
                boot: s.boot.clone(),
                wall_start_utc: s.wall_start_utc.clone(),
                wall_end_utc: s.wall_end_utc.clone(),
                monotonic_start_ns: s.monotonic_start_ns,
                monotonic_end_ns: s.monotonic_end_ns,
                retention: s.retention,
                metadata,
                payloads: vec![payload],
                appshot_meta: None,
            })
        })();
        s.bytes.zeroize();
        result
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }
    pub fn write_failed_count(&self) -> u64 {
        self.write_failed
    }
}

impl Sink for Journal {
    fn submit(
        &mut self,
        submission: Submission,
        live: Live<'_>,
    ) -> Result<SubmitResult, GapReason> {
        let id = submission.id.clone();
        let submission = self.runtime_submission(submission)?;
        match self.accept(submission, live) {
            Acceptance::Accepted(id) => Ok(SubmitResult::Accepted(id)),
            Acceptance::Terminal(Outcome::Superseded { .. }) => Ok(SubmitResult::Committed(id)),
            Acceptance::Terminal(Outcome::RejectedBeforeAccept(reason)) => Err(reason),
            _ => Err(GapReason::StorageBlocked),
        }
    }

    fn wall_now_ns(&self) -> u64 {
        self.clock
            .as_ref()
            .map_or_else(crate::runtime::sink::wall_now_ns, |c| c.wall_ns())
    }

    fn complete(&mut self, id: &SubmissionId, live: Live<'_>) -> DrainResult {
        match self.commit_accepted(id, live) {
            Some(Outcome::Committed { .. } | Outcome::Superseded { .. }) => DrainResult::Committed,
            Some(Outcome::RevokedInFlight(reason)) => DrainResult::Revoked(reason),
            Some(Outcome::WriteFailed) => DrainResult::WriteFailed,
            _ => DrainResult::Absent,
        }
    }

    fn request_revoke_at_or_below(&mut self, epoch: PolicyEpoch) {
        let outcomes = self.revoke_pending(GapReason::Paused, |s| s.epochs.policy <= epoch);
        self.outcomes.extend(outcomes);
    }
    fn quiesced(&self, epoch: PolicyEpoch) -> bool {
        // A transaction only exists during &mut self completion; control cannot
        // interleave on this actor. The remaining in-flight set is the predicate.
        self.pending.values().all(|s| s.epochs.policy > epoch)
    }
    fn persist_pause(&mut self, epoch: PolicyEpoch) -> Result<(), GapReason> {
        self.paused = true;
        if !self.quiesced(epoch) {
            return Err(GapReason::StorageBlocked);
        }
        self.check_fault("pause")
            .map_err(|_| GapReason::StorageBlocked)?;
        let target = epoch.get() as i64;
        if stored_pause_state(&self.db).map_err(|_| GapReason::StorageBlocked)? == (true, target) {
            return Ok(());
        }
        // Best-effort gap diagnostics cannot roll back the pause flag.
        transaction(&self.db, || {
            self.db.execute(
                "UPDATE control_state SET paused=1,policy_epoch=?1 WHERE singleton=1",
                &[Param::Integer(target)],
            )?;
            require_pause(&self.db, true)
        })
        .map_err(|_| GapReason::StorageBlocked)
    }
    fn persist_resume(&mut self) -> Result<(), GapReason> {
        self.paused = true;
        let result = (|| {
            if self.maintenance_failed {
                self.expire(&self.now())?;
            }
            self.check_fault("resume")?;
            if stored_pause(&self.db)? {
                transaction(&self.db, || {
                    self.db
                        .execute("UPDATE control_state SET paused=0 WHERE singleton=1", &[])?;
                    require_pause(&self.db, false)
                })?;
            }
            self.check_fault("resume_after_commit")
        })();
        if result.is_err() {
            // COMMIT can fail after durable zero. Reassert only the pause flag;
            // if this also fails, open_with still requires a fresh live resume.
            transaction(&self.db, || {
                self.db
                    .execute("UPDATE control_state SET paused=1 WHERE singleton=1", &[])?;
                require_pause(&self.db, true)
            })
            .map_err(|_| GapReason::StorageBlocked)?;
            return Err(GapReason::StorageBlocked);
        }
        self.paused = false;
        Ok(())
    }
    fn paused_flag(&self) -> Option<PolicyEpoch> {
        self.paused.then_some(PolicyEpoch::ZERO)
    }
    fn in_flight_count(&self) -> usize {
        self.pending.len()
    }
    fn has_in_flight(&self, source: &SourceId) -> bool {
        self.pending.values().any(|s| s.source == *source)
    }
    fn text_in_flight(&self) -> usize {
        self.pending
            .values()
            .filter(|s| s.payloads.iter().any(|p| p.modality == Modality::Text))
            .count()
    }
    fn image_in_flight(&self) -> usize {
        self.pending
            .values()
            .filter(|s| s.payloads.iter().any(|p| p.modality == Modality::Image))
            .count()
    }
    fn in_flight_bytes(&self) -> usize {
        self.pending.values().map(JournalSubmission::byte_len).sum()
    }
}
