//! The policy document and its compilation (§5.2). A document that does not
//! compile never activates: the previous valid policy stays in force, and an
//! authority that has none stays blocked. There is no allow-all fallback and no
//! partial activation.
//!
//! This document is the authorization half of the owner's policy: version,
//! enabled, grants, denies. The timing, queue, image cadence and retention knobs
//! in `examples/policy.example.toml` are runtime and writer configuration and
//! are not admission inputs. The dispositions there — `unknown_source`,
//! `unknown_session`, `private_browsing`, `native_browser_fallback` — have no
//! field here because the authority enforces them unconditionally; there is
//! nothing to weaken.

use super::admission::{DenyReason, ImageCaptureMode, MAX_AUTHORIZING_GRANTS, Want};
use super::identity::{EditorResource, Origin, SourceIdentity, bounded, traversal_free};
use super::ids::{GrantId, SourceKind, WorkspaceId};
use serde::{Deserialize, Serialize};

/// The only policy vocabulary this build understands. Another version is
/// refused, not reinterpreted (§17).
pub const SUPPORTED_POLICY_VERSION: u32 = 1;

/// Built-in exclusions (§5.4). Policy cannot grant them: a document that tries
/// fails to compile. A safeguard, not a catalogue of sensitive software.
const HARD_EXCLUDED_BUNDLES: [&str; 6] = [
    "com.apple.loginwindow",
    "com.apple.SecurityAgent",
    "com.apple.keychainaccess",
    "com.apple.Terminal",
    "com.googlecode.iterm2",
    "sh.fatfish.inspector",
];

/// Path segments and file names that are excluded before a buffer is read
/// (§5.4). Prefix matching here is deliberately broad: over-denial is the safe
/// direction.
const HARD_EXCLUDED_SEGMENTS: [&str; 4] = ["/.ssh/", "/.aws/", "/.gnupg/", "/secrets/"];

/// Generic native capture of these is routed to the browser adapter and never
/// allowed to fall back to window text (ADR-007, §8.3).
const BROWSER_BUNDLES: [&str; 5] = [
    "com.google.Chrome",
    "org.chromium.Chromium",
    "com.brave.Browser",
    "com.microsoft.edgemac",
    "com.apple.Safari",
];

/// The editor the reference adapter targets (§11). Generic native capture of it
/// is never available: §5.4 and §11 make `.env`, key material and secrets
/// directories file-level exclusions that apply to every editor buffer, so a
/// coarser adapter — window text, or a whole-window screenshot — must not be
/// able to read the window those rules are excluding from (INV-03, §10.5).
const EDITOR_BUNDLES: [&str; 1] = ["com.microsoft.VSCode"];

/// Content-free compilation failure. The parser's own message is discarded
/// because it can quote the value it rejected, and §18 keeps content out of
/// diagnostics.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyError {
    Malformed,
    UnsupportedVersion,
    DuplicateGrantId,
    InvalidRule,
    GrantsHardExclusion,
    AutomaticVisualUnavailable,
}

