//! Synthetic capture runtime (M1.1-B).
//!
//! The adapter reads only after a lease is claimed. Denied capture never
//! reaches acquisition. Delivery uses [`sink::Sink`], defaulting to the
//! in-memory [`sink::TestSink`].
//! [`CaptureRuntime::begin_pause`] is the barrier: queued work is discarded,
//! admitted work is drained or cancelled, and acknowledgment waits on
//! `quiesced`. A timeout or sink failure is not a successful pause.

use std::collections::VecDeque;

use std::io::Read;

use crate::policy::admission::{
    Allowance, Decision, DenyReason, ImageCaptureMode, Request, Ticket, Want,
};
use crate::policy::epoch::PolicyEpoch;
use crate::policy::identity::SourceIdentity;
use crate::policy::ids::{BootId, DeviceId, GapReason, Modality, SourceId, SubmissionId};
use crate::policy::scripted::ScriptedGate;

use self::adapter::{AcquireStart, Candidate, FakeAdapter, approved_text_utf8_bytes};
use self::sink::{
    DrainResult, FailResult, IMAGE_ENCODING, IMAGE_PROJECTION, SYNTHETIC_BOOT, SYNTHETIC_DEVICE,
    Sink, Submission, SubmitResult, TEXT_ENCODING, TEXT_PROJECTION, TestSink, payload_digest,
    wall_now_ns, wall_utc,
};

pub mod adapter;
pub mod sink;

/// §7.3 hint channel.
pub const MAX_HINTS: usize = 128;
/// §7.3 projected text candidates, queued or in flight.
pub const MAX_TEXT_IN_FLIGHT: usize = 32;
/// §7.3: at most two encoded image candidates.
pub const MAX_ENCODED_IMAGES: usize = 2;
/// §7.3 aggregate candidate-memory budget.
pub const MAX_CANDIDATE_BYTES: usize = 32 * 1024 * 1024;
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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
    ticket: Ticket,
    reserved: usize,
    monotonic_start_ns: u64,
    wall_start_ns: u64,
}

pub struct CaptureRuntime<S = TestSink> {
    gate: ScriptedGate,
    adapter: FakeAdapter,
    sink: S,
    queued: VecDeque<Hint>,
    held: Option<HeldOp>,
    /// Cancelled acquisition waiting for a late callback. Does not occupy
    /// the in-flight slot; a missing callback must not block resume.
    late: Option<HeldOp>,
    reserved_bytes: usize,
    pause: PauseState,
    accounts: Accounts,
}

impl CaptureRuntime<TestSink> {
    pub fn new(gate: ScriptedGate) -> Self {
        Self::with_sink(gate, TestSink::new())
    }

    pub fn fail_accepted(&mut self, id: &SubmissionId) -> CaptureOutcome {
        if let Some((source, epochs)) = self.sink.pending(id)
            && let Err(reason) = self.gate.recheck(&source, epochs)
        {
            self.sink.abort(id);
            return CaptureOutcome::Gap(reason.gap_reason());
        }
        match self.sink.fail(id) {
            FailResult::WriteFailed => CaptureOutcome::WriteFailed(id.clone()),
            FailResult::Revoked => CaptureOutcome::Gap(GapReason::Paused),
            FailResult::Absent => CaptureOutcome::Gap(GapReason::AdapterUnavailable),
        }
    }

    /// Synthetic-only retry of retained test bytes under the same id.
    /// Durable sinks zeroize terminal failures and require fresh acquisition.
    pub fn retry_write(&mut self, id: &SubmissionId) -> CaptureOutcome {
        if let Some((source, epochs)) = self.sink.retryable(id)
            && let Err(reason) = self.gate.recheck(&source, epochs)
        {
            self.sink.drop_retry(id);
            return CaptureOutcome::Gap(reason.gap_reason());
        }
        match self.sink.retry(id) {
            Ok(SubmitResult::Committed(id)) => CaptureOutcome::Submitted(id),
            Ok(SubmitResult::Accepted(id)) => CaptureOutcome::Accepted(id),
            Err(GapReason::StorageBlocked) => CaptureOutcome::WriteFailed(id.clone()),
            Err(reason) => CaptureOutcome::Gap(reason),
        }
    }
}

