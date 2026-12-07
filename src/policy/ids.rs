//! Typed identifiers matching `contracts/observation.schema.json`. No `Default`.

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

string_id!(WorkspaceId, "invalid_workspace_id", |value| is_label(
    value, 64
));

string_id!(SourceId, "invalid_source_id", is_uuid);

string_id!(GrantId, "invalid_grant_id", |value| is_label(value, 80));

string_id!(SubmissionId, "invalid_submission_id", is_uuid);

string_id!(DeviceId, "invalid_device_id", is_uuid);

string_id!(BootId, "invalid_boot_id", is_uuid);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Native,
    Browser,
    Editor,
    Agent,
}

/// Allowlisted agent-workspace feeder: an id, never a repo, path or agent name.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Feeder {
    Git,
    Note,
    Window,
    Shell,
    Transcript,
    Codex,
    Cursor,
}

impl Feeder {
    pub const ALL: [Self; 7] = [
        Self::Git,
        Self::Note,
        Self::Window,
        Self::Shell,
        Self::Transcript,
        Self::Codex,
        Self::Cursor,
    ];

    /// The stored id, as ingest lines and the journal name it.
    pub fn id(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::Note => "note",
            Self::Window => "window",
            Self::Shell => "shell",
            Self::Transcript => "transcript",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|feeder| feeder.id() == id)
    }
}

/// Text and images are separately authorized (INV-07).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Modality {
    Text,
    Image,
}

/// A class, never a date. The writer derives `expires_at_utc`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RetentionClass {
    Text,
    Image,
}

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
