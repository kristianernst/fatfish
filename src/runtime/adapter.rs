//! Synthetic adapter. It produces in-memory candidates and never talks to an
//! OS capture API. The runtime must not call [`FakeAdapter::acquire`] unless
//! a lease has already been claimed.

use crate::policy::identity::SourceIdentity;
use serde_json::json;
use zeroize::Zeroize;

use super::sink::{AX_TEXT_PROJECTION, Item, TEXT_PROJECTION};

pub struct Candidate {
    pub identity: SourceIdentity,
    bytes: Vec<u8>,
    input_pixels: u64,
    pub(super) projection: &'static str,
    pub(super) limits_reached: &'static [&'static str],
    pub(super) item: Option<Box<Item>>,
    /// When the item happened, in Unix ns, if not now (a backfilled commit).
    pub(super) wall_ns: Option<u64>,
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

pub fn approved_text_utf8_bytes(bytes: &[u8]) -> Option<usize> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let blocks = value.get("blocks")?.as_array()?;
    if blocks.is_empty() {
        return None;
    }
    let mut n = 0usize;
    for block in blocks {
        n = n.saturating_add(block.get("text")?.as_str()?.len());
    }
    Some(n)
}

/// 1x1 RGB PNG. Default AutomaticNative bytes; `set_payload_len` still wins.
pub const SYNTHETIC_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x60, 0x60, 0x60, 0x00,
    0x00, 0x00, 0x04, 0x00, 0x01, 0xF6, 0x17, 0x38, 0x55, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

impl Candidate {
    pub(super) fn synthetic(identity: SourceIdentity) -> Self {
        Self::from_parts(identity, approved_text("synthetic"), 0)
    }

    fn from_parts(identity: SourceIdentity, bytes: Vec<u8>, input_pixels: u64) -> Self {
        Self {
            identity,
            bytes,
            input_pixels,
            projection: TEXT_PROJECTION,
            limits_reached: &[],
            item: None,
            wall_ns: None,
        }
    }

    /// Text an agent feeder hands in, with its display-only item.
    pub fn agent_text(identity: SourceIdentity, text: &str, item: Item) -> Self {
        let mut candidate = Self::from_parts(identity, approved_text(text), 0);
        candidate.item = Some(Box::new(item));
        candidate
    }

    /// Stamps the item at `wall_ns` (start and end) instead of the capture's own wall time.
    pub fn captured_at(mut self, wall_ns: Option<u64>) -> Self {
        self.wall_ns = wall_ns;
        self
    }

    pub fn ax_text(
        identity: SourceIdentity,
        bytes: Vec<u8>,
        limits_reached: &'static [&'static str],
    ) -> Self {
        Self {
            identity,
            bytes,
            input_pixels: 0,
            projection: AX_TEXT_PROJECTION,
            limits_reached,
            item: None,
            wall_ns: None,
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
    payload: Option<Vec<u8>>,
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

    pub fn set_payload_len(&mut self, len: usize) {
        self.payload = Some(vec![b's'; len]);
    }

    pub fn set_payload(&mut self, bytes: Vec<u8>) {
        self.payload = Some(bytes);
    }

    pub fn payload_len(&self) -> usize {
        self.encoded_len(false)
    }

    pub(super) fn encoded_len(&self, image: bool) -> usize {
        match &self.payload {
            Some(bytes) => bytes.len(),
            None if image => SYNTHETIC_PNG.len(),
            None => approved_text("synthetic").len(),
        }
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

    pub fn acquire(&mut self, image: bool) -> AcquireStart {
        self.acquires += 1;
        let identity = match self.resolved.clone() {
            Some(identity) => identity,
            None => return AcquireStart::Failed,
        };
        let next = self.next;
        self.next = Next::Immediate;
        let candidate = self.candidate(identity, image);
        match next {
            Next::Hold => {
                self.held = Some(candidate);
                AcquireStart::Held
            }
            Next::Immediate => AcquireStart::Delivered(candidate),
        }
    }

    fn candidate(&self, identity: SourceIdentity, image: bool) -> Candidate {
        let bytes = match &self.payload {
            Some(bytes) => bytes.clone(),
            None if image => SYNTHETIC_PNG.to_vec(),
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
