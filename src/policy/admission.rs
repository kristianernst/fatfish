//! The admission contract: what the capture runtime asks for, and what it gets
//! back. `contracts/policy-authority.md` states the semantics; this file states
//! the shape.
//!
//! A [`Ticket`] has no constructor anywhere in this change: nothing can mint one
//! yet. The authority that evaluates §5.2 and issues it lands next, inside
//! `crate::policy`, and stays the only issuer. A ticket is never deserialized,
//! never reconstructed from a stored row, and never widened after issue.

use super::epoch::Epochs;
use super::identity::SourceIdentity;
use super::ids::{GapReason, GrantId, Modality, RetentionClass, SourceId, WorkspaceId};

/// Per-capture caps, mirroring `examples/policy.example.toml` and §8.1/§10.6.
/// They are stamped into the ticket so the runtime enforces the authority's
/// number, not its own.
pub const MAX_TEXT_UTF8_BYTES: usize = 262_144;
pub const MAX_STRUCTURED_TEXT_BYTES: usize = 524_288;
pub const MAX_INPUT_PIXELS: u64 = 8_000_000;
pub const MAX_ENCODED_IMAGE_BYTES: usize = 4_194_304;

/// A ticket authorizes one bounded read, not a session. §7.1 forces a text
/// attempt after at most 2 s of continuously changing content, so a ticket older
/// than that is describing a state nobody asked about any more.
pub const TICKET_TTL_NS: u64 = 2_000_000_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImageCaptureMode {
    /// Owner-invoked, previewed, explicitly saved (§10.3).
    Reviewed,
    /// Rate-limited whole-window snapshots of a fully approved native window
    /// (§10.5). Never available for browsers or path-scoped editors.
    AutomaticNative,
}

/// What a request asks for. Modality and image mode travel together so that
/// "text with a capture mode" cannot be expressed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Want {
    Text,
    Image(ImageCaptureMode),
}

impl Want {
    pub fn modality(self) -> Modality {
        match self {
            Want::Text => Modality::Text,
            Want::Image(_) => Modality::Image,
        }
    }
}

pub struct Request<'a> {
    pub source: &'a SourceId,
    pub identity: &'a SourceIdentity,
    pub want: Want,
}

/// The caps and modality a ticket carries. The runtime must refuse a candidate
/// that exceeds them and record a `size_limit` gap.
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

/// An in-process capability (§6.2). It is not serializable, not derivable from a
/// stored row, and carries no bearer secret: validity is the live epoch triple
/// plus expiry, checked by the authority that issued it.
#[derive(Clone, Debug)]
pub struct Ticket {
    workspace: WorkspaceId,
    source: SourceId,
    grants: Vec<GrantId>,
    epochs: Epochs,
    allowance: Allowance,
    expires_ns: u64,
}

impl Ticket {
    pub fn workspace(&self) -> &WorkspaceId {
        &self.workspace
    }

    pub fn source(&self) -> &SourceId {
        &self.source
    }

    /// Every grant that had to permit this read. The runtime copies these into
    /// `authorization.grant_ids`; they are provenance, never a capability.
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
}

#[derive(Debug)]
pub enum Decision {
    Admit(Ticket),
    Deny(DenyReason),
}

/// Why the authority refused, at admission or at any later revalidation. The
/// owner-facing distinctions of §6.1 live here; the persisted gap keeps only the
/// coarse class returned by [`DenyReason::gap_reason`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DenyReason {
    /// No compiled policy is active: before enrollment, or after a corrupt or
    /// unreadable policy at startup (SEC-14). Never an allow-all fallback.
    NoActivePolicy,
    /// A valid policy says capture is off.
    CaptureDisabled,
    /// Pause is in effect, or the persisted pause survived a restart.
    Paused,
    /// Lock, sleep, switch, or unknown session state.
    SessionUnverified,
    /// The OS permission this modality needs is absent or was revoked.
    PermissionMissing,
    /// The journal writer cannot accept work.
    StorageBlocked,
    /// A built-in exclusion matched: policy cannot grant it.
    HardExcluded,
    /// Identity failed the shape and extent rules, or an editor resource could
    /// not be canonicalized.
    InvalidIdentity,
    /// A private browsing context cannot produce a persisted observation.
    PrivateBrowsing,
    /// Generic native capture aimed at a recognized browser or a path-scoped
    /// editor. A coarser adapter never inherits a finer adapter's scope (§8.3).
    AdapterRouting,
    /// Matching grants disagree about the workspace. Suppress, never guess.
    AmbiguousWorkspace,
    /// An explicit deny rule matched. Deny wins over any allow (INV-02).
    ExplicitDeny,
    /// No grant matched this identity.
    NoGrant,
    /// Grants matched, but not for this modality or capture mode (INV-07).
    ModalityNotGranted,
    /// This `source_id` is enrolled against a different identity.
    SourceRebound,
    /// The source epoch moved after the ticket was issued: navigation, window
    /// replacement, or an explicit source change.
    SourceChanged,
    /// The policy or session epoch moved after the ticket was issued.
    EpochChanged,
    /// The ticket outlived [`TICKET_TTL_NS`].
    TicketExpired,
    /// Epoch space is exhausted, so outstanding work can no longer be
    /// invalidated. Blocking is the only safe answer.
    EpochExhausted,
}

impl DenyReason {
    /// The coarse class a suppressed capture is recorded under. The remaining
    /// `coverage_gaps.reason` values (`adapter_unavailable`, `timeout` from a
    /// native call, `queue_full`, `size_limit`, `sampling_gap`) belong to the
    /// capture runtime, which owns the conditions that produce them.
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
            | DenyReason::EpochChanged
            | DenyReason::EpochExhausted => GapReason::PolicyExcluded,
        }
    }
}
