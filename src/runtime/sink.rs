//! Journal sink boundary and its in-memory stand-in. Terminal outcomes follow
//! `contracts/journal-handoff.md` §3. The pause barrier waits on
//! [`Sink::quiesced`], never on a wall clock.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::journal::format_utc;
use crate::policy::epoch::{Epochs, PolicyEpoch};
use crate::policy::identity::SourceIdentity;
use crate::policy::ids::{
    BootId, DeviceId, GapReason, GrantId, Modality, RetentionClass, SourceId, SubmissionId,
    WorkspaceId,
};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use zeroize::Zeroize;

pub const TEXT_ENCODING: &str = "approved-text-json";
pub const TEXT_PROJECTION: &str = "synthetic-text/1";
pub const AX_TEXT_PROJECTION: &str = "ax-text/1";
pub const IMAGE_ENCODING: &str = "image/png";
pub const IMAGE_PROJECTION: &str = "synthetic-png/1";
pub const SYNTHETIC_DEVICE: &str = "00000000-0000-4000-8000-000000000001";
pub const SYNTHETIC_BOOT: &str = "00000000-0000-4000-8000-000000000003";

pub struct Submission {
    pub id: SubmissionId,
    pub workspace: WorkspaceId,
    pub source: SourceId,
    pub identity: SourceIdentity,
    pub epochs: Epochs,
    pub grants: Vec<GrantId>,
    pub retention: RetentionClass,
    pub device: DeviceId,
    pub boot: BootId,
    pub modality: Modality,
    pub encoding: &'static str,
    pub projection_version: &'static str,
    pub keyed_digest: [u8; 32],
    pub wall_start_utc: String,
    pub wall_end_utc: String,
    pub monotonic_start_ns: u64,
    pub monotonic_end_ns: u64,
    pub bytes: Vec<u8>,
    pub limits_reached: &'static [&'static str],
    pub item: Item,
}

/// An agent item's own ref (commit SHA, note id) and repo basename, for display
/// only. It rides in the encrypted envelope, so forget and expire take it too.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Item {
    reference: Option<String>,
    locator: Option<String>,
}

/// Why a ref, locator or `captured` time is refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Issue {
    TooLong,
    Empty,
    Control,
    Dots,
    Path,
    /// Not an RFC 3339 time in UTC (`Z`).
    Time,
    Future,
    /// Already past the text retention.
    Expired,
}

impl Issue {
    /// A ref (200 bytes) or, with `locator`, a locator (512 bytes, a basename).
    pub fn of(value: &str, locator: bool) -> Option<Self> {
        let path = value.contains(['/', '\\']);
        match value {
            _ if value.len() > if locator { 512 } else { 200 } => Some(Self::TooLong),
            "" => Some(Self::Empty),
            _ if value.contains(char::is_control) => Some(Self::Control),
            "." | ".." if locator => Some(Self::Dots),
            _ if locator && path => Some(Self::Path),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::TooLong => "field_too_long",
            _ => "field_invalid",
        }
    }
}

