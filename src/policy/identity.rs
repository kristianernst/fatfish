//! Normalized source identity (§5.1). Policy compares parsed values. A window
//! title is descriptive metadata and is never an identity here.

use super::ids::{InvalidId, SourceKind};
use serde::Deserialize;
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum Scheme {
    Http,
    Https,
}

impl Scheme {
    fn default_port(self) -> u16 {
        match self {
            Scheme::Http => 80,
            Scheme::Https => 443,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Scheme::Http => "http",
            Scheme::Https => "https",
        }
    }
}

/// Scheme, host and port: never a URL prefix. Comparison is exact equality, so
/// `trusted.example.evil.test` cannot match a grant for `trusted.example`. M1.1
/// has no wildcard or suffix form; a subdomain needs its own grant.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[serde(try_from = "String")]
pub struct Origin {
    scheme: Scheme,
    host: String,
    port: u16,
}

impl Origin {
    pub fn parse(value: &str) -> Result<Self, InvalidId> {
        const INVALID: InvalidId = InvalidId::new("invalid_origin");
        let (scheme, rest) = match value.split_once("://") {
            Some(("http", rest)) => (Scheme::Http, rest),
            Some(("https", rest)) => (Scheme::Https, rest),
            _ => return Err(INVALID),
        };
        let (host, port) = match rest.split_once(':') {
            Some((host, port)) => (host, port.parse::<u16>().map_err(|_| INVALID)?),
            None => (rest, scheme.default_port()),
        };
        let host = host.to_ascii_lowercase();
        let valid_host = !host.is_empty()
            && host.len() <= 253
            && !host.starts_with('.')
            && !host.ends_with('.')
            && !host.contains("..")
            && host
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.'));
        if !valid_host || port == 0 {
            return Err(INVALID);
        }
        Ok(Self { scheme, host, port })
    }
}

impl TryFrom<String> for Origin {
    type Error = InvalidId;

    fn try_from(value: String) -> Result<Self, InvalidId> {
        Self::parse(&value)
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}://{}", self.scheme.as_str(), self.host)?;
        if self.port != self.scheme.default_port() {
            write!(f, ":{}", self.port)?;
        }
        Ok(())
    }
}

/// An editor resource is either a canonical local file path or nothing policy
/// can reason about. Untitled buffers, remote and virtual URIs, and unresolved
/// symlinks are [`EditorResource::Unresolved`], which denies (§11).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EditorResource {
    CanonicalFile(String),
    Unresolved,
}

/// The identity an adapter presents at admission. Volatile parts (process,
/// window, document, path) are present because a change in them is a source
/// epoch change, not because they are stable identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceIdentity {
    Native {
        bundle_id: String,
        process_instance_id: String,
        window_token: String,
    },
    Browser {
        profile_id: String,
        /// Browser-supplied tab identity, from the sender metadata the extension
        /// service worker reads, never from the page (§9.3). Without it two
        /// same-origin tabs are one source.
        tab_id: u32,
        origin: Origin,
        document_id: String,
        /// Path component only. Query, fragment and credentials are filtered
        /// out before policy sees a locator (§9.3).
        path: String,
        private_mode: bool,
    },
    Editor {
        workspace_root_id: String,
        resource: EditorResource,
    },
}

impl SourceIdentity {
    pub fn kind(&self) -> SourceKind {
        match self {
            SourceIdentity::Native { .. } => SourceKind::Native,
            SourceIdentity::Browser { .. } => SourceKind::Browser,
            SourceIdentity::Editor { .. } => SourceKind::Editor,
        }
    }

    /// Shape and extent limits from `observation.schema.json`. Passing this does
    /// not make an identity trustworthy; it makes it comparable.
    pub fn validate(&self) -> Result<(), InvalidId> {
        const INVALID: InvalidId = InvalidId::new("invalid_source_identity");
        let ok = match self {
            SourceIdentity::Native {
                bundle_id,
                process_instance_id,
                window_token,
            } => {
                bounded(bundle_id, 200)
                    && bounded(process_instance_id, 128)
                    && bounded(window_token, 200)
            }
            SourceIdentity::Browser {
                profile_id,
                document_id,
                path,
                ..
            } => {
                bounded(profile_id, 100)
                    && bounded(document_id, 100)
                    && bounded(path, 2048)
                    && path.starts_with('/')
                    && !path.contains(['?', '#'])
                    && traversal_free(path)
            }
            SourceIdentity::Editor {
                workspace_root_id,
                resource,
            } => {
                bounded(workspace_root_id, 100)
                    && match resource {
                        EditorResource::CanonicalFile(path) => {
                            bounded(path, 2048) && path.starts_with('/') && traversal_free(path)
                        }
                        EditorResource::Unresolved => false,
                    }
            }
        };
        if ok { Ok(()) } else { Err(INVALID) }
    }

    /// Whether both identities are the same enrolled source: the stable part
    /// only, which is what a `source_id` is assigned against. A request
    /// presenting a known `source_id` for which this is false is an identity
    /// swap, not a new generation of the same source.
    ///
    /// Everything not compared here is volatile. A difference in any of it is a
    /// new generation (§6.2), and generation comparison is equality of the whole
    /// value: there is no key string for two identities to collide in.
    pub fn same_enrollment(&self, other: &Self) -> bool {
        match (self, other) {
            (
                SourceIdentity::Native { bundle_id, .. },
                SourceIdentity::Native {
                    bundle_id: other, ..
                },
            ) => bundle_id == other,
            (
                SourceIdentity::Browser {
                    profile_id, origin, ..
                },
                SourceIdentity::Browser {
                    profile_id: other_profile,
                    origin: other_origin,
                    ..
                },
            ) => profile_id == other_profile && origin == other_origin,
            (
                SourceIdentity::Editor {
                    workspace_root_id, ..
                },
                SourceIdentity::Editor {
                    workspace_root_id: other,
                    ..
                },
            ) => workspace_root_id == other,
            _ => false,
        }
    }
}

/// Counted in characters, because that is what the `maxLength` constraints in
/// `observation.schema.json` count. Counting bytes would refuse a Danish or CJK
/// path that the persisted envelope accepts, and a capture refused for a reason
/// the boundary does not have is still a capture missed (§19.1 keeps those
/// alphabets in the fixture set).
pub(super) fn bounded(value: &str, max: usize) -> bool {
    !value.is_empty() && value.chars().count() <= max
}

/// Rejects a path that can name something other than what it reads as. A `.` or
/// `..` segment makes a prefix rule meaningless — `/atlas/../admin/tokens` is
/// inside a grant for `/atlas` by string and inside `/admin` in fact — and an
/// encoded separator hides a segment boundary from the same rule. Percent-encoded
/// dots are decoded first, because `/atlas/%2e%2e/admin` opens the same page
/// (§5.1 asks for boundary-aware path rules and explicit case handling).
pub(super) fn traversal_free(path: &str) -> bool {
    let decoded = path.to_ascii_lowercase().replace("%2e", ".");
    !decoded.contains("%2f")
        && !decoded.contains("%5c")
        && decoded
            .split('/')
            .all(|segment| segment != "." && segment != "..")
}
