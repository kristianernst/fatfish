//! In-memory journal stand-in. Bytes stay in process; nothing is written to
//! disk. Terminal outcomes follow `contracts/journal-handoff.md` §3.

use crate::policy::epoch::Epochs;
use crate::policy::identity::SourceIdentity;
use crate::policy::ids::{GrantId, Modality, RetentionClass, SourceId, SubmissionId, WorkspaceId};
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

pub const TEXT_ENCODING: &str = "approved-text-json";
pub const TEXT_PROJECTION: &str = "synthetic-text/1";

pub struct Submission {
    pub id: SubmissionId,
    pub workspace: WorkspaceId,
    pub source: SourceId,
    pub identity: SourceIdentity,
    pub epochs: Epochs,
    pub grants: Vec<GrantId>,
    pub retention: RetentionClass,
    pub encoding: &'static str,
    pub projection_version: &'static str,
    pub keyed_digest: [u8; 32],
    pub wall_start_utc: String,
    pub wall_end_utc: String,
    pub monotonic_start_ns: u64,
    pub monotonic_end_ns: u64,
    pub bytes: Vec<u8>,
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

#[derive(Default)]
pub struct TestSink {
    retained: Vec<Retained>,
}

impl TestSink {
    pub fn new() -> Self {
        Self::default()
    }

    /// Accept and commit in one step. B2 replaces this with an accept that can
    /// stall, fail, or wait for `quiesced`. The caller supplies `submission.id`.
    pub fn submit(&mut self, mut submission: Submission) -> SubmissionId {
        let id = submission.id;
        let bytes = std::mem::take(&mut submission.bytes);
        self.retained.push(Retained {
            id: id.clone(),
            workspace: submission.workspace,
            source: submission.source,
            identity: submission.identity,
            epochs: submission.epochs,
            grants: submission.grants,
            retention: submission.retention,
            encoding: submission.encoding,
            projection_version: submission.projection_version,
            keyed_digest: submission.keyed_digest,
            wall_start_utc: submission.wall_start_utc,
            wall_end_utc: submission.wall_end_utc,
            monotonic_start_ns: submission.monotonic_start_ns,
            monotonic_end_ns: submission.monotonic_end_ns,
            bytes,
        });
        id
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
}

pub fn wall_utc(ns: u64) -> String {
    let secs = ns / 1_000_000_000;
    let nano = ns % 1_000_000_000;
    let h = (secs / 3600) % 24;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    format!("2026-01-01T{h:02}:{m:02}:{s:02}.{nano:09}Z")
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