impl Item {
    /// Over a cap is refused, never truncated. Neither may be empty or hold a
    /// control character (C0, DEL, C1); a locator is a basename only.
    pub fn new(reference: Option<&str>, locator: Option<&str>) -> Result<Self, &'static str> {
        let issues = [
            reference.and_then(|r| Issue::of(r, false)),
            locator.and_then(|l| Issue::of(l, true)),
        ];
        if issues.contains(&Some(Issue::TooLong)) {
            return Err("field_too_long");
        }
        if let Some(issue) = issues.into_iter().flatten().next() {
            return Err(issue.code());
        }
        Ok(Self {
            reference: reference.map(str::to_owned),
            locator: locator.map(str::to_owned),
        })
    }

    pub fn reference(&self) -> Option<&str> {
        self.reference.as_deref()
    }

    pub(crate) fn json(&self) -> Option<serde_json::Value> {
        let mut item = serde_json::Map::new();
        if let Some(reference) = &self.reference {
            item.insert("ref".into(), reference.as_str().into());
        }
        if let Some(locator) = &self.locator {
            item.insert("locator".into(), locator.as_str().into());
        }
        (!item.is_empty()).then_some(item.into())
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum SubmitResult {
    Committed(SubmissionId),
    Accepted(SubmissionId),
}

#[derive(Debug, Eq, PartialEq)]
pub enum DrainResult {
    Committed,
    Revoked(GapReason),
    WriteFailed,
    Absent,
}

#[derive(Debug, Eq, PartialEq)]
pub enum FailResult {
    WriteFailed,
    Revoked,
    Absent,
}

/// The runtime owns the gate and sink in one actor. A durable sink must call
/// `live` inside its commit transaction, before making an observation durable.
/// `StorageBlocked` is a write failure; other submit errors are rejections.
pub trait Sink {
    fn submit(
        &mut self,
        submission: Submission,
        live: &dyn Fn(&SourceId, Epochs) -> Result<(), GapReason>,
    ) -> Result<SubmitResult, GapReason>;
    fn complete(
        &mut self,
        id: &SubmissionId,
        live: &dyn Fn(&SourceId, Epochs) -> Result<(), GapReason>,
    ) -> DrainResult;
    fn request_revoke_at_or_below(&mut self, epoch: PolicyEpoch);
    fn quiesced(&self, epoch: PolicyEpoch) -> bool;
    fn persist_pause(&mut self, epoch: PolicyEpoch) -> Result<(), GapReason>;
    fn persist_resume(&mut self) -> Result<(), GapReason>;
    fn paused_flag(&self) -> Option<PolicyEpoch>;
    fn in_flight_count(&self) -> usize;
    fn has_in_flight(&self, source: &SourceId) -> bool;
    fn text_in_flight(&self) -> usize;
    fn image_in_flight(&self) -> usize;
    fn in_flight_bytes(&self) -> usize;

    /// Only the synthetic sink retains failed payloads for retry tests.
    /// Durable sinks zeroize terminal failures and have nothing to discard.
    fn drop_stale_retries(&mut self, _live: &dyn Fn(&SourceId, Epochs) -> Result<(), GapReason>) {}

    /// Drop any synthetic retry buffer before fresh acquisition or discard.
    fn drop_retry(&mut self, _id: &SubmissionId) {}

    /// Wall time for capture stamps; a journal with an injected clock answers from it.
    fn wall_now_ns(&self) -> u64 {
        wall_now_ns()
    }
}

#[derive(Debug)]
pub struct Retained {
    pub id: SubmissionId,
    pub workspace: WorkspaceId,
    pub source: SourceId,
    pub identity: SourceIdentity,
    pub epochs: Epochs,
    pub grants: Vec<GrantId>,
    pub retention: RetentionClass,
    pub device: DeviceId,
    pub boot: BootId,
    pub modality: Modality,
    pub encoding: &'static str,
    pub projection_version: &'static str,
    pub keyed_digest: [u8; 32],
    pub wall_start_utc: String,
    pub wall_end_utc: String,
    pub monotonic_start_ns: u64,
    pub monotonic_end_ns: u64,
    pub bytes: Vec<u8>,
}

impl Drop for Retained {
    fn drop(&mut self) {
        self.bytes.zeroize();
    }
}

struct InFlight {
    workspace: WorkspaceId,
    source: SourceId,
    identity: SourceIdentity,
    epochs: Epochs,
    grants: Vec<GrantId>,
    retention: RetentionClass,
    device: DeviceId,
    boot: BootId,
    modality: Modality,
    encoding: &'static str,
    projection_version: &'static str,
    keyed_digest: [u8; 32],
    wall_start_utc: String,
    wall_end_utc: String,
    monotonic_start_ns: u64,
    monotonic_end_ns: u64,
    bytes: Vec<u8>,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.bytes.zeroize();
    }
}

/// In-memory test sink. It deliberately retains write-failed payloads for the
/// synthetic retry tests; durable sinks must zeroize them on terminal failure.
#[derive(Default)]
pub struct TestSink {
    in_flight: BTreeMap<SubmissionId, InFlight>,
    retained: Vec<Retained>,
    stall: bool,
    fail_write: bool,
    fail_pause: bool,
    fail_resume: bool,
    revoke_at: Option<PolicyEpoch>,
    paused_flag: Option<PolicyEpoch>,
    open_txn: bool,
    revoked: u64,
    write_failed: u64,
    revoked_ids: BTreeSet<SubmissionId>,
    failed: BTreeMap<SubmissionId, InFlight>,
}

impl TestSink {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stall(&mut self, stall: bool) {
        self.stall = stall;
    }

    pub fn fail_next_write(&mut self) {
        self.fail_write = true;
    }

    pub fn fail_pause_persist(&mut self) {
        self.fail_pause = true;
    }

