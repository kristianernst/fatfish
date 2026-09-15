//! Synthetic adapter. It produces in-memory candidates and never talks to an
//! OS capture API. The runtime must not call [`FakeAdapter::acquire`] unless
//! a lease has already been claimed.

use crate::policy::identity::SourceIdentity;
use serde_json::json;
use zeroize::Zeroize;

pub struct Candidate {
    pub identity: SourceIdentity,
    bytes: Vec<u8>,
    input_pixels: u64,
}

pub fn approved_text(text: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "schema_version": 1,
        "encoding": "UTF-8",
        "stage": "approved_projection",
        "offset_unit": "utf8_bytes",
        "blocks": [{
            "block_id": "b1",
            "order": 0,
            "role": "unknown",
            "text": text,
            "visibility": "window_text"
        }]
    }))
    .expect("approved text json")
}

impl Candidate {
    pub(super) fn synthetic(identity: SourceIdentity) -> Self {
        Self::from_parts(identity, approved_text("synthetic"), 0)
    }

    fn from_parts(identity: SourceIdentity, bytes: Vec<u8>, input_pixels: u64) -> Self {
        Self {
            identity,
            bytes,
            input_pixels,
        }
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn input_pixels(&self) -> u64 {
        self.input_pixels
    }

    pub fn into_bytes(mut self) -> Vec<u8> {
        std::mem::take(&mut self.bytes)
    }
}

impl Drop for Candidate {
    fn drop(&mut self) {
        self.bytes.zeroize();
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Next {
    #[default]
    Immediate,
    Hold,
    Fail,
}

pub enum AcquireStart {
    Delivered(Candidate),
    Held,
    Failed,
}

#[derive(Default)]
pub struct FakeAdapter {
    acquires: u64,
    resolved: Option<SourceIdentity>,
    next: Next,
    held: Option<Candidate>,
    payload_len: Option<usize>,
    input_pixels: u64,
}

impl FakeAdapter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Identity the runtime must hand to `claim`. Setting this independently
    /// of the admission request is what keeps that check from being a tautology
    /// (`contracts/policy-authority.md` §3).
    pub fn set_resolved(&mut self, identity: SourceIdentity) {
        self.resolved = Some(identity);
    }

    pub fn resolved(&self) -> Option<&SourceIdentity> {
        self.resolved.as_ref()
    }

    pub fn hold_next(&mut self) {
        self.next = Next::Hold;
    }

    pub fn fail_next(&mut self) {
        self.next = Next::Fail;
    }

    pub fn set_payload_len(&mut self, len: usize) {
        self.payload_len = Some(len);
    }

    pub fn payload_len(&self) -> usize {
        self.payload_len
            .unwrap_or_else(|| approved_text("synthetic").len())
    }

    pub fn set_input_pixels(&mut self, pixels: u64) {
        self.input_pixels = pixels;
    }

    pub fn input_pixels(&self) -> u64 {
        self.input_pixels
    }

    pub fn acquire_count(&self) -> u64 {
        self.acquires
    }

    pub fn acquire(&mut self) -> AcquireStart {
        self.acquires += 1;
        let identity = match self.resolved.clone() {
            Some(identity) => identity,
            None => return AcquireStart::Failed,
        };
        let next = self.next;
        self.next = Next::Immediate;
        let candidate = self.candidate(identity);
        match next {
            Next::Fail => AcquireStart::Failed,
            Next::Hold => {
                self.held = Some(candidate);
                AcquireStart::Held
            }
            Next::Immediate => AcquireStart::Delivered(candidate),
        }
    }

    fn candidate(&self, identity: SourceIdentity) -> Candidate {
        let bytes = match self.payload_len {
            Some(len) => vec![b's'; len],
            None => approved_text("synthetic"),
        };
        Candidate::from_parts(identity, bytes, self.input_pixels)
    }

    pub fn take_held(&mut self) -> Option<Candidate> {
        self.held.take()
    }

    pub fn cancel_held(&mut self) -> bool {
        self.held.take().is_some()
    }
}
