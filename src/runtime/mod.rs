//! Synthetic capture runtime (M1.1-B).
//!
//! The adapter reads only after a lease is claimed. Denied capture never
//! reaches acquisition. Delivery is in-memory through [`sink::TestSink`].
//! Pause-barrier conformance is the next stacked change.

use std::io::Read;

use crate::policy::admission::{Decision, DenyReason, Request, Ticket, Want};
use crate::policy::identity::SourceIdentity;
use crate::policy::ids::{BootId, DeviceId, GapReason, Modality, SourceId, SubmissionId};
use crate::policy::scripted::ScriptedGate;

use self::adapter::{AcquireStart, Candidate, FakeAdapter};
use self::sink::{
    SYNTHETIC_BOOT, SYNTHETIC_DEVICE, Submission, TEXT_ENCODING, TEXT_PROJECTION, TestSink,
    payload_digest, wall_now_ns, wall_utc,
};

pub mod adapter;
pub mod sink;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Accounts {
    pub attempts: u64,
    pub denied: u64,
    pub admitted: u64,
    pub acquired: u64,
    pub discarded: u64,
}

#[derive(Debug)]
pub enum CaptureOutcome {
    Submitted(SubmissionId),
    Held,
    Denied(DenyReason),
    Gap(GapReason),
}

pub struct CaptureRuntime {
    gate: ScriptedGate,
    adapter: FakeAdapter,
    sink: TestSink,
    held: Option<Held>,
    accounts: Accounts,
}

struct Held {
    ticket: Ticket,
    monotonic_start_ns: u64,
    wall_start_ns: u64,
}

impl CaptureRuntime {
    pub fn new(gate: ScriptedGate) -> Self {
        Self {
            gate,
            adapter: FakeAdapter::new(),
            sink: TestSink::new(),
            held: None,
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

    pub fn sink(&self) -> &TestSink {
        &self.sink
    }

    pub fn accounts(&self) -> Accounts {
        self.accounts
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
        if matches!(want, Want::Image(_)) {
            return CaptureOutcome::Gap(GapReason::AdapterUnavailable);
        }
        if self.held.is_some() {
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

        let monotonic_start_ns = self.gate.now_ns();
        let wall_start_ns = wall_now_ns();
        match self.adapter.acquire() {
            AcquireStart::Failed => CaptureOutcome::Gap(GapReason::AdapterUnavailable),
            AcquireStart::Held => {
                self.held = Some(Held {
                    ticket,
                    monotonic_start_ns,
                    wall_start_ns,
                });
                CaptureOutcome::Held
            }
            AcquireStart::Delivered(candidate) => {
                self.accounts.acquired += 1;
                self.finish(ticket, candidate, monotonic_start_ns, wall_start_ns)
            }
        }
    }

    /// Complete a held acquisition. A stale ticket is discarded, not retained.
    pub fn complete_held(&mut self) -> CaptureOutcome {
        let held = match self.held.take() {
            Some(held) => held,
            None => return CaptureOutcome::Gap(GapReason::AdapterUnavailable),
        };
        let candidate = match self.adapter.take_held() {
            Some(candidate) => candidate,
            None => return CaptureOutcome::Gap(GapReason::AdapterUnavailable),
        };
        self.accounts.acquired += 1;
        self.finish(
            held.ticket,
            candidate,
            held.monotonic_start_ns,
            held.wall_start_ns,
        )
    }

    fn finish(
        &mut self,
        ticket: Ticket,
        candidate: Candidate,
        monotonic_start_ns: u64,
        wall_start_ns: u64,
    ) -> CaptureOutcome {
        if let Err(reason) = self.gate.validate(&ticket, &candidate.identity) {
            self.accounts.discarded += 1;
            return CaptureOutcome::Denied(reason);
        }
        let id = mint_submission_id();
        let workspace = ticket.workspace().clone();
        let bytes = candidate.into_bytes();
        let keyed_digest = payload_digest(&workspace, Modality::Text, TEXT_ENCODING, &bytes);
        let monotonic_end_ns = self.gate.now_ns().max(monotonic_start_ns.saturating_add(1));
        let wall_end_ns = wall_now_ns().max(wall_start_ns.saturating_add(1));
        CaptureOutcome::Submitted(self.sink.submit(Submission {
            id,
            workspace,
            source: ticket.source().clone(),
            identity: ticket.identity().clone(),
            epochs: ticket.epochs(),
            grants: ticket.grants().to_vec(),
            retention: ticket.allowance().retention_class(),
            device: DeviceId::parse(SYNTHETIC_DEVICE).expect("fixture device"),
            boot: BootId::parse(SYNTHETIC_BOOT).expect("fixture boot"),
            modality: Modality::Text,
            encoding: TEXT_ENCODING,
            projection_version: TEXT_PROJECTION,
            keyed_digest,
            wall_start_utc: wall_utc(wall_start_ns),
            wall_end_utc: wall_utc(wall_end_ns),
            monotonic_start_ns,
            monotonic_end_ns,
            bytes,
        }))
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