/// Read before the document itself, so a future vocabulary is refused as an
/// unsupported version rather than as a malformed version-1 document.
#[derive(Deserialize)]
struct VersionProbe {
    schema_version: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyDocument {
    /// Declared so `deny_unknown_fields` accepts it. The value is read by
    /// [`VersionProbe`] before this document is parsed at all.
    #[expect(dead_code)]
    schema_version: u32,
    capture_enabled: bool,
    #[serde(default)]
    grants: Vec<GrantSpec>,
    #[serde(default)]
    denies: Vec<Selector>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantSpec {
    id: GrantId,
    workspace_id: WorkspaceId,
    selector: Selector,
    #[serde(default)]
    text: bool,
    #[serde(default)]
    images: ImageGrant,
}

/// Absent means denied. A grant that says nothing grants nothing.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum ImageGrant {
    #[default]
    Deny,
    ReviewedOnly,
    AutomaticNative,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Selector {
    NativeApp {
        bundle_id: String,
    },
    NativeWindow {
        bundle_id: String,
        window_token: String,
    },
    BrowserOrigin {
        origin: Origin,
    },
    BrowserPath {
        origin: Origin,
        path_prefix: String,
    },
    EditorRoot {
        workspace_root_id: String,
    },
    EditorPath {
        workspace_root_id: String,
        path_prefix: String,
    },
}

pub struct CompiledPolicy {
    capture_enabled: bool,
    grants: Vec<GrantSpec>,
    denies: Vec<Selector>,
}

impl CompiledPolicy {
    pub fn compile(json: &str) -> Result<Self, PolicyError> {
        let probe: VersionProbe = serde_json::from_str(json).map_err(|_| PolicyError::Malformed)?;
        if probe.schema_version != SUPPORTED_POLICY_VERSION {
            return Err(PolicyError::UnsupportedVersion);
        }
        let document: PolicyDocument =
            serde_json::from_str(json).map_err(|_| PolicyError::Malformed)?;
        for (index, grant) in document.grants.iter().enumerate() {
            if document.grants[..index]
                .iter()
                .any(|other| other.id == grant.id)
            {
                return Err(PolicyError::DuplicateGrantId);
            }
            grant.selector.validate()?;
            if grant.selector.names_hard_exclusion() {
                return Err(PolicyError::GrantsHardExclusion);
            }
            if grant.images == ImageGrant::AutomaticNative && !grant.selector.is_native() {
                // Automatic visuals never ship for browsers or path-scoped
                // editors (§10.5). Refuse the grant rather than silently
                // downgrading it to reviewed.
                return Err(PolicyError::AutomaticVisualUnavailable);
            }
        }
        for selector in &document.denies {
            selector.validate()?;
        }
        Ok(Self {
            capture_enabled: document.capture_enabled,
            grants: document.grants,
            denies: document.denies,
        })
    }

    pub(super) fn capture_enabled(&self) -> bool {
        self.capture_enabled
    }

    /// Checks that run before any rule: built-in exclusions, private browsing,
    /// and adapter routing. None of them can be granted away.
    pub(super) fn preflight(&self, identity: &SourceIdentity) -> Result<(), DenyReason> {
        match identity {
            SourceIdentity::Native { bundle_id, .. } => {
                if HARD_EXCLUDED_BUNDLES.contains(&bundle_id.as_str()) {
                    return Err(DenyReason::HardExcluded);
                }
                if BROWSER_BUNDLES.contains(&bundle_id.as_str())
                    || EDITOR_BUNDLES.contains(&bundle_id.as_str())
                {
                    return Err(DenyReason::AdapterRouting);
                }
            }
            SourceIdentity::Browser { private_mode, .. } => {
                if *private_mode {
                    return Err(DenyReason::PrivateBrowsing);
                }
            }
            SourceIdentity::Editor { resource, .. } => {
                if let EditorResource::CanonicalFile(path) = resource
                    && excluded_path(path)
                {
                    return Err(DenyReason::HardExcluded);
                }
            }
        }
        Ok(())
    }

    pub(super) fn denied(&self, identity: &SourceIdentity) -> bool {
        self.denies
            .iter()
            .any(|rule| rule.matches(identity, Case::Folded))
    }

    /// Every matching grant has to permit the read: the most restrictive
    /// applicable result wins, and capabilities are intersected, never unioned
    /// (§5.2). All of them are named, because `authorization.grant_ids` is a
    /// list of what had to agree.
    pub(super) fn authorize(
        &self,
        identity: &SourceIdentity,
        want: Want,
    ) -> Result<(WorkspaceId, Vec<GrantId>), DenyReason> {
        let matching: Vec<&GrantSpec> = self
            .grants
            .iter()
            .filter(|grant| grant.selector.matches(identity, Case::Exact))
            .collect();
        let (first, rest) = matching.split_first().ok_or(DenyReason::NoGrant)?;
        if matching.len() > MAX_AUTHORIZING_GRANTS {
            return Err(DenyReason::TooManyGrants);
        }
        if rest
            .iter()
            .any(|grant| grant.workspace_id != first.workspace_id)
        {
            return Err(DenyReason::AmbiguousWorkspace);
        }
        if !matching
            .iter()
            .all(|grant| grant.permits(want, identity.kind()))
        {
            return Err(DenyReason::ModalityNotGranted);
        }
        Ok((
            first.workspace_id.clone(),
            matching.iter().map(|grant| grant.id.clone()).collect(),
        ))
    }
}

impl GrantSpec {
    fn permits(&self, want: Want, kind: SourceKind) -> bool {
        match want {
            Want::Text => self.text,
            Want::Image(ImageCaptureMode::Reviewed) => self.images != ImageGrant::Deny,
            Want::Image(ImageCaptureMode::AutomaticNative) => {
                self.images == ImageGrant::AutomaticNative && kind == SourceKind::Native
            }
        }
    }
}

impl Selector {
    fn validate(&self) -> Result<(), PolicyError> {
        let ok = match self {
            Selector::NativeApp { bundle_id } => bounded(bundle_id, 200),
            Selector::NativeWindow {
                bundle_id,
                window_token,
            } => bounded(bundle_id, 200) && bounded(window_token, 200),
            Selector::BrowserOrigin { .. } => true,
            Selector::BrowserPath { path_prefix, .. } => valid_prefix(path_prefix),
            Selector::EditorRoot { workspace_root_id } => bounded(workspace_root_id, 100),
            Selector::EditorPath {
                workspace_root_id,
                path_prefix,
            } => bounded(workspace_root_id, 100) && valid_prefix(path_prefix),
        };
        if ok {
            Ok(())
        } else {
            Err(PolicyError::InvalidRule)
        }
    }

    fn names_hard_exclusion(&self) -> bool {
        match self {
            Selector::NativeApp { bundle_id } | Selector::NativeWindow { bundle_id, .. } => {
                HARD_EXCLUDED_BUNDLES.contains(&bundle_id.as_str())
            }
            Selector::EditorPath { path_prefix, .. } => excluded_path(path_prefix),
            _ => false,
        }
    }

    fn is_native(&self) -> bool {
        matches!(
            self,
            Selector::NativeApp { .. } | Selector::NativeWindow { .. }
        )
    }

    fn matches(&self, identity: &SourceIdentity, case: Case) -> bool {
        match (self, identity) {
            (
                Selector::NativeApp { bundle_id },
                SourceIdentity::Native {
                    bundle_id: actual, ..
                },
            ) => bundle_id == actual,
            (
                Selector::NativeWindow {
                    bundle_id,
                    window_token,
                },
                SourceIdentity::Native {
                    bundle_id: actual,
                    window_token: actual_token,
                    ..
                },
            ) => bundle_id == actual && window_token == actual_token,
            (
                Selector::BrowserOrigin { origin },
                SourceIdentity::Browser { origin: actual, .. },
            ) => origin == actual,
            (
                Selector::BrowserPath {
                    origin,
                    path_prefix,
                },
                SourceIdentity::Browser {
                    origin: actual,
                    path,
                    ..
                },
            ) => origin == actual && path_within(path_prefix, path, case),
            (
                Selector::EditorRoot { workspace_root_id },
                SourceIdentity::Editor {
                    workspace_root_id: actual,
                    ..
                },
            ) => workspace_root_id == actual,
            (
                Selector::EditorPath {
                    workspace_root_id,
                    path_prefix,
                },
                SourceIdentity::Editor {
                    workspace_root_id: actual,
                    resource: EditorResource::CanonicalFile(path),
                },
            ) => workspace_root_id == actual && path_within(path_prefix, path, case),
            _ => false,
        }
    }
}

/// Whether two spellings of a path are the same path. A deny has to cover both,
/// because a case-insensitive volume opens `/atlas/PRIVATE/secret` and
/// `/atlas/private/secret` as one file and canonicalization does not correct
/// case (§5.1). A grant must not stretch to a spelling the owner did not write.
/// The volume's own rule is not available to the authority, so the most
/// restrictive applicable result wins in both directions (§5.2).
#[derive(Clone, Copy)]
enum Case {
    Exact,
    Folded,
}

/// Boundary-aware: `/a/b` covers `/a/b` and `/a/b/c`, never `/a/bc` (§5.1).
fn path_within(prefix: &str, path: &str, case: Case) -> bool {
    let (prefix, path) = match case {
        Case::Exact => (prefix.to_owned(), path.to_owned()),
        Case::Folded => (prefix.to_lowercase(), path.to_lowercase()),
    };
    let prefix = prefix.trim_end_matches('/');
    path == prefix || (path.starts_with(prefix) && path.as_bytes().get(prefix.len()) == Some(&b'/'))
}

/// Case-insensitive: a case-insensitive volume opens `/.SSH/id_ed25519` and
/// `/.ssh/id_ed25519` as the same file, and canonicalization does not correct
/// case (§5.1).
fn excluded_path(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let name = path.rsplit('/').next().unwrap_or_default();
    name.starts_with(".env") || HARD_EXCLUDED_SEGMENTS.iter().any(|seg| path.contains(seg))
}

fn valid_prefix(prefix: &str) -> bool {
    prefix.starts_with('/') && bounded(prefix, 2048) && traversal_free(prefix)
}