    pub fn fail_resume_persist(&mut self) {
        self.fail_resume = true;
    }

    /// Accept. Commit immediately unless stalled. A write failure is not a
    /// commit. The runtime-owned `submission.id` is allocated before this
    /// call so `write_failed` can retry the same identity.
    pub fn submit(
        &mut self,
        submission: Submission,
        live: &dyn Fn(&SourceId, Epochs) -> Result<(), GapReason>,
    ) -> Result<SubmitResult, GapReason> {
        let id = submission.id.clone();
        let flight = inflight(submission);
        live(&flight.source, flight.epochs)?;
        if self.should_revoke(&flight.epochs) {
            self.revoked += 1;
            return Err(GapReason::Paused);
        }
        if self.fail_write {
            self.fail_write = false;
            self.write_failed += 1;
            self.failed.insert(id.clone(), flight);
            return Err(GapReason::StorageBlocked);
        }
        self.finish_submit(id, flight, live)
    }

    pub fn retry(&mut self, id: &SubmissionId) -> Result<SubmitResult, GapReason> {
        let Some(flight) = self.failed.remove(id) else {
            return Err(GapReason::AdapterUnavailable);
        };
        if self.should_revoke(&flight.epochs) {
            self.revoked += 1;
            return Err(GapReason::Paused);
        }
        if self.fail_write {
            self.fail_write = false;
            self.write_failed += 1;
            self.failed.insert(id.clone(), flight);
            return Err(GapReason::StorageBlocked);
        }
        self.finish_submit(id.clone(), flight, &|_, _| Ok(()))
    }

    pub fn retryable(&self, id: &SubmissionId) -> Option<(SourceId, Epochs)> {
        self.failed
            .get(id)
            .map(|flight| (flight.source.clone(), flight.epochs))
    }

    pub fn drop_retry(&mut self, id: &SubmissionId) {
        self.failed.remove(id);
    }

