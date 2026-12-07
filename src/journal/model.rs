use serde::Serialize;
use serde_json::Value;
use zeroize::Zeroizing;

use crate::policy::epoch::Epochs;
use crate::policy::ids::{
    BootId, DeviceId, Feeder, GapReason, Modality, RetentionClass, SourceId, SubmissionId,
    WorkspaceId,
};

pub struct Payload {
    pub modality: Modality,
    pub encoding: String,
    pub projection_version: String,
    pub keyed_digest: [u8; 32],
    pub bytes: Zeroizing<Vec<u8>>,
    pub dhash: Option<Vec<u8>>,
}

pub struct AppshotMeta {
    pub tiled_dhash: Option<[u8; 128]>,
    pub pinned: bool,
}

pub struct StoredImage {
    pub observation_id: String,
    pub encoding: String,
    pub width: u32,
    pub height: u32,
    pub bytes: Zeroizing<Vec<u8>>,
}

pub struct JournalSubmission {
    pub id: SubmissionId,
    pub workspace: WorkspaceId,
    pub source: SourceId,
    pub epochs: Epochs,
    pub device: DeviceId,
    pub boot: BootId,
    pub wall_start_utc: String,
    pub wall_end_utc: String,
    pub monotonic_start_ns: u64,
    pub monotonic_end_ns: u64,
    pub retention: RetentionClass,
    pub metadata: Value,
    pub payloads: Vec<Payload>,
    pub appshot_meta: Option<AppshotMeta>,
}

impl JournalSubmission {
    pub(crate) fn byte_len(&self) -> usize {
        Self::json_bytes(&self.metadata).saturating_add(
            self.payloads
                .iter()
                .map(|payload| {
                    payload
                        .bytes
                        .len()
                        .saturating_add(payload.encoding.len())
                        .saturating_add(payload.projection_version.len())
                        .saturating_add(payload.keyed_digest.len())
                })
                .sum(),
        )
    }

    fn json_bytes(value: &Value) -> usize {
        match value {
            Value::Null | Value::Bool(_) => 4,
            Value::Number(n) => n.to_string().len(),
            Value::String(s) => s.len(),
            Value::Array(items) => items.iter().map(Self::json_bytes).sum(),
            Value::Object(fields) => fields
                .iter()
                .map(|(key, value)| key.len().saturating_add(Self::json_bytes(value)))
                .sum(),
        }
    }
}
impl Drop for JournalSubmission {
    fn drop(&mut self) {
        erase_json(&mut self.metadata);
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum Acceptance {
    Accepted(SubmissionId),
    Terminal(Outcome),
}

#[derive(Debug, Eq, PartialEq)]
pub enum Outcome {
    Committed {
        observation_id: String,
        device_sequence: u64,
    },
    RejectedBeforeAccept(GapReason),
    Superseded {
        observation_id: String,
    },
    RevokedInFlight(GapReason),
    WriteFailed,
}

pub enum Forget {
    Period {
        workspace: WorkspaceId,
        start_utc: String,
        end_utc: String,
    },
    Source {
        workspace: WorkspaceId,
        source: SourceId,
    },
    Workspace(WorkspaceId),
    /// One stored item, by the observation id that search and recent return.
    Item {
        workspace: WorkspaceId,
        observation_id: String,
    },
    /// Stored items matching `$.item.ref` (and `onboard:<slug>:*` children for an onboard ref).
    Ref {
        workspace: WorkspaceId,
        reference: String,
    },
    All,
}

/// Read filters, pushed into SQL: captured at or after `since` (RFC 3339), and
/// from any of `feeders` (empty means every feeder).
#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub since: Option<String>,
    pub feeders: Vec<Feeder>,
}

/// A stored coverage gap. Content-free by schema: `feeder` is `git`, `note` or none.
pub struct Gap {
    pub gap_id: String,
    pub wall_start_utc: String,
    pub wall_end_utc: String,
    pub reason: String,
    pub feeder: Option<String>,
}

#[derive(Serialize)]
pub struct Inspection {
    pub observations: u64,
    pub text_payloads: u64,
    pub image_payloads: u64,
    pub text_bytes: u64,
    pub image_bytes: u64,
    pub oldest_evidence_utc: Option<String>,
    pub directory_bytes: u64,
    pub cleanup_pending: bool,
    pub paused: bool,
    /// An upgrade marker outlived a successful open: its unlink (or the copy's re-stamp) keeps
    /// failing, so every open re-stamps the pre-upgrade copy and it never expires on its own.
    /// `fatfish status` must surface it.
    pub upgrade_marker_stuck: bool,
}

/// In-memory inspector result. No Debug/Serialize: content never becomes a log.
pub struct Record {
    pub envelope: Value,
    pub text: Option<Zeroizing<String>>,
    pub text_availability: &'static str,
    pub image_availability: &'static str,
}
impl Drop for Record {
    fn drop(&mut self) {
        erase_json(&mut self.envelope);
    }
}

pub(crate) struct SensitiveJson(pub Value);
impl Drop for SensitiveJson {
    fn drop(&mut self) {
        erase_json(&mut self.0);
    }
}

pub(crate) fn erase_json(value: &mut Value) {
    super::schema::zeroize_json(value);
}
