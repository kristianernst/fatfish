//! In-memory journal stand-in. Bytes stay in process; nothing is written to
//! disk. Terminal outcomes follow `contracts/journal-handoff.md` §3.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::policy::epoch::Epochs;
use crate::policy::identity::SourceIdentity;
use crate::policy::ids::{
    BootId, DeviceId, GrantId, Modality, RetentionClass, SourceId, SubmissionId, WorkspaceId,
};
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

pub const TEXT_ENCODING: &str = "approved-text-json";
pub const TEXT_PROJECTION: &str = "synthetic-text/1";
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

pub fn wall_now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("wall clock")
        .as_nanos() as u64
}

pub fn wall_utc(ns: u64) -> String {
    let secs = (ns / 1_000_000_000) as i64;
    let nano = ns % 1_000_000_000;
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400) as u64;
    let (y, m, d) = civil_from_days(days);
    let h = sod / 3600;
    let min = (sod % 3600) / 60;
    let s = sod % 60;
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}.{nano:09}Z")
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m, d)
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