    pub fn drop_stale_retries(&mut self, live: impl Fn(&SourceId, Epochs) -> bool) {
        let stale: Vec<SubmissionId> = self
            .failed
            .iter()
            .filter(|(_, flight)| !live(&flight.source, flight.epochs))
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            self.failed.remove(&id);
        }
    }

    pub fn complete(
        &mut self,
        id: &SubmissionId,
        live: &dyn Fn(&SourceId, Epochs) -> Result<(), GapReason>,
    ) -> DrainResult {
        if self.revoked_ids.remove(id) {
            return DrainResult::Revoked(GapReason::Paused);
        }
        let Some(flight) = self.in_flight.remove(id) else {
            return DrainResult::Absent;
        };
        if self.should_revoke(&flight.epochs) {
            self.revoked += 1;
            return DrainResult::Revoked(GapReason::Paused);
        }
        self.open_txn = true;
        let result = match live(&flight.source, flight.epochs) {
            Ok(()) if self.fail_write => {
                self.fail_write = false;
                self.write_failed += 1;
                self.failed.insert(id.clone(), flight);
                DrainResult::WriteFailed
            }
            Ok(()) => {
                self.commit(id.clone(), flight);
                DrainResult::Committed
            }
            Err(reason) => {
                self.revoked += 1;
                DrainResult::Revoked(reason)
            }
        };
        self.open_txn = false;
        result
    }

    pub fn pending(&self, id: &SubmissionId) -> Option<(SourceId, Epochs)> {
        self.in_flight
            .get(id)
            .map(|flight| (flight.source.clone(), flight.epochs))
    }

    /// Drop accepted work whose outcome the runtime already reported.
    pub fn abort(&mut self, id: &SubmissionId) -> bool {
        match self.in_flight.remove(id) {
            Some(_) => {
                self.revoked += 1;
                true
            }
            None => false,
        }
    }

    pub fn fail(&mut self, id: &SubmissionId) -> FailResult {
        if self.revoked_ids.remove(id) {
            return FailResult::Revoked;
        }
        match self.in_flight.remove(id) {
            Some(flight) if self.should_revoke(&flight.epochs) => {
                self.revoked += 1;
                FailResult::Revoked
            }
            Some(flight) => {
                self.write_failed += 1;
                self.failed.insert(id.clone(), flight);
                FailResult::WriteFailed
            }
            None => FailResult::Absent,
        }
    }

    /// Short-circuit accepted work at or below `epoch` to `revoked_in_flight`
    /// unless the sink is stalled — then those revokes wait for
    /// [`Self::release_stall`]. Retry-held failures are already terminal and
    /// are dropped immediately so they cannot pin capacity past acknowledge.
    pub fn request_revoke_at_or_below(&mut self, epoch: PolicyEpoch) {
        self.revoke_at = Some(epoch);
        self.purge_failed();
        if !self.stall {
            self.purge_in_flight();
        }
    }

    pub fn release_stall(&mut self) {
        self.stall = false;
        self.apply_revokes();
    }

    /// No accepted submission at or below `epoch` is still in flight, and the
    /// writer holds no open transaction (`journal-handoff.md` §5).
    pub fn quiesced(&self, epoch: PolicyEpoch) -> bool {
        !self.open_txn
            && self
                .in_flight
                .values()
                .all(|flight| flight.epochs.policy > epoch)
    }

    pub fn persist_pause(&mut self, epoch: PolicyEpoch) -> Result<(), GapReason> {
        if self.fail_pause {
            self.fail_pause = false;
            return Err(GapReason::StorageBlocked);
        }
        self.paused_flag = Some(epoch);
        Ok(())
    }

    pub fn persist_resume(&mut self) -> Result<(), GapReason> {
        if self.fail_resume {
            self.fail_resume = false;
            return Err(GapReason::StorageBlocked);
        }
        self.paused_flag = None;
        Ok(())
    }

    pub fn paused_flag(&self) -> Option<PolicyEpoch> {
        self.paused_flag
    }

    pub fn in_flight_count(&self) -> usize {
        self.in_flight.len()
    }

    pub fn in_flight_ids(&self) -> impl Iterator<Item = &SubmissionId> {
        self.in_flight.keys()
    }

    pub fn has_in_flight(&self, source: &SourceId) -> bool {
        self.occupied().any(|flight| flight.source == *source)
    }

    pub fn text_in_flight(&self) -> usize {
        self.occupied()
            .filter(|flight| flight.modality == Modality::Text)
            .count()
    }

    pub fn image_in_flight(&self) -> usize {
        self.occupied()
            .filter(|flight| flight.modality == Modality::Image)
            .count()
    }

    pub fn in_flight_bytes(&self) -> usize {
        self.occupied().map(|flight| flight.bytes.len()).sum()
    }

    pub fn revoked_count(&self) -> u64 {
        self.revoked
    }

    pub fn write_failed_count(&self) -> u64 {
        self.write_failed
    }

    pub fn count(&self) -> usize {
        self.retained.len()
    }

    pub fn retained(&self) -> &[Retained] {
        &self.retained
    }

    pub fn is_empty(&self) -> bool {
        self.retained.is_empty()
    }

    fn should_revoke(&self, epochs: &Epochs) -> bool {
        self.revoke_at.is_some_and(|paused| epochs.policy <= paused)
    }

    fn occupied(&self) -> impl Iterator<Item = &InFlight> {
        self.in_flight.values().chain(self.failed.values())
    }

    fn apply_revokes(&mut self) {
        self.purge_in_flight();
        self.purge_failed();
    }

    fn purge_in_flight(&mut self) {
        let ids: Vec<SubmissionId> = self
            .in_flight
            .iter()
            .filter(|(_, flight)| self.should_revoke(&flight.epochs))
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.in_flight.remove(&id);
            self.revoked_ids.insert(id);
            self.revoked += 1;
        }
    }

    fn purge_failed(&mut self) {
        let failed: Vec<SubmissionId> = self
            .failed
            .iter()
            .filter(|(_, flight)| self.should_revoke(&flight.epochs))
            .map(|(id, _)| id.clone())
            .collect();
        for id in failed {
            self.failed.remove(&id);
            self.revoked += 1;
        }
    }

    fn commit(&mut self, id: SubmissionId, mut flight: InFlight) {
        let bytes = std::mem::take(&mut flight.bytes);
        let grants = std::mem::take(&mut flight.grants);
        self.retained.push(Retained {
            id,
            workspace: flight.workspace.clone(),
            source: flight.source.clone(),
            identity: flight.identity.clone(),
            epochs: flight.epochs,
            grants,
            retention: flight.retention,
            device: flight.device.clone(),
            boot: flight.boot.clone(),
            modality: flight.modality,
            encoding: flight.encoding,
            projection_version: flight.projection_version,
            keyed_digest: flight.keyed_digest,
            wall_start_utc: flight.wall_start_utc.clone(),
            wall_end_utc: flight.wall_end_utc.clone(),
            monotonic_start_ns: flight.monotonic_start_ns,
            monotonic_end_ns: flight.monotonic_end_ns,
            bytes,
        });
    }

    fn finish_submit(
        &mut self,
        id: SubmissionId,
        flight: InFlight,
        live: &dyn Fn(&SourceId, Epochs) -> Result<(), GapReason>,
    ) -> Result<SubmitResult, GapReason> {
        if self.stall {
            self.in_flight.insert(id.clone(), flight);
            return Ok(SubmitResult::Accepted(id));
        }
        self.open_txn = true;
        let result = live(&flight.source, flight.epochs).map(|()| {
            self.commit(id.clone(), flight);
            SubmitResult::Committed(id)
        });
        self.open_txn = false;
        result
    }
}

