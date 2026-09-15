//! The admission contract: what the capture runtime asks for, and what it gets
//! back. `contracts/policy-authority.md` states the semantics; this file states
//! the shape.
//!
//! [`Ticket::issue`] is callable only from inside `crate::policy`, and the
//! authority is its only caller. A ticket is never deserialized, never
//! reconstructed from a stored row, never copied, and never widened after issue.
//! It names the identity it was admitted for, so a read can prove it concerns
//! the resource that was authorized rather than an adjacent one.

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

/// How many grants may authorize one read. `observation.schema.json` caps
/// `authorization.grant_ids` at eight, and a read whose provenance cannot be
/// recorded is not a read that should happen: the alternative is discovering it
/// at the commit boundary, after the content has already been acquired.
pub const MAX_AUTHORIZING_GRANTS: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImageCaptureMode {
    /// Owner-invoked, previewed, explicitly saved (§10.3). The lease covers the
    /// acquisition only. Review can take up to a minute, so what a save is
    /// checked against is the frozen-candidate capability, not this lease.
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

/// An in-process capability for one bounded read (§6.2). It is not
/// serializable, not derivable from a stored row, and carries no bearer secret.
///
/// It is also not `Clone`. A lease authorizes one read of one identity, and the
/// authority spends it when that read begins; copying it would make "one read"
/// a description rather than a rule.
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
    /// The only way a ticket comes into existence, callable only from inside
    /// `crate::policy` and used only by the authority, after the §5.2
    /// evaluation has already succeeded.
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

    /// Identifies this one lease for the whole of its life. The authority uses
    /// it to tell a first read from a second one.
    pub fn lease(&self) -> u64 {
        self.lease
    }

    pub fn workspace(&self) -> &WorkspaceId {
        &self.workspace
    }

    pub fn source(&self) -> &SourceId {
        &self.source
    }

    /// The identity this lease was admitted for, in full — process, window,
    /// document, tab and path included, not just the enrolled source. A read
    /// aimed at anything else is a different resource, whether or not the
    /// authority has observed the change yet (§6.2).
    pub fn identity(&self) -> &SourceIdentity {
        &self.identity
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
    /// More grants matched than [`MAX_AUTHORIZING_GRANTS`], so the provenance of
    /// the read could not be recorded in full.
    TooManyGrants,
    /// This `source_id` is enrolled against a different identity.
    SourceRebound,
    /// The source epoch moved after the ticket was issued: navigation, window
    /// replacement, or an explicit source change.
    SourceChanged,
    /// The policy or session epoch moved after the ticket was issued.
    EpochChanged,
    /// The ticket outlived [`TICKET_TTL_NS`].
    TicketExpired,
    /// The lease already paid for its one read. A second acquisition needs a
    /// second admission.
    LeaseConsumed,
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
            | DenyReason::TooManyGrants
            | DenyReason::EpochChanged
            | DenyReason::LeaseConsumed
            | DenyReason::EpochExhausted => GapReason::PolicyExcluded,
        }
    }
}