impl<S: Sink> CaptureRuntime<S> {
    pub fn with_sink(mut gate: ScriptedGate, sink: S) -> Self {
        let pause = if sink.paused_flag().is_some() {
            // Persisted state can only deny; it never supplies live epochs.
            PauseState::Acknowledged {
                epoch: gate.pause(),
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
            reserved_bytes: 0,
            pause,
            accounts: Accounts::default(),
        }
    }

    pub fn gate(&self) -> &ScriptedGate {
        &self.gate
    }

    pub fn gate_mut(&mut self) -> &mut ScriptedGate {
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
        self.accounts.attempts += 1;
        if !matches!(self.pause, PauseState::Running) {
            self.accounts.denied += 1;
            return CaptureOutcome::Denied(DenyReason::Paused);
        }
        if let Want::Image(ImageCaptureMode::Reviewed) = want {
            return CaptureOutcome::Gap(GapReason::AdapterUnavailable);
        }
        let reserved = reservation(want, &self.adapter);
        if !self.can_start(source, want, reserved) {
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

        let monotonic_start_ns = self.gate.now_ns();
        let wall_start_ns = wall_now_ns();
        match self.adapter.acquire(matches!(want, Want::Image(_))) {
            AcquireStart::Failed => {
                self.release(reserved);
                CaptureOutcome::Gap(GapReason::AdapterUnavailable)
            }
            AcquireStart::Held => {
                self.held = Some(HeldOp {
                    ticket,
                    reserved,
                    monotonic_start_ns,
                    wall_start_ns,
                });
                CaptureOutcome::Held
            }
            AcquireStart::Delivered(candidate) => {
                self.accounts.acquired += 1;
                self.finish(
                    ticket,
                    candidate,
                    reserved,
                    monotonic_start_ns,
                    wall_start_ns,
                )
            }
        }
    }

    /// Complete a held acquisition. A stale ticket is discarded, not retained.
    pub fn complete_held(&mut self) -> CaptureOutcome {
        let HeldOp {
            ticket,
            reserved,
            monotonic_start_ns,
            wall_start_ns,
        } = match self.held.take() {
            Some(held) => held,
            None => return CaptureOutcome::Gap(GapReason::AdapterUnavailable),
        };
        let candidate = match self.adapter.take_held() {
            Some(candidate) => candidate,
            None => {
                self.release(reserved);
                return CaptureOutcome::Gap(GapReason::AdapterUnavailable);
            }
        };
        self.accounts.acquired += 1;
        self.finish(
            ticket,
            candidate,
            reserved,
            monotonic_start_ns,
            wall_start_ns,
        )
    }

    /// Writer-side terminal outcome for an accepted-but-not-committed
    /// submission. Adapter ack is only [`CaptureOutcome::Submitted`].
    pub fn complete_accepted(&mut self, id: &SubmissionId) -> CaptureOutcome {
        match self.sink.complete(id, &|source, epochs| {
            self.gate
                .recheck(source, epochs)
                .map_err(DenyReason::gap_reason)
        }) {
            DrainResult::Committed => CaptureOutcome::Submitted(id.clone()),
            DrainResult::Revoked(reason) => CaptureOutcome::Gap(reason),
            DrainResult::WriteFailed => CaptureOutcome::WriteFailed(id.clone()),
            DrainResult::Absent => CaptureOutcome::Gap(GapReason::AdapterUnavailable),
        }
    }

    /// A native callback that arrived after cancel. The epoch-7 ticket is
    /// still the one being checked; it is never relabeled.
    pub fn late_callback(&mut self) -> CaptureOutcome {
        let HeldOp {
            ticket,
            reserved,
            monotonic_start_ns,
            wall_start_ns,
        } = match self.late.take() {
            Some(held) => held,
            None => {
                self.accounts.discarded += 1;
                return CaptureOutcome::Gap(GapReason::AdapterUnavailable);
            }
        };
        let identity = ticket.identity().clone();
        self.finish(
            ticket,
            Candidate::synthetic(identity),
            reserved,
            monotonic_start_ns,
            wall_start_ns,
        )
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
        self.accounts.discarded += self.queued.len() as u64;
        self.queued.clear();
        if self.adapter.cancel_held() {
            self.accounts.cancelled += 1;
        }
        if let Some(mut held) = self.held.take() {
            self.release(held.reserved);
            held.reserved = 0;
            self.late = Some(held);
        }
        self.sink.request_revoke_at_or_below(epoch);
        self.pause = PauseState::Draining { epoch };
        epoch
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

    fn finish(
        &mut self,
        ticket: Ticket,
        candidate: Candidate,
        reserved: usize,
        monotonic_start_ns: u64,
        wall_start_ns: u64,
    ) -> CaptureOutcome {
        if let Err(reason) = self.gate.validate(&ticket, &candidate.identity) {
            self.release(reserved);
            self.accounts.discarded += 1;
            return CaptureOutcome::Denied(reason);
        }
        if exceeds_size_limit(ticket.allowance(), &candidate) {
            self.release(reserved);
            return CaptureOutcome::Gap(GapReason::SizeLimit);
        }
        let image = matches!(ticket.allowance(), Allowance::Image { .. });
        let encoding = if image { IMAGE_ENCODING } else { TEXT_ENCODING };
        let projection_version = if image {
            IMAGE_PROJECTION
        } else {
            TEXT_PROJECTION
        };
        let modality = if image {
            Modality::Image
        } else {
            Modality::Text
        };
        let id = mint_submission_id();
        let workspace = ticket.workspace().clone();
        let bytes = candidate.into_bytes();
        let keyed_digest = payload_digest(&workspace, modality, encoding, &bytes);
        let monotonic_end_ns = self.gate.now_ns().max(monotonic_start_ns.saturating_add(1));
        let wall_end_ns = wall_now_ns().max(wall_start_ns.saturating_add(1));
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
                image,
            },
            &|source, epochs| {
                self.gate
                    .recheck(source, epochs)
                    .map_err(DenyReason::gap_reason)
            },
        );
        self.release(reserved);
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
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .expect("urandom");
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    SubmissionId::parse(&format!(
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
    .expect("uuid v4")
}
