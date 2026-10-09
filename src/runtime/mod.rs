//! Synthetic capture runtime (M1.1-B).
//!
//! The adapter reads only after a lease is claimed. Denied capture never
//! reaches acquisition. Delivery uses [`sink::Sink`], defaulting to the
//! in-memory [`sink::TestSink`]. The gate is [`crate::policy::gate::Gate`]:
//! live [`crate::policy::authority::PolicyAuthority`] or the scripted stand-in.
//! [`CaptureRuntime::begin_pause`] is the barrier: queued work is discarded,
//! admitted work is drained or cancelled, and acknowledgment waits on
//! `quiesced`. A timeout or sink failure is not a successful pause.

use std::collections::{BTreeMap, VecDeque};

use crate::policy::admission::{
    Allowance, Decision, DenyReason, ImageCaptureMode, MAX_STRUCTURED_TEXT_BYTES, Request, Ticket,
    Want,
};
use crate::policy::epoch::PolicyEpoch;
use crate::policy::gate::Gate;
use crate::policy::identity::SourceIdentity;
use crate::policy::ids::{
    BootId, DeviceId, GapReason, Modality, SourceId, SubmissionId, WorkspaceId,
};
use crate::policy::scripted::ScriptedGate;

use self::adapter::{AcquireStart, Candidate, FakeAdapter, approved_text_utf8_bytes};
use self::ax::BoundAcquireError;
use self::sink::{
    DrainResult, FailResult, IMAGE_ENCODING, IMAGE_PROJECTION, Item, SYNTHETIC_BOOT,
    SYNTHETIC_DEVICE, Sink, Submission, SubmitResult, TEXT_ENCODING, TestSink, payload_digest,
    wall_utc,
};

pub mod adapter;
#[cfg(test)]
mod adversarial;
pub mod ax;
pub mod callins;
pub mod enrolled_app;
pub mod live_ax;
pub mod native_text;
pub mod sink;

/// §7.3 hint channel.
pub const MAX_HINTS: usize = 128;
/// §7.3 projected text candidates, queued or in flight.
pub const MAX_TEXT_IN_FLIGHT: usize = 32;
/// §7.3: at most two encoded image candidates.
pub const MAX_ENCODED_IMAGES: usize = 2;
/// §7.3 aggregate candidate-memory budget.
pub const MAX_CANDIDATE_BYTES: usize = 32 * 1024 * 1024;
/// Accepted submissions and content-free retry keys share a bounded registry.
pub const MAX_TRACKED_SUBMISSIONS: usize = MAX_TEXT_IN_FLIGHT + MAX_ENCODED_IMAGES;
/// Uncompressed RGBA bytes per input pixel (§7.3 / §10.6).
const BYTES_PER_PIXEL: usize = 4;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Accounts {
    pub attempts: u64,
    pub denied: u64,
    pub admitted: u64,
    pub acquired: u64,
    pub discarded: u64,
    pub cancelled: u64,
    pub queue_full: u64,
    pub queued: usize,
    pub in_flight: usize,
    pub reserved_bytes: usize,
}

