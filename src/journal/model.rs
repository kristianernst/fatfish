use serde_json::Value;
use zeroize::Zeroizing;

use crate::ids::{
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

impl Drop for JournalSubmission {
    fn drop(&mut self) {
        super::schema::zeroize_json(&mut self.metadata);
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum Outcome {
    Committed {
        observation_id: String,
        device_sequence: u64,
    },
    Rejected(GapReason),
    Superseded {
        observation_id: String,
    },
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

/// Read filters, pushed into SQL: captured at or after `since` (RFC 3339),
/// from any of `feeders` (empty means every feeder), and optionally only items
/// with a retained live image payload (`images_only`).
#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub since: Option<String>,
    pub feeders: Vec<Feeder>,
    pub images_only: bool,
}

/// A stored coverage gap. Content-free by schema: `feeder` names the feeder or none.
pub struct Gap {
    pub gap_id: String,
    pub wall_start_utc: String,
    pub wall_end_utc: String,
    pub reason: String,
    pub feeder: Option<String>,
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
        super::schema::zeroize_json(&mut self.envelope);
    }
}

pub(crate) struct SensitiveJson(pub Value);
impl Drop for SensitiveJson {
    fn drop(&mut self) {
        super::schema::zeroize_json(&mut self.0);
    }
}
