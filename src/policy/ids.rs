//! Typed identifiers and the shared reason vocabulary.
//!
//! Every identifier is validated on construction against the pattern its JSON
//! boundary already declares in `contracts/observation.schema.json`, so a parsed
//! value is always representable in a persisted envelope. None of these types
//! has a `Default`: an absent identity is a deny, not an empty string.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Content-free rejection code. It never carries the rejected value, because
/// §18 forbids source text, paths and locators in diagnostics.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidId(&'static str);

impl InvalidId {
    pub(super) const fn new(code: &'static str) -> Self {
        Self(code)
    }

    pub fn code(self) -> &'static str {
        self.0
    }
}

impl fmt::Display for InvalidId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for InvalidId {}

fn is_label(value: &str, max: usize) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= max
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
}

fn is_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, b)| match index {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
        })
}

macro_rules! string_id {
    ($(#[$attr:meta])* $name:ident, $code:literal, $valid:expr) => {
        $(#[$attr])*
        #[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd)]
        #[serde(try_from = "String")]
        pub struct $name(String);

        impl $name {
            pub fn parse(value: &str) -> Result<Self, InvalidId> {
                let valid: fn(&str) -> bool = $valid;
                if valid(value) {
                    Ok(Self(value.to_owned()))
                } else {
                    Err(InvalidId($code))
                }
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = InvalidId;

            fn try_from(value: String) -> Result<Self, InvalidId> {
                Self::parse(&value)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

string_id!(
    /// Owner-chosen scope label. A policy boundary, not an OS sandbox (§4.2).
    WorkspaceId,
    "invalid_workspace_id",
    |value| is_label(value, 64)
);

string_id!(
    /// Enrollment-assigned source identity. Assignment is an owner flow; the
    /// authority never accepts one read back from the journal as authority.
    SourceId,
    "invalid_source_id",
    is_uuid
);

string_id!(
    /// Policy-file grant identity, copied into `authorization.grant_ids`.
    GrantId,
    "invalid_grant_id",
    |value| is_label(value, 80)
);

string_id!(
    /// Runtime-owned idempotency key (`journal-handoff.md` §1). Persists as
    /// `observations.adapter_submission_id`.
    SubmissionId,
    "invalid_submission_id",
    is_uuid
);

string_id!(
    /// Capture host identity (`journal-handoff.md` §1).
    DeviceId,
    "invalid_device_id",
    is_uuid
);

string_id!(
    /// Boot generation of the capture host (`journal-handoff.md` §1).
    BootId,
    "invalid_boot_id",
    is_uuid
);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Native,
    Browser,
    Editor,
}

/// Text and images are separately authorized; enabling one never enables the
/// other (INV-07).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Modality {
    Text,
    Image,
}

/// A class, never a date. The journal writer derives `expires_at_utc` from it so
/// retention authority stays in one place (`contracts/journal-handoff.md` §1).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RetentionClass {
    Text,
    Image,
}

/// The coarse reasons `coverage_gaps.reason` accepts in
/// `contracts/001_journal.sql`. A gap carries no title, URL, text or path.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GapReason {
    PolicyExcluded,
    Paused,
    SessionUnverified,
    SourceChanged,
    PermissionMissing,
    AdapterUnavailable,
    Timeout,
    QueueFull,
    StorageBlocked,
    SizeLimit,
    SamplingGap,
}