impl Sink for TestSink {
    fn submit(
        &mut self,
        submission: Submission,
        live: &dyn Fn(&SourceId, Epochs) -> Result<(), GapReason>,
    ) -> Result<SubmitResult, GapReason> {
        self.submit(submission, live)
    }

    fn complete(
        &mut self,
        id: &SubmissionId,
        live: &dyn Fn(&SourceId, Epochs) -> Result<(), GapReason>,
    ) -> DrainResult {
        self.complete(id, live)
    }

    fn request_revoke_at_or_below(&mut self, epoch: PolicyEpoch) {
        self.request_revoke_at_or_below(epoch);
    }

    fn quiesced(&self, epoch: PolicyEpoch) -> bool {
        self.quiesced(epoch)
    }

    fn persist_pause(&mut self, epoch: PolicyEpoch) -> Result<(), GapReason> {
        self.persist_pause(epoch)
    }

    fn persist_resume(&mut self) -> Result<(), GapReason> {
        self.persist_resume()
    }

    fn paused_flag(&self) -> Option<PolicyEpoch> {
        self.paused_flag()
    }

    fn in_flight_count(&self) -> usize {
        self.in_flight_count()
    }

    fn has_in_flight(&self, source: &SourceId) -> bool {
        self.has_in_flight(source)
    }

    fn text_in_flight(&self) -> usize {
        self.text_in_flight()
    }

    fn image_in_flight(&self) -> usize {
        self.image_in_flight()
    }

    fn in_flight_bytes(&self) -> usize {
        self.in_flight_bytes()
    }

    fn drop_stale_retries(&mut self, live: &dyn Fn(&SourceId, Epochs) -> Result<(), GapReason>) {
        self.drop_stale_retries(|source, epochs| live(source, epochs).is_ok());
    }

    fn drop_retry(&mut self, id: &SubmissionId) {
        self.drop_retry(id);
    }
}

fn inflight(mut submission: Submission) -> InFlight {
    let bytes = std::mem::take(&mut submission.bytes);
    InFlight {
        workspace: submission.workspace,
        source: submission.source,
        identity: submission.identity,
        epochs: submission.epochs,
        grants: submission.grants,
        retention: submission.retention,
        device: submission.device,
        boot: submission.boot,
        modality: submission.modality,
        encoding: submission.encoding,
        projection_version: submission.projection_version,
        keyed_digest: submission.keyed_digest,
        wall_start_utc: submission.wall_start_utc,
        wall_end_utc: submission.wall_end_utc,
        monotonic_start_ns: submission.monotonic_start_ns,
        monotonic_end_ns: submission.monotonic_end_ns,
        bytes,
    }
}

pub fn wall_now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("wall clock")
        .as_nanos() as u64
}

pub fn wall_utc(ns: u64) -> String {
    format_utc(OffsetDateTime::from_unix_timestamp_nanos(i128::from(ns)).expect("wall ns"))
}

/// Scope-local 32-byte digest for the synthetic sink. M1.2 owns the keyed
/// hash; this keeps the handle shape without a store key.
pub fn payload_digest(
    workspace: &WorkspaceId,
    modality: Modality,
    encoding: &str,
    bytes: &[u8],
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(workspace.as_str().as_bytes());
    hasher.update([0]);
    hasher.update(match modality {
        Modality::Text => b"text".as_slice(),
        Modality::Image => b"image".as_slice(),
    });
    hasher.update([0]);
    hasher.update(encoding.as_bytes());
    hasher.update([0]);
    hasher.update(bytes);
    hasher.finalize().into()
}