#[derive(Debug)]
pub enum CaptureOutcome {
    Submitted(SubmissionId),
    Accepted(SubmissionId),
    Held,
    Denied(DenyReason),
    Gap(GapReason),
    WriteFailed(SubmissionId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseFailure {
    SinkFailed,
    NotQuiesced,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PausePoll {
    Idle,
    Pending {
        epoch: PolicyEpoch,
    },
    Acknowledged {
        epoch: PolicyEpoch,
    },
    Failed {
        epoch: PolicyEpoch,
        reason: PauseFailure,
    },
}

enum PauseState {
    Running,
    Draining {
        epoch: PolicyEpoch,
    },
    Acknowledged {
        epoch: PolicyEpoch,
    },
    Failed {
        epoch: PolicyEpoch,
        reason: PauseFailure,
    },
}

struct Hint {
    source: SourceId,
    identity: SourceIdentity,
    want: Want,
}

struct HeldOp {
    id: SubmissionId,
    ticket: Ticket,
    reserved: usize,
    monotonic_start_ns: u64,
    wall_start_ns: u64,
}

struct TrackedSubmission {
    workspace: WorkspaceId,
    source: SourceId,
    want: Want,
    retryable: bool,
}

pub struct CaptureRuntime<S = TestSink, G = ScriptedGate> {
    gate: G,
    adapter: FakeAdapter,
    sink: S,
    queued: VecDeque<Hint>,
    held: Option<HeldOp>,
    /// Cancelled acquisition waiting for a late callback. Does not occupy
    /// the in-flight slot; a missing callback must not block resume.
    late: Option<HeldOp>,
    submissions: BTreeMap<SubmissionId, TrackedSubmission>,
    reserved_bytes: usize,
    pause: PauseState,
    accounts: Accounts,
}

impl CaptureRuntime<TestSink, ScriptedGate> {
    pub fn new(gate: ScriptedGate) -> Self {
        Self::with_sink(gate, TestSink::new())
    }
}

impl<G: Gate> CaptureRuntime<TestSink, G> {
    pub fn fail_accepted(&mut self, id: &SubmissionId) -> CaptureOutcome {
        if let Some((source, epochs)) = self.sink.pending(id)
            && let Err(reason) = self.gate.recheck(&source, epochs)
        {
            self.sink.abort(id);
            self.submissions.remove(id);
            return CaptureOutcome::Gap(reason.gap_reason());
        }
        let result = match self.sink.fail(id) {
            FailResult::WriteFailed => Err(GapReason::StorageBlocked),
            FailResult::Revoked => Err(GapReason::Paused),
            FailResult::Absent => return CaptureOutcome::Gap(GapReason::AdapterUnavailable),
        };
        self.submit_outcome(id.clone(), result)
    }

    /// Synthetic-only retry of retained test bytes under the same id.
    /// Durable sinks zeroize terminal failures and require fresh acquisition.
    pub fn retry_write(&mut self, id: &SubmissionId) -> CaptureOutcome {
        if !self.submissions.get(id).is_some_and(|s| s.retryable) {
            return CaptureOutcome::Gap(GapReason::AdapterUnavailable);
        }
        if let Some((source, epochs)) = self.sink.retryable(id)
            && let Err(reason) = self.gate.recheck(&source, epochs)
        {
            self.sink.drop_retry(id);
            self.submissions.remove(id);
            return CaptureOutcome::Gap(reason.gap_reason());
        }
        let result = self.sink.retry(id);
        self.submit_outcome(id.clone(), result)
    }
}

impl<S: Sink, G: Gate> CaptureRuntime<S, G> {
    pub fn with_sink(mut gate: G, mut sink: S) -> Self {
        let pause = if sink.paused_flag().is_some() {
            // Persisted state can only deny; it never supplies live epochs.
            let epoch = gate.pause();
            sink.request_revoke_at_or_below(epoch);
            if !sink.quiesced(epoch) {
                PauseState::Failed {
                    epoch,
                    reason: PauseFailure::NotQuiesced,
                }
            } else if sink.persist_pause(epoch).is_err() {
                PauseState::Failed {
                    epoch,
                    reason: PauseFailure::SinkFailed,
                }
            } else {
                PauseState::Acknowledged { epoch }
            }
        } else if gate.paused() {
            // Admission is already closed. Ack only after revoke, quiesce, persist.
            let epoch = gate.policy_epoch();
            sink.request_revoke_at_or_below(epoch);
            if !sink.quiesced(epoch) {
                PauseState::Draining { epoch }
            } else if sink.persist_pause(epoch).is_err() {
                PauseState::Failed {
                    epoch,
                    reason: PauseFailure::SinkFailed,
                }
            } else {
                PauseState::Acknowledged { epoch }
            }
        } else {
            PauseState::Running
        };
        Self {
            gate,
            adapter: FakeAdapter::new(),
            sink,
            queued: VecDeque::new(),
            held: None,
            late: None,
            submissions: BTreeMap::new(),
            reserved_bytes: 0,
            pause,
            accounts: Accounts::default(),
        }
    }

    pub fn gate(&self) -> &G {
        &self.gate
    }

    pub fn gate_mut(&mut self) -> &mut G {
        &mut self.gate
    }

    pub fn adapter(&self) -> &FakeAdapter {
        &self.adapter
    }

    pub fn adapter_mut(&mut self) -> &mut FakeAdapter {
        &mut self.adapter
    }

    pub fn sink(&self) -> &S {
        &self.sink
    }

    pub fn sink_mut(&mut self) -> &mut S {
        &mut self.sink
    }

    pub fn accounts(&self) -> Accounts {
        Accounts {
            queued: self.queued.len(),
            in_flight: self.in_flight_ops(),
            reserved_bytes: self.reserved_bytes + self.sink.in_flight_bytes(),
            ..self.accounts
        }
    }

    pub fn enqueue(
        &mut self,
        source: SourceId,
        identity: SourceIdentity,
        want: Want,
    ) -> Result<(), GapReason> {
        if !matches!(self.pause, PauseState::Running) {
            self.accounts.discarded += 1;
            return Err(GapReason::Paused);
        }
        if self.queued.len() >= MAX_HINTS {
            match want {
                Want::Text => {
                    let Some(i) = self.queued.iter().position(|hint| {
                        matches!(hint.want, Want::Image(ImageCaptureMode::AutomaticNative))
                    }) else {
                        self.accounts.queue_full += 1;
                        return Err(GapReason::QueueFull);
                    };
                    self.queued.remove(i);
                    self.accounts.discarded += 1;
                }
                Want::Image(_) => {
                    self.accounts.queue_full += 1;
                    return Err(GapReason::QueueFull);
                }
            }
        }
        self.queued.push_back(Hint {
            source,
            identity,
            want,
        });
        Ok(())
    }

    pub fn step(&mut self) -> Option<CaptureOutcome> {
        let hint = self.queued.pop_front()?;
        Some(self.capture(&hint.source, &hint.identity, hint.want))
    }

    /// Admit, claim against the adapter's freshly resolved identity, then
    /// acquire. A deny or a failed claim never calls the adapter.
    pub fn capture(
        &mut self,
        source: &SourceId,
        identity: &SourceIdentity,
        want: Want,
    ) -> CaptureOutcome {
        self.capture_with_id(source, identity, want, None)
    }

    /// Admit the authorized identity, claim that same identity, then acquire.
    /// The closure must read the bound process/window; it must not sample
    /// frontmost and stamp the approved identity afterward.
    pub fn capture_authorized<F>(
        &mut self,
        source: &SourceId,
        identity: &SourceIdentity,
        acquire: F,
    ) -> CaptureOutcome
    where
        F: FnOnce() -> Result<Candidate, BoundAcquireError>,
    {
        self.capture_authorized_as(source, identity, None, acquire)
    }

    /// Whether `id` was captured and has not reached a terminal outcome yet.
    pub fn in_flight(&self, id: &SubmissionId) -> bool {
        self.submissions.contains_key(id)
    }

    /// [`Self::capture_authorized`] under the caller's id, so a re-sent item
    /// dedupes in the sink. The id must not still be in flight ([`Self::in_flight`]).
    pub fn capture_authorized_as<F>(
        &mut self,
        source: &SourceId,
        identity: &SourceIdentity,
        id: Option<SubmissionId>,
        acquire: F,
    ) -> CaptureOutcome
    where
        F: FnOnce() -> Result<Candidate, BoundAcquireError>,
    {
        self.accounts.attempts += 1;
        if !matches!(self.pause, PauseState::Running) {
            self.accounts.denied += 1;
            return CaptureOutcome::Denied(DenyReason::Paused);
        }
        let reserved = MAX_STRUCTURED_TEXT_BYTES;
        if self.submissions.len() >= MAX_TRACKED_SUBMISSIONS
            || !self.can_start(source, Want::Text, reserved)
        {
            self.accounts.queue_full += 1;
            return CaptureOutcome::Gap(GapReason::QueueFull);
        }
        let ticket = match self.gate.admit(&Request {
            source,
            identity,
            want: Want::Text,
        }) {
            Decision::Deny(reason) => {
                self.accounts.denied += 1;
                return CaptureOutcome::Denied(reason);
            }
            Decision::Admit(ticket) => ticket,
        };
        self.accounts.admitted += 1;
        if let Err(reason) = self.gate.claim(&ticket, identity) {
            self.gate.cancel_lease(&ticket);
            self.accounts.denied += 1;
            return CaptureOutcome::Denied(reason);
        }
        self.reserved_bytes += reserved;
        let id = id.unwrap_or_else(mint_submission_id);
        self.submissions.insert(
            id.clone(),
            TrackedSubmission {
                workspace: ticket.workspace().clone(),
                source: source.clone(),
                want: Want::Text,
                retryable: false,
            },
        );
        let op = HeldOp {
            id,
            ticket,
            reserved,
            monotonic_start_ns: self.gate.now_ns(),
            wall_start_ns: self.sink.wall_now_ns(),
        };
        match acquire() {
            Ok(candidate) => {
                self.accounts.acquired += 1;
                self.finish(op, candidate)
            }
            Err(error) => {
                self.submissions.remove(&op.id);
                self.release(op.reserved);
                self.accounts.discarded += 1;
                error.into_outcome()
            }
        }
    }

    /// Retry only a write failure, acquiring new content under a fresh ticket.
    /// The id and workspace/source scope are bookkeeping, never authority.
    /// Pause invalidates retry keys; revoked/committed ids cannot be retried.
    pub fn retry_capture(
        &mut self,
        id: &SubmissionId,
        source: &SourceId,
        identity: &SourceIdentity,
        want: Want,
    ) -> CaptureOutcome {
        let Some(previous) = self.submissions.get(id).filter(|s| s.retryable) else {
            return CaptureOutcome::Gap(GapReason::AdapterUnavailable);
        };
        if previous.source != *source || previous.want != want {
            return CaptureOutcome::Gap(GapReason::SourceChanged);
        }
        // TestSink alone can retain failed fixture bytes. This API never replays them.
        self.sink.drop_retry(id);
        self.capture_with_id(source, identity, want, Some(id.clone()))
    }

    /// Release a failed id explicitly. Fresh work is refused at the registry
    /// bound until a retry resolves, is discarded here, or pause invalidates it.
    pub fn discard_retry(&mut self, id: &SubmissionId) -> bool {
        if !self.submissions.get(id).is_some_and(|s| s.retryable) {
            return false;
        }
        self.sink.drop_retry(id);
        self.submissions.remove(id);
        true
    }

    fn capture_with_id(
        &mut self,
        source: &SourceId,
        identity: &SourceIdentity,
        want: Want,
        retry: Option<SubmissionId>,
    ) -> CaptureOutcome {
        self.accounts.attempts += 1;
        if !matches!(self.pause, PauseState::Running) {
            self.accounts.denied += 1;
            return CaptureOutcome::Denied(DenyReason::Paused);
        }
        if let Want::Image(ImageCaptureMode::Reviewed) = want {
            return CaptureOutcome::Gap(GapReason::AdapterUnavailable);
        }
        let reserved = reservation(want, &self.adapter);
        if (retry.is_none() && self.submissions.len() >= MAX_TRACKED_SUBMISSIONS)
            || !self.can_start(source, want, reserved)
        {
            self.accounts.queue_full += 1;
            return CaptureOutcome::Gap(GapReason::QueueFull);
        }
        let ticket = match self.gate.admit(&Request {
            source,
            identity,
            want,
        }) {
            Decision::Deny(reason) => {
                self.accounts.denied += 1;
                return CaptureOutcome::Denied(reason);
            }
            Decision::Admit(ticket) => ticket,
        };
        self.accounts.admitted += 1;
        if let Some(id) = retry.as_ref()
            && self.submissions[id].workspace != *ticket.workspace()
        {
            self.gate.cancel_lease(&ticket);
            return CaptureOutcome::Gap(GapReason::SourceChanged);
        }

        let resolved = match self.adapter.resolved() {
            Some(resolved) => resolved.clone(),
            None => {
                self.gate.cancel_lease(&ticket);
                return CaptureOutcome::Gap(GapReason::AdapterUnavailable);
            }
        };
        if let Err(reason) = self.gate.claim(&ticket, &resolved) {
            self.gate.cancel_lease(&ticket);
            self.accounts.denied += 1;
            return CaptureOutcome::Denied(reason);
        }

        self.reserved_bytes += reserved;
        let id = retry.unwrap_or_else(mint_submission_id);
        self.submissions.insert(
            id.clone(),
            TrackedSubmission {
                workspace: ticket.workspace().clone(),
                source: source.clone(),
                want,
                retryable: false,
            },
        );
        let op = HeldOp {
            id,
            ticket,
            reserved,
            monotonic_start_ns: self.gate.now_ns(),
            wall_start_ns: self.sink.wall_now_ns(),
        };
        match self.adapter.acquire(matches!(want, Want::Image(_))) {
            AcquireStart::Failed => {
                self.submissions.remove(&op.id);
                self.release(reserved);
                CaptureOutcome::Gap(GapReason::AdapterUnavailable)
            }
            AcquireStart::Held => {
                self.held = Some(op);
                CaptureOutcome::Held
            }
            AcquireStart::Delivered(candidate) => {
                self.accounts.acquired += 1;
                self.finish(op, candidate)
            }
        }
    }

    /// Complete a held acquisition. A stale ticket is discarded, not retained.
    pub fn complete_held(&mut self) -> CaptureOutcome {
        let op = match self.held.take() {
            Some(held) => held,
            None => return CaptureOutcome::Gap(GapReason::AdapterUnavailable),
        };
        let candidate = match self.adapter.take_held() {
            Some(candidate) => candidate,
            None => {
                self.submissions.remove(&op.id);
                self.release(op.reserved);
                return CaptureOutcome::Gap(GapReason::AdapterUnavailable);
            }
        };
        self.accounts.acquired += 1;
        self.finish(op, candidate)
    }

    /// Writer-side terminal outcome for an accepted-but-not-committed
    /// submission. Adapter ack is only [`CaptureOutcome::Submitted`].
    pub fn complete_accepted(&mut self, id: &SubmissionId) -> CaptureOutcome {
        let result = match self.sink.complete(id, &|source, epochs| {
            self.gate
                .recheck(source, epochs)
                .map_err(DenyReason::gap_reason)
        }) {
            DrainResult::Committed => Ok(SubmitResult::Committed(id.clone())),
            DrainResult::Revoked(reason) => {
                self.submissions.remove(id);
                return CaptureOutcome::Gap(reason);
            }
            DrainResult::WriteFailed => Err(GapReason::StorageBlocked),
            DrainResult::Absent => return CaptureOutcome::Gap(GapReason::AdapterUnavailable),
        };
        self.submit_outcome(id.clone(), result)
    }

    /// A native callback that arrived after cancel. The held ticket is
    /// validated as issued, never relabeled to a newer epoch. With no held
    /// acquisition the callback is discarded as a gap.
    pub fn late_callback(&mut self) -> CaptureOutcome {
        let op = match self.late.take() {
            Some(held) => held,
            None => {
                self.accounts.discarded += 1;
                return CaptureOutcome::Gap(GapReason::AdapterUnavailable);
            }
        };
        let identity = op.ticket.identity().clone();
        self.finish(op, Candidate::synthetic(identity))
    }

    /// Close admission, discard not-yet-admitted work, cancel a held
    /// acquisition, and ask the sink to revoke in-flight submissions. The
    /// pause is not acknowledged here.
    pub fn begin_pause(&mut self) -> PolicyEpoch {
        if let PauseState::Draining { epoch }
        | PauseState::Acknowledged { epoch }
        | PauseState::Failed { epoch, .. } = self.pause
        {
            return epoch;
        }
        let epoch = self.gate.pause();
        self.discard_uncommitted(epoch);
        self.pause = PauseState::Draining { epoch };
        epoch
    }

    /// Stop-at-boundary drain: retire the live generation without persisting
    /// pause. Late native callbacks, queued hints, and accepted work from
    /// the previous generation cannot commit.
    pub fn revoke_uncommitted(&mut self) -> PolicyEpoch {
        let previous = self.gate.policy_epoch();
        let epoch = self.gate.retire_generation();
        self.discard_uncommitted(previous);
        epoch
    }

    fn discard_uncommitted(&mut self, epoch: PolicyEpoch) {
        self.accounts.discarded += self.queued.len() as u64;
        self.queued.clear();
        self.submissions.clear();
        if self.adapter.cancel_held() {
            self.accounts.cancelled += 1;
        }
        if let Some(mut held) = self.held.take() {
            self.release(held.reserved);
            held.reserved = 0;
            self.late = Some(held);
        }
        self.sink.request_revoke_at_or_below(epoch);
    }

    /// Read-only pause view. Does not persist; [`Self::poll_pause`] confirms.
    pub fn pause_view(&self) -> PausePoll {
        match self.pause {
            PauseState::Running => PausePoll::Idle,
            PauseState::Draining { epoch } => PausePoll::Pending { epoch },
            PauseState::Acknowledged { epoch } => PausePoll::Acknowledged { epoch },
            PauseState::Failed { epoch, reason } => PausePoll::Failed { epoch, reason },
        }
    }

    pub fn poll_pause(&mut self) -> PausePoll {
        match self.pause {
            PauseState::Running => PausePoll::Idle,
            PauseState::Draining { epoch } => {
                if !self.sink.quiesced(epoch) {
                    return PausePoll::Pending { epoch };
                }
                match self.sink.persist_pause(epoch) {
                    Ok(()) => {
                        self.pause = PauseState::Acknowledged { epoch };
                        PausePoll::Acknowledged { epoch }
                    }
                    Err(_) => {
                        self.pause = PauseState::Failed {
                            epoch,
                            reason: PauseFailure::SinkFailed,
                        };
                        PausePoll::Failed {
                            epoch,
                            reason: PauseFailure::SinkFailed,
                        }
                    }
                }
            }
            PauseState::Acknowledged { epoch } => PausePoll::Acknowledged { epoch },
            PauseState::Failed { epoch, reason } => PausePoll::Failed { epoch, reason },
        }
    }

    /// The §16 maximum: give up waiting. Must not become a successful pause.
    pub fn abandon_pause(&mut self) -> PausePoll {
        match self.pause {
            PauseState::Draining { epoch } => {
                self.pause = PauseState::Failed {
                    epoch,
                    reason: PauseFailure::NotQuiesced,
                };
                PausePoll::Failed {
                    epoch,
                    reason: PauseFailure::NotQuiesced,
                }
            }
            PauseState::Running => PausePoll::Idle,
            PauseState::Acknowledged { epoch } => PausePoll::Acknowledged { epoch },
            PauseState::Failed { epoch, reason } => PausePoll::Failed { epoch, reason },
        }
    }

    pub fn resume(&mut self) -> Result<(), DenyReason> {
        match self.pause {
            PauseState::Running => return Ok(()),
            PauseState::Acknowledged { .. } | PauseState::Failed { .. } => {}
            PauseState::Draining { .. } => return Err(DenyReason::Paused),
        }
        if !self.gate.session_verified() {
            return Err(DenyReason::SessionUnverified);
        }
        self.gate.resume()?;
        if self.sink.persist_resume().is_err() {
            let epoch = self.gate.pause();
            self.sink.request_revoke_at_or_below(epoch);
            self.pause = PauseState::Failed {
                epoch,
                reason: PauseFailure::SinkFailed,
            };
            return Err(DenyReason::StorageBlocked);
        }
        self.pause = PauseState::Running;
        Ok(())
    }

    fn finish(&mut self, op: HeldOp, mut candidate: Candidate) -> CaptureOutcome {
        let HeldOp {
            id,
            ticket,
            reserved,
            monotonic_start_ns,
            wall_start_ns,
        } = op;
        if let Err(reason) = self.gate.validate(&ticket, &candidate.identity) {
            self.submissions.remove(&id);
            self.release(reserved);
            self.accounts.discarded += 1;
            return CaptureOutcome::Denied(reason);
        }
        if exceeds_size_limit(ticket.allowance(), &candidate) {
            self.submissions.remove(&id);
            self.release(reserved);
            return CaptureOutcome::Gap(GapReason::SizeLimit);
        }
        let image = matches!(ticket.allowance(), Allowance::Image { .. });
        let encoding = if image { IMAGE_ENCODING } else { TEXT_ENCODING };
        let projection_version = if image {
            IMAGE_PROJECTION
        } else {
            candidate.projection
        };
        let limits_reached = candidate.limits_reached;
        let item = candidate
            .item
            .take()
            .map_or_else(Item::default, |item| *item);
        let modality = if image {
            Modality::Image
        } else {
            Modality::Text
        };
        let workspace = ticket.workspace().clone();
        let captured = candidate.wall_ns;
        let bytes = candidate.into_bytes();
        let keyed_digest = payload_digest(&workspace, modality, encoding, &bytes);
        let monotonic_end_ns = self.gate.now_ns().max(monotonic_start_ns.saturating_add(1));
        let (wall_start_ns, wall_end_ns) = match captured {
            Some(at) => (at, at),
            None => (
                wall_start_ns,
                self.sink.wall_now_ns().max(wall_start_ns.saturating_add(1)),
            ),
        };
        let result = self.sink.submit(
            Submission {
                id: id.clone(),
                workspace,
                source: ticket.source().clone(),
                identity: ticket.identity().clone(),
                epochs: ticket.epochs(),
                grants: ticket.grants().to_vec(),
                retention: ticket.allowance().retention_class(),
                device: DeviceId::parse(SYNTHETIC_DEVICE).expect("fixture device"),
                boot: BootId::parse(SYNTHETIC_BOOT).expect("fixture boot"),
                modality,
                encoding,
                projection_version,
                keyed_digest,
                wall_start_utc: wall_utc(wall_start_ns),
                wall_end_utc: wall_utc(wall_end_ns),
                monotonic_start_ns,
                monotonic_end_ns,
                bytes,
                limits_reached,
                item,
            },
            &|source, epochs| {
                self.gate
                    .recheck(source, epochs)
                    .map_err(DenyReason::gap_reason)
            },
        );
        self.release(reserved);
        self.submit_outcome(id, result)
    }

    fn submit_outcome(
        &mut self,
        id: SubmissionId,
        result: Result<SubmitResult, GapReason>,
    ) -> CaptureOutcome {
        match &result {
            Ok(SubmitResult::Accepted(_)) | Err(GapReason::StorageBlocked) => {
                if let Some(submission) = self.submissions.get_mut(&id) {
                    submission.retryable = result.is_err();
                }
            }
            _ => {
                self.submissions.remove(&id);
            }
        }
        match result {
            Ok(SubmitResult::Committed(id)) => CaptureOutcome::Submitted(id),
            Ok(SubmitResult::Accepted(id)) => CaptureOutcome::Accepted(id),
            Err(GapReason::StorageBlocked) => CaptureOutcome::WriteFailed(id),
            Err(reason) => CaptureOutcome::Gap(reason),
        }
    }

    fn can_start(&mut self, source: &SourceId, want: Want, reserved: usize) -> bool {
        self.sink.drop_stale_retries(&|source, epochs| {
            self.gate
                .recheck(source, epochs)
                .map_err(DenyReason::gap_reason)
        });
        if self.held.is_some() || self.sink.has_in_flight(source) {
            return false;
        }
        let bytes = self
            .reserved_bytes
            .saturating_add(self.sink.in_flight_bytes())
            .saturating_add(reserved);
        if bytes > MAX_CANDIDATE_BYTES {
            return false;
        }
        match want {
            Want::Text => self.sink.text_in_flight() < MAX_TEXT_IN_FLIGHT,
            Want::Image(_) => self.sink.image_in_flight() < MAX_ENCODED_IMAGES,
        }
    }

    fn release(&mut self, n: usize) {
        self.reserved_bytes = self.reserved_bytes.saturating_sub(n);
    }

    fn in_flight_ops(&self) -> usize {
        usize::from(self.held.is_some()) + self.sink.in_flight_count()
    }
}

fn reservation(want: Want, adapter: &FakeAdapter) -> usize {
    let encoded = adapter.encoded_len(matches!(want, Want::Image(_)));
    match want {
        Want::Text => encoded,
        Want::Image(_) => encoded
            .saturating_add((adapter.input_pixels() as usize).saturating_mul(BYTES_PER_PIXEL)),
    }
}

fn exceeds_size_limit(allowance: Allowance, candidate: &Candidate) -> bool {
    match allowance {
        Allowance::Text {
            max_utf8_bytes,
            max_structured_bytes,
        } => {
            candidate.bytes().len() > max_structured_bytes
                || match approved_text_utf8_bytes(candidate.bytes()) {
                    Some(n) => n > max_utf8_bytes,
                    None => true,
                }
        }
        Allowance::Image {
            max_encoded_bytes,
            max_input_pixels,
            ..
        } => {
            candidate.bytes().len() > max_encoded_bytes
                || candidate.input_pixels() > max_input_pixels
        }
    }
}

fn mint_submission_id() -> SubmissionId {
    SubmissionId::parse(&crate::storage::host::random_uuid().expect("urandom")).expect("uuid v4")
}
