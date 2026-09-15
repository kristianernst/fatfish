//! Admission request, ticket, and deny reasons. Semantics: `contracts/policy-authority.md`.

use super::epoch::Epochs;
use super::identity::SourceIdentity;
use super::ids::{GapReason, GrantId, Modality, RetentionClass, SourceId, WorkspaceId};

pub const MAX_TEXT_UTF8_BYTES: usize = 262_144;
pub const MAX_STRUCTURED_TEXT_BYTES: usize = 524_288;
pub const MAX_INPUT_PIXELS: u64 = 8_000_000;
pub const MAX_ENCODED_IMAGE_BYTES: usize = 4_194_304;

pub const TICKET_TTL_NS: u64 = 2_000_000_000;

/// Cap on `authorization.grant_ids`; refuse before acquire if provenance would
/// not fit.
pub const MAX_AUTHORIZING_GRANTS: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImageCaptureMode {
    Reviewed,
    AutomaticNative,
}

/// Modality and image mode together so "text with a capture mode" cannot be
/// expressed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Want {
    Text,
    Image(ImageCaptureMode),
}

pub struct Request<'a> {
    pub source: &'a SourceId,
    pub identity: &'a SourceIdentity,
    pub want: Want,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Allowance {
    Text {
        max_utf8_bytes: usize,
        max_structured_bytes: usize,
    },
    Image {
        mode: ImageCaptureMode,
        max_input_pixels: u64,
        max_encoded_bytes: usize,
    },
}

impl Allowance {
    fn for_want(want: Want) -> Self {
        match want {
            Want::Text => Allowance::Text {
                max_utf8_bytes: MAX_TEXT_UTF8_BYTES,
                max_structured_bytes: MAX_STRUCTURED_TEXT_BYTES,
            },
            Want::Image(mode) => Allowance::Image {
                mode,
                max_input_pixels: MAX_INPUT_PIXELS,
                max_encoded_bytes: MAX_ENCODED_IMAGE_BYTES,
            },
        }
    }

    pub fn modality(self) -> Modality {
        match self {
            Allowance::Text { .. } => Modality::Text,
            Allowance::Image { .. } => Modality::Image,
        }
    }

    pub fn retention_class(self) -> RetentionClass {
        match self {
            Allowance::Text { .. } => RetentionClass::Text,
            Allowance::Image { .. } => RetentionClass::Image,
        }
    }
}

/// One-read in-process capability. Not serializable, not reconstructable from a
/// stored row, and not `Clone`: copying would make "one read" a description.
#[derive(Debug)]
pub struct Ticket {
    lease: u64,
    workspace: WorkspaceId,
    source: SourceId,
    identity: SourceIdentity,
    grants: Vec<GrantId>,
    epochs: Epochs,
    allowance: Allowance,
    expires_ns: u64,
}

impl Ticket {
    pub(super) fn issue(
        lease: u64,
        request: &Request<'_>,
        workspace: WorkspaceId,
        grants: Vec<GrantId>,
        epochs: Epochs,
        issued_ns: u64,
    ) -> Self {
        Self {
            lease,
            workspace,
            source: request.source.clone(),
            identity: request.identity.clone(),
            grants,
            epochs,
            allowance: Allowance::for_want(request.want),
            expires_ns: issued_ns.saturating_add(TICKET_TTL_NS),
        }
    }

    pub fn lease(&self) -> u64 {
        self.lease
    }

    pub fn workspace(&self) -> &WorkspaceId {
        &self.workspace
    }

    pub fn source(&self) -> &SourceId {
        &self.source
    }

    pub fn identity(&self) -> &SourceIdentity {
        &self.identity
    }

    pub fn grants(&self) -> &[GrantId] {
        &self.grants
    }

    pub fn epochs(&self) -> Epochs {
        self.epochs
    }

    pub fn allowance(&self) -> Allowance {
        self.allowance
    }

    pub fn is_expired(&self, now_ns: u64) -> bool {
        now_ns >= self.expires_ns
    }

    pub(super) fn expires_ns(&self) -> u64 {
        self.expires_ns
    }
}

/// A decision is matched and dropped where it is returned, so the size gap
/// between a lease and a one-byte reason is not worth putting an authorization
/// behind a pointer.
#[expect(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum Decision {
    Admit(Ticket),
    Deny(DenyReason),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DenyReason {
    NoActivePolicy,
    CaptureDisabled,
    Paused,
    SessionUnverified,
    PermissionMissing,
    StorageBlocked,
    HardExcluded,
    InvalidIdentity,
    PrivateBrowsing,
    AdapterRouting,
    AmbiguousWorkspace,
    ExplicitDeny,
    NoGrant,
    ModalityNotGranted,
    TooManyGrants,
    SourceRebound,
    SourceChanged,
    EpochChanged,
    TicketExpired,
    LeaseConsumed,
    EpochExhausted,
}

impl DenyReason {
    /// Coarse `coverage_gaps.reason`. Runtime-owned reasons are not mapped here.
    pub fn gap_reason(self) -> GapReason {
        match self {
            DenyReason::Paused => GapReason::Paused,
            DenyReason::SessionUnverified => GapReason::SessionUnverified,
            DenyReason::PermissionMissing => GapReason::PermissionMissing,
            DenyReason::StorageBlocked => GapReason::StorageBlocked,
            DenyReason::InvalidIdentity | DenyReason::SourceRebound | DenyReason::SourceChanged => {
                GapReason::SourceChanged
            }
            DenyReason::TicketExpired => GapReason::Timeout,
            DenyReason::NoActivePolicy
            | DenyReason::CaptureDisabled
            | DenyReason::HardExcluded
            | DenyReason::PrivateBrowsing
            | DenyReason::AdapterRouting
            | DenyReason::AmbiguousWorkspace
            | DenyReason::ExplicitDeny
            | DenyReason::NoGrant
            | DenyReason::ModalityNotGranted
            | DenyReason::TooManyGrants
            | DenyReason::EpochChanged
            | DenyReason::LeaseConsumed
            | DenyReason::EpochExhausted => GapReason::PolicyExcluded,
        }
    }
}
