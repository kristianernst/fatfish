//! The `fatfish` engine: the `agents` journal behind a fixed, code-owned
//! policy. Personal capture is unreachable from here: the workspace is a
//! constant, and a store holding any other workspace is refused.

mod consent;
mod context;
mod ingest;
mod lens;
mod moments;
mod status;
#[cfg(test)]
mod tests;

pub use crate::runtime::sink::Issue;
pub use consent::{Ask, Consent, Hold, Set};
pub use ingest::{Ingested, Line, Reject, looks_secret};
pub use lens::Window;
pub use moments::{Moment, group_moments, group_moments_with_images};
pub use status::{Continuity, Gap, Health, Source, State, upgrade_line};

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::json;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::Zeroizing;

use crate::appshot::{APPSHOT_TEXT_PROJECTION, PreparedAppshot};
use crate::journal::{
    self, Acceptance, AppshotMeta, Filter, Forget, Journal, JournalSubmission, Outcome, Record,
    Snapshot, StoredImage,
};
use crate::policy::admission::{Decision, Request, Want};
use crate::policy::authority::PolicyAuthority;
use crate::policy::clock::{MonotonicClock, WallClock};
use crate::policy::identity::SourceIdentity;
use crate::policy::ids::{
    BootId, DeviceId, Feeder, Modality, RetentionClass, SourceId, SubmissionId, WorkspaceId,
};
use crate::runtime::adapter::{Candidate, approved_text};
use crate::runtime::sink::{Item, SYNTHETIC_BOOT, SYNTHETIC_DEVICE, Sink, TEXT_ENCODING, wall_utc};
use crate::runtime::{CaptureOutcome, CaptureRuntime};
use crate::storage::StorageProbe;
use crate::storage::host::{fill_random, random_key, random_uuid};

const WORKSPACE: &str = "agents";
const POLICY: &str = r#"{"schema_version":1,"capture_enabled":true,"grants":[{"id":"agents-git-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"git"},"text":true},{"id":"agents-note-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"note"},"text":true},{"id":"agents-window-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"window"},"text":true},{"id":"agents-shell-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"shell"},"text":true},{"id":"agents-transcript-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"transcript"},"text":true},{"id":"agents-codex-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"codex"},"text":true},{"id":"agents-cursor-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"cursor"},"text":true}]}"#;
const MAX_LINES: usize = 500;
const MAX_INPUT_BYTES: usize = 8 * 1024 * 1024;
const MAX_WAIT: Duration = Duration::from_secs(60);

/// Exit 1: an ingest line, or the whole call, is refused, or `show`'s id names no item.
const INGEST: &str = "secret_detected text_too_large unknown_field invalid_json \
    unsupported_version unknown_feeder empty_text field_too_long field_invalid batch_too_large \
    not_found source_disabled source_paused appshot_excluded_app appshot_private_window \
    window_images_disabled invalid_image image_not_found view_exists view_unsafe";
/// Exit 2: carry on without fatfish, do not retry. The journal's own
/// refusals (`journal::exit_code`) are all here, so none reads as `internal`.
const BLOCKED: &str = "not_initialized key_missing key_permissions_too_open key_invalid \
    wrong_key journal_schema_version_blocked journal_migration_failed rekey_failed \
    journal_pre_upgrade_copy_not_removed journal_upgrade_needs_space \
    sqlcipher_build_not_verified workspace_mismatch internal journal_missing \
    journal_snapshot_unavailable journal_gap_feeder_unknown";
/// Exit 3 and 64.
const OTHER: &str = "journal_writer_already_open usage budget_invalid";

/// A content-free v1 code. Anything off the lists above becomes `internal`.
#[derive(Debug)]
pub struct Error {
    pub code: &'static str,
    /// `Journal format N is newer than this build. Upgrade fatfish`, when that
    /// is why the journal was refused.
    pub newer_format: Option<String>,
    /// The feeder a stored gap names that this build doesn't know
    /// (`journal_gap_feeder_unknown`), for the JSON line only.
    pub feeder: Option<String>,
    /// Raw journal/SQLite token for diagnostics. Never line text. Ignored by Eq.
    pub detail: Option<String>,
}

impl PartialEq for Error {
    fn eq(&self, other: &Self) -> bool {
        self.code == other.code
            && self.newer_format == other.newer_format
            && self.feeder == other.feeder
    }
}
impl Eq for Error {}

impl Error {
    pub fn of(code: &str) -> Self {
        let code = match code {
            "sqlite_query_26" => "wrong_key",
            "journal_missing_no_reset" => "journal_missing",
            "inspector_query_invalid" | "inspector_limit_invalid" => "usage",
            code => codes(INGEST)
                .chain(codes(BLOCKED))
                .chain(codes(OTHER))
                .find(|c| *c == code)
                .unwrap_or("internal"),
        };
        Self {
            code,
            newer_format: None,
            feeder: None,
            detail: None,
        }
    }

    fn with_detail(code: &str, detail: Option<String>) -> Self {
        let mut err = Self::of(code);
        err.detail = detail;
        err
    }

    pub fn exit_code(&self) -> i32 {
        match self.code {
            "journal_writer_already_open" => 3,
            "usage" | "budget_invalid" => 64,
            code if codes(INGEST).any(|c| c == code) => 1,
            _ => 2,
        }
    }

    /// A busy journal, or one that `fatfish init` recovers, is worth retrying.
    pub fn retryable(&self) -> bool {
        matches!(
            self.code,
            "journal_writer_already_open" | "journal_snapshot_unavailable"
        )
    }
}

impl From<String> for Error {
    fn from(code: String) -> Self {
        // Keep the raw journal/SQLite token when of() collapses it to `internal`.
        let mut err = Self::of(&code);
        err.detail = Some(code);
        err
    }
}

/// Where the key, the journal, and materialized image views live:
/// `~/.config/fatfish/agents.key`, `~/.local/share/fatfish/agents/`, and
/// `~/.cache/fatfish/views/` by default (the binary resolves those).
pub struct Paths {
    pub key: PathBuf,
    pub journal: PathBuf,
    pub views: PathBuf,
}

impl Paths {
    /// `DIR/agents.key`, `DIR/agents/`, and `DIR/cache/views/`.
    pub fn under(home: &Path) -> Result<Self, Error> {
        let home = std::path::absolute(home).map_err(|_| Error::of("usage"))?;
        Ok(Self {
            key: home.join("agents.key"),
            journal: home.join("agents"),
            views: home.join("cache").join("views"),
        })
    }
}

pub enum Init {
    Created,
    /// `recovered`: WAL frames a killed writer left were recovered.
    AlreadyInitialized {
        recovered: bool,
    },
}

/// Search and recent filters. Out-of-range values are `usage`, never clamped.
pub struct Query {
    /// 1 to 50.
    pub limit: usize,
    /// `2h`, `1d` or an RFC 3339 time.
    pub since: Option<String>,
    /// Empty means every feeder.
    pub feeders: Vec<Feeder>,
    /// 40 to 2000.
    pub snippet_bytes: usize,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            limit: 10,
            since: None,
            feeders: Vec::new(),
            snippet_bytes: 240,
        }
    }
}

/// One search or recent hit, in the v1 JSON field order.
#[derive(Serialize)]
pub struct Hit {
    pub id: String,
    pub feeder: Feeder,
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    pub locator: Option<String>,
    pub at: String,
    pub snippet: String,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Status {
    Ok(String),
    /// The stored item's id, or `None` while the first copy is still in flight.
    Dup(Option<String>),
    /// A coverage gap was recorded. No item was stored.
    Gap,
    Rejected(Reject),
    /// The source is off or paused. Nothing was written.
    Refused {
        feeder: Feeder,
        hold: Hold,
    },
}

pub enum Selector {
    Id(String),
    Feeder(Feeder),
    Ref(String),
    All,
}

/// `fatfish forget --dry-run`: how many items and coverage gaps match, the
/// items' first and last capture times, and whether the forget would delete
/// the pre-upgrade copy.
pub struct Preview {
    pub count: u64,
    pub gaps: u64,
    pub first_at: Option<String>,
    pub last_at: Option<String>,
    pub pre_upgrade_copy: bool,
}

/// `fatfish context` options. Out-of-range budgets are `budget_invalid`.
pub struct Brief {
    /// Tokens, about bytes/4: 100 to 4000.
    pub budget: usize,
    /// `2h`, `1d` or an RFC 3339 time; with no terms, required.
    pub since: Option<String>,
    /// Empty means every feeder.
    pub feeders: Vec<Feeder>,
}

impl Default for Brief {
    fn default() -> Self {
        Self {
            budget: 800,
            since: None,
            feeders: Vec::new(),
        }
    }
}

#[derive(Serialize)]
pub struct Version {
    pub version: &'static str,
    pub git_sha: &'static str,
    pub journal_format: u32,
    pub cipher_version: String,
    pub sqlite_source_id: String,
    pub crypto_provider: String,
    pub self_check: &'static str,
}

/// What a real `forget` deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Forgot {
    pub items: u64,
    pub gaps: u64,
    /// A pre-upgrade copy was there when this engine took the writer lock (or at its last
    /// forget) and is gone now: its open's expiry or this forget deleted it, never another
    /// writer, which can't run while this engine holds the lock.
    pub copy_deleted: bool,
}

#[derive(Debug, Eq, PartialEq)]
pub enum AppshotStore {
    /// Paired `[text, image]` stored.
    Paired(String),
    /// Text-only fallback stored (pixels were refused/suppressed, zero image bytes stored).
    TextOnlyFallback(String),
    /// Refused, rejected, or duplicate status.
    Status(Status),
}

/// A materialized owner-only (`0600`) view file for `fatfish show --id <id> --image`.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct MaterializedImage {
    pub path: PathBuf,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
}

pub struct Engine {
    // Test-only, not stable API: may change or go without notice.
    /// Not API: public only so `tests/it/fatfish_cli.rs`, a separate crate that
    /// `pub(crate)` or `#[cfg(test)]` can't reach, can plant a coverage gap.
    #[doc(hidden)]
    pub runtime: CaptureRuntime<Journal, PolicyAuthority<MonotonicClock>>,
}

fn storage_write_error(journal: &mut Journal) -> Error {
    Error::with_detail("internal", journal.take_last_storage_error())
}

/// Content-free mid-batch failure note: kind + line number, never line text.
fn ingest_diag(line: usize, error: &Error) {
    let kind = error.detail.as_deref().unwrap_or(error.code);
    let _ = writeln!(std::io::stderr(), "ingest: line {line}: {kind}");
    #[cfg(test)]
    tests::record_ingest_diag(line, kind);
}

impl Engine {
    /// Creates the key and the journal when neither exists. Otherwise it only
    /// finishes interrupted writes (WAL recovery) and checks: a working setup is
    /// `AlreadyInitialized`, a partial or unsafe one is refused. The key and the
    /// journal are never deleted or replaced; orphaned key temp files are reaped.
    pub fn init(paths: &Paths, clock: Rc<dyn WallClock>, wait: Duration) -> Result<Init, Error> {
        let exists = |path: &Path| fs::symlink_metadata(path).is_ok();
        if exists(&paths.key) || exists(&paths.journal) {
            return already_initialized(paths, clock, wait);
        }
        let key = random_key()?;
        for dir in [paths.key.parent(), paths.journal.parent()]
            .into_iter()
            .flatten()
        {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(|_| Error::of("internal"))?;
        }
        // A folder that already existed keeps its mode; refuse before writing the key.
        key_dir_private(paths)?;
        if let Some(dir) = paths.key.parent() {
            reap_stale_key_temps(dir);
        }
        // A racer published its key first: that is `AlreadyInitialized`, not a
        // failure, and its journal may still be appearing (waited out below).
        if write_key(&paths.key, &key)? == KeyPublish::LostRace {
            return already_initialized(paths, clock, wait);
        }
        exclude_from_backup(&paths.key);
        drop(Journal::open_at_with_views(
            &paths.journal,
            key.as_ref(),
            true,
            Box::new(clock.clone()),
            Some(paths.views.clone()),
        )?);
        drop(Self::open(paths, clock, wait)?);
        Ok(Init::Created)
    }

    /// Key checks, then the journal (waiting up to `wait`, at most 60 s, for
    /// another writer), then the workspace check. `clock` stamps, reads and
    /// expires.
    pub fn open(paths: &Paths, clock: Rc<dyn WallClock>, wait: Duration) -> Result<Self, Error> {
        if wait > MAX_WAIT {
            return Err(Error::of("usage"));
        }
        let key = read_key(paths)?;
        let mut journal = open_waiting(paths, &key, &clock, wait)?;
        if journal.workspaces()?.iter().any(|w| w != WORKSPACE) {
            return Err(Error::of("workspace_mismatch"));
        }
        let workspace = agents();
        let existing = journal.registered_sources(&workspace)?;
        for feeder in Feeder::ALL {
            let src = source(feeder);
            let approved = json!({"source_id": src.as_str(), "kind": "agent",
                "identity_method": "agent_feeder", "agent": {"feeder": feeder},
                "approved_label": null, "approved_locator": null});
            let encoded = serde_json::to_string(&approved).map_err(|_| Error::of("internal"))?;
            if existing
                .get(src.as_str())
                .is_none_or(|(kind, json)| kind != "agent" || json != &encoded)
            {
                journal.register_source(&workspace, &src, &approved)?;
            }
        }
        let mut authority = PolicyAuthority::new(MonotonicClock::default());
        authority
            .activate_policy(POLICY)
            .map_err(|_| Error::of("internal"))?;
        authority.verify_session();
        authority.resume().map_err(|_| Error::of("internal"))?;
        journal
            .persist_resume()
            .map_err(|_| Error::of("internal"))?;
        let runtime = CaptureRuntime::with_sink(authority, journal);
        Ok(Self { runtime })
    }

    /// One result per stdin line, in order. Over 500 lines or 8 MiB, nothing
    /// is stored (`batch_too_large`). The lines commit in one transaction and no
    /// result is returned before it does. A line that fails to store rolls back
    /// alone (BRA-221): the others still commit, and that line is
    /// `Status::Rejected` with `write_failed` (BRA-251). If SQLite rolls the
    /// whole batch back by itself, nothing is acked and the call returns
    /// `internal`.
    pub fn ingest(&mut self, input: &[u8]) -> Result<Vec<Status>, Error> {
        let mut lines: Vec<&[u8]> = input.split(|b| *b == b'\n').collect();
        if lines.last().is_some_and(|line| line.is_empty()) {
            lines.pop();
        }
        if input.len() > MAX_INPUT_BYTES || lines.len() > MAX_LINES {
            return Err(Error::of("batch_too_large"));
        }
        let (mut statuses, mut failed, mut batch) = (Vec::new(), None, false);
        for (index, raw) in lines.into_iter().enumerate() {
            let line_no = index + 1;
            let line = match Line::parse(raw) {
                Ok(line) => line,
                Err(code) => {
                    statuses.push(Status::Rejected(code));
                    continue;
                }
            };
            let feeder = match &line {
                Ingested::Item(line) => line.feeder,
                Ingested::Gap(feeder) => *feeder,
            };
            let hold = match self.admit(feeder) {
                Ok(hold) => hold,
                Err(error) => {
                    // Admit is a consent read. Once a batch is open, a later admit
                    // failure must not drop neighbours' statuses (BRA-251 P2).
                    if !self.runtime.sink().batch_open() {
                        failed.get_or_insert(error);
                        break;
                    }
                    ingest_diag(line_no, &error);
                    statuses.push(Status::Rejected(Reject::from("source_state_unreadable")));
                    continue;
                }
            };
            if let Some(hold) = hold {
                statuses.push(Status::Refused { feeder, hold });
                continue;
            }
            // Opened by the first line to store, so a call of only refused lines
            // never touches the journal.
            if !batch {
                self.runtime.sink_mut().begin_batch(input.len() as u64)?;
                batch = true;
            }
            let stored = match line {
                Ingested::Item(line) => self.store(&line),
                Ingested::Gap(feeder) => self.record_feeder_gap(feeder),
            };
            match stored {
                Ok(status) => statuses.push(status),
                Err(error) => {
                    // SQLite rolled the whole batch back by itself: write nothing
                    // more, nothing is acked, and the COMMIT below fails (BRA-221).
                    if !self.runtime.sink().batch_open() {
                        failed.get_or_insert(error);
                        break;
                    }
                    // Savepoint rolled back alone: report this line, keep going
                    // (BRA-251). The others still commit.
                    ingest_diag(line_no, &error);
                    statuses.push(Status::Rejected(Reject::from("write_failed")));
                }
            }
        }
        if batch {
            self.runtime.sink_mut().commit_batch()?;
        }
        failed.map_or(Ok(statuses), Err)
    }

    /// Stores one line under its ref's keyed id, so a stored ref is a `dup`. A `captured`
    /// time in the future or already past retention, by the journal's clock, is refused.
    pub fn store(&mut self, line: &Line) -> Result<Status, Error> {
        if let Some(hold) = self.admit(line.feeder)? {
            return Ok(Status::Refused {
                feeder: line.feeder,
                hold,
            });
        }
        self.store_admitted(line)
    }

    /// Commits a human-confirmed `/onboard` note inside an already-open batch transaction
    /// while strictly respecting `source_consent` (`notes` must be enabled and not paused).
    pub(crate) fn store_confirmed_onboard_note(&mut self, line: &Line) -> Result<Status, Error> {
        if line.feeder != Feeder::Note {
            return Err(Error::of("usage"));
        }
        if let Some(hold) = self.admit(Feeder::Note)? {
            return Ok(Status::Refused {
                feeder: Feeder::Note,
                hold,
            });
        }
        self.store_admitted(line)
    }

    fn store_admitted(&mut self, line: &Line) -> Result<Status, Error> {
        let (workspace, source) = (agents(), source(line.feeder));
        let journal = self.runtime.sink();
        let now = OffsetDateTime::from_unix_timestamp_nanos(journal.wall_now_ns().into())
            .map_err(|_| Error::of("internal"))?;
        let issue = match line.captured {
            Some(at) if at > now => Some(Issue::Future),
            Some(at) if at + time::Duration::days(journal::TEXT_RETENTION_DAYS) <= now => {
                Some(Issue::Expired)
            }
            _ => None,
        };
        if let Some(issue) = issue {
            return Ok(Status::Rejected(Reject {
                code: "field_invalid",
                field: Some(("captured", issue)),
            }));
        }
        let id = line
            .item
            .reference()
            .map(|r| journal.ref_submission_id(line.feeder, r));
        if let Some(id) = &id {
            // Re-sending a ref must never replace its pending first copy.
            if self.runtime.in_flight(id) {
                return Ok(Status::Dup(None));
            }
            if let Some(stored) = journal.observation_for(&workspace, &source, id)? {
                return Ok(Status::Dup(Some(stored)));
            }
        }
        let identity = SourceIdentity::Agent {
            feeder: line.feeder,
        };
        let candidate = || {
            Ok(
                Candidate::agent_text(identity.clone(), &line.text, line.item.clone())
                    .captured_at(line.captured.map(|at| at.unix_timestamp_nanos() as u64)),
            )
        };
        let id = match self
            .runtime
            .capture_authorized_as(&source, &identity, id, candidate)
        {
            CaptureOutcome::Accepted(id) => match self.runtime.complete_accepted(&id) {
                CaptureOutcome::Submitted(id) => id,
                CaptureOutcome::WriteFailed(_) => {
                    return Err(storage_write_error(self.runtime.sink_mut()));
                }
                _ => return Err(Error::of("internal")),
            },
            CaptureOutcome::Submitted(id) => id,
            CaptureOutcome::WriteFailed(_) => {
                return Err(storage_write_error(self.runtime.sink_mut()));
            }
            _ => return Err(Error::of("internal")),
        };
        let stored = self
            .runtime
            .sink()
            .observation_for(&workspace, &source, &id)?;
        stored.map(Status::Ok).ok_or_else(|| Error::of("internal"))
    }

    fn record_feeder_gap(&mut self, feeder: Feeder) -> Result<Status, Error> {
        if let Some(hold) = self.admit(feeder)? {
            return Ok(Status::Refused { feeder, hold });
        }
        self.runtime.sink_mut().record_feeder_gap(feeder)?;
        Ok(Status::Gap)
    }

    /// Sets one source. Already being in that state writes nothing.
    /// Pause and resume of a source that is off, or was never set, are `source_disabled`.
    pub fn set_source(&mut self, feeder: Feeder, ask: Ask) -> Result<Set, Error> {
        let mut book = self.book()?;
        let (state, changed) = book.apply(feeder, ask).map_err(|_| source_off(feeder))?;
        if changed {
            self.runtime
                .sink_mut()
                .store_source_consent(&book.encode())?;
        }
        Ok(Set {
            state,
            changed,
            capture_enabled: book.capture_enabled(),
        })
    }

    /// Sets separate pixel consent for `window --images`.
    /// Enabling turns on both `window` and `window_images`; disabling revokes pixels
    /// ONLY while keeping text-only window capture enabled.
    pub fn set_window_images(&mut self, enable: bool) -> Result<Set, Error> {
        let mut book = self.book()?;
        let (state, changed) = book.apply_window_images(enable);
        if changed {
            self.runtime
                .sink_mut()
                .store_source_consent(&book.encode())?;
        }
        Ok(Set {
            state,
            changed,
            capture_enabled: book.capture_enabled(),
        })
    }

    /// True iff `window` is enabled (not paused/off) AND `window --images` is explicitly enabled.
    pub fn window_images_enabled(&self) -> Result<bool, Error> {
        Ok(self.book()?.window_images_allowed())
    }

    /// Overrides the rolling unpinned image ring cap (default 512 MiB). Intended for tests.
    pub fn set_image_ring_cap(&mut self, cap_bytes: u64) {
        self.runtime.sink_mut().set_image_ring_cap(cap_bytes);
    }

    /// Pins or unpins an observation's image so ring eviction preserves it (`p_i = 1`).
    pub fn set_image_pinned(&mut self, observation_id: &str, pinned: bool) -> Result<(), Error> {
        self.runtime
            .sink_mut()
            .set_image_pinned(observation_id, pinned)
            .map_err(Error::from)
    }

    /// Runs Carbon's rolling image ring eviction utility $U(i)$ against `cap_bytes`.
    pub fn evict_image_ring(&mut self, cap_bytes: u64) -> Result<Vec<String>, Error> {
        self.runtime
            .sink_mut()
            .evict_image_ring(cap_bytes)
            .map_err(Error::from)
    }

    /// Stores a prepared paired `[text, image]` window appshot.
    ///
    /// - Enforces `Feeder::Window` consent first (off/paused -> `Refused`).
    /// - Permits paired `[text, image]` ONLY when `window_images` consent is explicitly enabled.
    /// - When `window_images` is off: if `fallback_text` is true, drops pixels and stores
    ///   text-only (`AppshotStore::TextOnlyFallback`); otherwise refuses pixels cleanly with
    ///   `window_images_disabled` (`AppshotStore::Status(Status::Rejected(_))`).
    pub fn store_appshot(
        &mut self,
        appshot: &PreparedAppshot,
        fallback_text: bool,
    ) -> Result<AppshotStore, Error> {
        if let Some(hold) = self.admit(Feeder::Window)? {
            return Ok(AppshotStore::Status(Status::Refused {
                feeder: Feeder::Window,
                hold,
            }));
        }
        let line = match Line::new(
            Feeder::Window,
            appshot.text.clone(),
            appshot.reference.as_deref(),
            Some(&appshot.locator),
        ) {
            Ok(line) => line,
            Err(reject) => return Ok(AppshotStore::Status(Status::Rejected(reject))),
        };
        if !self.window_images_enabled()? {
            if !fallback_text {
                return Ok(AppshotStore::Status(Status::Rejected(Reject::from(
                    "window_images_disabled",
                ))));
            }
            return Ok(match self.store(&line)? {
                Status::Ok(id) => AppshotStore::TextOnlyFallback(id),
                other => AppshotStore::Status(other),
            });
        }
        let (workspace, src) = (agents(), source(Feeder::Window));
        let sub_id = match appshot.reference.as_deref() {
            Some(r) => {
                let id = self.runtime.sink().ref_submission_id(Feeder::Window, r);
                if self.runtime.in_flight(&id) {
                    return Ok(AppshotStore::Status(Status::Dup(None)));
                }
                if let Some(stored) = self.runtime.sink().observation_for(&workspace, &src, &id)? {
                    return Ok(AppshotStore::Status(Status::Dup(Some(stored))));
                }
                id
            }
            None => {
                let raw = random_uuid().map_err(|_| Error::of("internal"))?;
                SubmissionId::parse(&raw).map_err(|_| Error::of("internal"))?
            }
        };

        let identity = SourceIdentity::Agent {
            feeder: Feeder::Window,
        };
        let ticket = match self.runtime.gate_mut().admit(&Request {
            source: &src,
            identity: &identity,
            want: Want::Text,
        }) {
            Decision::Admit(ticket) => ticket,
            Decision::Deny(_) => return Err(Error::of("internal")),
        };
        if self.runtime.gate_mut().claim(&ticket, &identity).is_err() {
            self.runtime.gate_mut().cancel_lease(&ticket);
            return Err(Error::of("internal"));
        }
        let mono_start = self.runtime.gate().now_ns();
        let mono_end = mono_start.saturating_add(1);
        let wall_start_ns = self.runtime.sink().wall_now_ns();
        let wall_end_ns = wall_start_ns.saturating_add(1);
        let wall_start = wall_utc(wall_start_ns);
        let wall_end = wall_utc(wall_end_ns);
        let capture_group = random_uuid().map_err(|_| Error::of("internal"))?;

        let text_bytes = approved_text(&appshot.text);
        let text_payload = self.runtime.sink().prepare_payload(
            &workspace,
            Modality::Text,
            TEXT_ENCODING,
            APPSHOT_TEXT_PROJECTION,
            text_bytes,
        );
        let image_payload = self.runtime.sink().prepare_payload(
            &workspace,
            Modality::Image,
            appshot.mime_type,
            appshot.projection_version,
            appshot.image_bytes.as_slice().to_vec(),
        );
        let captured = json!({
            "wall_start": wall_start,
            "wall_end": wall_end,
            "monotonic_start_ns": mono_start.to_string(),
            "monotonic_end_ns": mono_end.to_string(),
            "clock_domain_id": SYNTHETIC_BOOT,
        });
        let img_quality = if appshot.opaque_masks.is_empty() {
            json!({
                "status": "complete_for_extent",
                "reasons": [],
                "redacted_regions": 0,
                "limits_reached": []
            })
        } else {
            json!({
                "status": "redacted",
                "reasons": ["ax_secure_text_field"],
                "redacted_regions": appshot.opaque_masks.len(),
                "limits_reached": []
            })
        };
        let item = Item::new(appshot.reference.as_deref(), Some(&appshot.locator))
            .map_err(|_| Error::of("internal"))?;
        let mut metadata = json!({
            "schema_version": 1,
            "device_id": SYNTHETIC_DEVICE,
            "boot_id": SYNTHETIC_BOOT,
            "workspace_id": workspace.as_str(),
            "adapter": {
                "name": "appshot-window",
                "version": env!("CARGO_PKG_VERSION"),
                "submission_id": sub_id.as_str(),
            },
            "source": {
                "source_id": src.as_str(),
                "kind": "agent",
                "identity_method": "agent_feeder",
                "agent": {"feeder": "window"},
                "approved_label": null,
                "approved_locator": null,
            },
            "authorization": {
                "policy_version": 1,
                "policy_epoch": ticket.epochs().policy.get().to_string(),
                "session_epoch": ticket.epochs().session.get().to_string(),
                "source_epoch": ticket.epochs().source.get().to_string(),
                "grant_ids": ticket.grants().iter().map(|g| g.as_str()).collect::<Vec<_>>(),
            },
            "time": captured,
            "trigger": "source_changed",
            "actor": "unknown",
            "capture_group_id": capture_group,
            "temporal_relation": "time_adjacent",
            "representations": [
                {
                    "time": captured,
                    "projection_version": APPSHOT_TEXT_PROJECTION,
                    "quality": {
                        "status": "complete_for_extent",
                        "reasons": [],
                        "redacted_regions": 0,
                        "limits_reached": [],
                    },
                    "kind": "text",
                    "extent": "explicit_document",
                    "approved_text_utf8_bytes": appshot.text.len(),
                    "editable_state": "unknown",
                },
                {
                    "time": captured,
                    "projection_version": appshot.projection_version,
                    "quality": img_quality,
                    "kind": "image",
                    "extent": "window_surface",
                    "mime_type": appshot.mime_type,
                    "capture_mode": "automatic_native",
                    "review": null,
                    "original_width": appshot.original_width,
                    "original_height": appshot.original_height,
                    "stored_width": appshot.stored_width,
                    "stored_height": appshot.stored_height,
                    "encoded_bytes": appshot.image_bytes.len(),
                    "color_space": "sRGB",
                    "crop_in_source_pixels": {
                        "x": 0,
                        "y": 0,
                        "width": appshot.original_width,
                        "height": appshot.original_height,
                    },
                    "opaque_masks_in_stored_pixels": appshot.opaque_masks,
                    "source_scale": {
                        "reference_space": "window_points",
                        "pixels_per_unit_x": appshot.pixels_per_unit,
                        "pixels_per_unit_y": appshot.pixels_per_unit,
                    },
                }
            ],
            "modality_status": {"text": "available", "image": "available"},
        });
        if let Some(item_json) = item.json() {
            metadata["item"] = item_json;
        }
        let submission = JournalSubmission {
            id: sub_id.clone(),
            workspace: workspace.clone(),
            source: src.clone(),
            epochs: ticket.epochs(),
            device: DeviceId::parse(SYNTHETIC_DEVICE).expect("fixed device"),
            boot: BootId::parse(SYNTHETIC_BOOT).expect("fixed boot"),
            wall_start_utc: wall_start,
            wall_end_utc: wall_end,
            monotonic_start_ns: mono_start,
            monotonic_end_ns: mono_end,
            retention: RetentionClass::Text,
            metadata,
            payloads: vec![text_payload, image_payload],
            appshot_meta: Some(AppshotMeta {
                tiled_dhash: appshot.tiled_dhash.map(|h| h.to_bytes()),
                pinned: appshot.pinned,
            }),
        };
        let epochs = ticket.epochs();
        if self.runtime.gate().validate(&ticket, &identity).is_err() {
            return Err(Error::of("internal"));
        }
        let live = |s: &SourceId, e: crate::policy::epoch::Epochs| {
            if *s == src && e == epochs {
                Ok(())
            } else {
                Err(crate::policy::ids::GapReason::SourceChanged)
            }
        };
        let outcome = match self.runtime.sink_mut().accept(submission, &live) {
            Acceptance::Accepted(id) => {
                if !fallback_text && !self.runtime.sink().pending_has_image(&id) {
                    self.runtime.sink_mut().cancel_accepted(&id);
                    return Ok(AppshotStore::Status(Status::Rejected(Reject::from(
                        "storage_quota_exceeded",
                    ))));
                }
                self.runtime
                    .sink_mut()
                    .commit_accepted(&id, &live)
                    .ok_or_else(|| Error::of("internal"))?
            }
            Acceptance::Terminal(outcome) => outcome,
        };
        match outcome {
            Outcome::Committed { observation_id, .. } => {
                let retained_image = self
                    .runtime
                    .sink()
                    .item(&workspace, &observation_id)?
                    .is_some_and(|r| r.image_availability == "retained");
                Ok(if retained_image {
                    AppshotStore::Paired(observation_id)
                } else {
                    AppshotStore::TextOnlyFallback(observation_id)
                })
            }
            Outcome::Superseded { observation_id } => {
                Ok(AppshotStore::Status(Status::Dup(Some(observation_id))))
            }
            Outcome::WriteFailed => Err(storage_write_error(self.runtime.sink_mut())),
            _ => Ok(AppshotStore::Status(Status::Rejected(Reject::from(
                "invalid_image",
            )))),
        }
    }

    fn book(&self) -> Result<consent::Book, Error> {
        consent::Book::decode(self.runtime.sink().read_source_consent()?.as_deref())
            .map_err(|_| Error::of("internal"))
    }

    fn admit(&self, feeder: Feeder) -> Result<Option<Hold>, Error> {
        Ok(self.book()?.hold(feeder))
    }

    /// `None` when this source may store. Off when it was never enabled.
    pub fn source_hold(&self, feeder: Feeder) -> Result<Option<Hold>, Error> {
        self.admit(feeder)
    }

    /// Returns how many items and coverage gaps were forgotten, and whether this engine deleted
    /// the pre-upgrade copy. A forget that matches anything first deletes the copy; if it
    /// can't, nothing is forgotten.
    pub fn forget(&mut self, selector: &Selector) -> Result<Forgot, Error> {
        // Nothing is in flight between calls: each line commits before the next.
        let journal = self.runtime.sink_mut();
        let (items, gaps) = journal.forget_counted(&scope(selector), || Ok(()))?;
        let copy_deleted = journal.pre_upgrade_copy_dropped();
        cleanup_forgotten_onboard_views(journal, selector);
        Ok(Forgot {
            items,
            gaps,
            copy_deleted,
        })
    }

    /// What `forget` would delete, read without opening the engine: no upgrade, expiry,
    /// checkpoint or maintenance, so the journal stays byte for byte as it was (BRA-199). A
    /// store that still needs an upgrade is read at its stored format.
    pub fn preview_forget(
        paths: &Paths,
        clock: Rc<dyn WallClock>,
        wait: Duration,
        selector: &Selector,
    ) -> Result<Preview, Error> {
        if wait > MAX_WAIT {
            return Err(Error::of("usage"));
        }
        let key = read_key(paths)?;
        let snapshot = waiting(paths, &key, wait, false, || {
            Snapshot::open(&paths.journal, key.as_ref(), Box::new(clock.clone()))
        })?;
        if snapshot.workspaces()?.iter().any(|w| w != WORKSPACE) {
            return Err(Error::of("workspace_mismatch"));
        }
        let (count, gaps, first, last) = snapshot.preview_forget(&scope(selector))?;
        Ok(Preview {
            count,
            gaps,
            first_at: first.as_deref().and_then(second),
            last_at: last.as_deref().and_then(second),
            pre_upgrade_copy: snapshot.forget_drops_copy(count, gaps)?,
        })
    }

    /// Which build is running. Fails closed when the SQLCipher self-check does.
    pub fn version() -> Result<Version, Error> {
        let report = StorageProbe::inspect_linked()?;
        if report["storage_test_eligible"] != true {
            return Err(Error::of("sqlcipher_build_not_verified"));
        }
        let field = |name: &str| {
            report[name]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| Error::of("internal"))
        };
        Ok(Version {
            version: env!("CARGO_PKG_VERSION"),
            git_sha: option_env!("FATFISH_GIT_SHA").unwrap_or("unknown"),
            journal_format: journal::journal_format(),
            cipher_version: field("cipher_version")?,
            sqlite_source_id: field("sqlite_source_id")?,
            crypto_provider: field("crypto_provider")?,
            self_check: "ok",
        })
    }
}

/// The read commands (BRA-187), over the writer's journal (`Engine`) or a read-only one
/// (`Reader`).
pub trait Reads {
    fn journal(&self) -> &Journal;

    /// Items matching every term, best bm25 first (ties newest, then by id).
    fn search(&self, terms: &str, query: &Query) -> Result<Vec<Hit>, Error> {
        let filter = filter(self.journal(), query)?;
        let journal = self.journal();
        hits(
            journal.search_filtered(&agents(), terms, &filter, query.limit)?,
            query,
        )
    }

    /// The newest items first.
    fn recent(&self, query: &Query) -> Result<Vec<Hit>, Error> {
        let filter = filter(self.journal(), query)?;
        hits(
            self.journal().recent(&agents(), &filter, query.limit)?,
            query,
        )
    }

    /// Clusters recent items into calm Moments, over-fetching before clustering so a
    /// moment is never torn across `--limit`, and populating real `has_image` status.
    fn recent_moments(
        &self,
        query: &Query,
        now: OffsetDateTime,
        offset: &dyn Fn(i64) -> time::UtcOffset,
    ) -> Result<Vec<Moment>, Error> {
        if !(1..=100).contains(&query.limit) {
            return Err(Error::of("usage"));
        }
        let filter = filter(self.journal(), query)?;
        let fetch_limit = query.limit.saturating_mul(8).clamp(80, 400);
        let records = self
            .journal()
            .recent_for_moments(&agents(), &filter, fetch_limit)?;
        let mut pairs = Vec::with_capacity(records.len());
        for record in &records {
            let has_image = record.image_availability == "retained";
            pairs.push((hit(record, query.snippet_bytes)?, has_image));
        }
        let mut grouped = moments::group_moments_with_images(&pairs, now, offset);
        grouped.truncate(query.limit);
        Ok(grouped)
    }

    /// One item by its id, its whole text as the snippet; `not_found` when no
    /// retained item has that id.
    fn show(&self, id: &str) -> Result<Hit, Error> {
        match self.journal().item(&agents(), id)? {
            Some(record) => hit(&record, usize::MAX),
            None => Err(Error::of("not_found")),
        }
    }

    /// One item's retained image payload, if present and not expired/evicted.
    fn show_image(&self, id: &str) -> Result<StoredImage, Error> {
        if self.journal().item(&agents(), id)?.is_none() {
            return Err(Error::of("not_found"));
        }
        self.journal()
            .item_image(&agents(), id)?
            .ok_or_else(|| Error::of("image_not_found"))
    }

    /// Materializes a retained image to `out_path` or default owner-only `0700`
    /// `<views_dir>/<id>.<ext>` atomically (`0600`, `O_NOFOLLOW | O_EXCL`, Time-Machine excluded).
    fn materialize_image(
        &self,
        id: &str,
        views_dir: &Path,
        out_path: Option<&Path>,
    ) -> Result<MaterializedImage, Error> {
        if id.is_empty()
            || id.contains(['/', '\\'])
            || id == "."
            || id == ".."
            || id.chars().any(char::is_control)
        {
            return Err(Error::of("not_found"));
        }
        let image = self.show_image(id)?;
        let ext = match image.encoding.as_str() {
            "image/webp" => "webp",
            "image/png" => "png",
            _ => return Err(Error::of("internal")),
        };
        let (dest, explicit_out) = match out_path {
            Some(path) => {
                let abs = std::path::absolute(path).map_err(|_| Error::of("usage"))?;
                (abs, true)
            }
            None => {
                ensure_private_views_dir(views_dir)?;
                (views_dir.join(format!("{id}.{ext}")), false)
            }
        };
        write_view_atomically(&dest, &image.bytes, explicit_out)?;
        Ok(MaterializedImage {
            path: dest,
            mime_type: image.encoding,
            width: image.width,
            height: image.height,
        })
    }

    /// Retained items matching `ids`, in caller order, each with its whole text.
    fn show_many(&self, ids: &[&str]) -> Result<Vec<Hit>, Error> {
        self.journal()
            .items(&agents(), ids)?
            .iter()
            .map(|record| hit(record, usize::MAX))
            .collect()
    }

    /// A markdown brief for a task (BRA-185 v1.2): items matching any term,
    /// best bm25 first (ties newest first, then by id), or with no terms the
    /// newest since `brief.since`, packed to `brief.budget` x 4 bytes.
    fn context(&self, terms: &str, brief: &Brief) -> Result<String, Error> {
        if !(100..=4000).contains(&brief.budget) {
            return Err(Error::of("budget_invalid"));
        }
        let words: Vec<&str> = terms.split_whitespace().collect();
        if words.is_empty() && brief.since.is_none() {
            return Err(Error::of("usage"));
        }
        let filter = Filter {
            since: brief
                .since
                .as_deref()
                .map(|s| since(self.journal(), s))
                .transpose()?,
            feeders: brief.feeders.clone(),
        };
        let journal = self.journal();
        let terms = (!words.is_empty()).then_some(terms);
        let (mut records, more) = journal.context(&agents(), terms, &filter)?;
        let one_hop_hits = surface_one_hop_onboard_briefs(journal, &words, &filter, &mut records)?;
        let items: Vec<_> = records.iter().filter_map(fields).collect();
        let hop_refs: std::collections::BTreeMap<&str, usize> = one_hop_hits
            .iter()
            .map(|(id, count)| (id.as_str(), *count))
            .collect();
        let items = context::rank_with_onboard_prior(items, &hop_refs);
        let empty =
            items.is_empty() && journal.recent(&agents(), &Filter::default(), 1)?.is_empty();
        Ok(context::pack(
            &words,
            brief.since.as_deref(),
            &items,
            more,
            empty,
            brief.budget,
        ))
    }

    fn status(&self) -> Result<Health, Error> {
        status::status(self.journal())
    }

    /// The oldest open coverage gap and the journal's formatted `generated_at`, if any.
    fn open_gap(&self) -> Result<Option<(Gap, String)>, Error> {
        status::open_gap(self.journal())
    }
}

impl Reads for Engine {
    fn journal(&self) -> &Journal {
        self.runtime.sink()
    }
}

/// What `search`, `recent`, `show`, `context` and `status` read through: `Journal::open_read`,
/// so the journal stays byte for byte as it was unless rows were due to expire.
pub struct Reader(Journal);

impl Reads for Reader {
    fn journal(&self) -> &Journal {
        &self.0
    }
}

impl Reader {
    /// As `Engine::open` waits and checks, but never writes the journal unless rows are due
    /// (`Journal::open_read`).
    pub fn open(paths: &Paths, clock: Rc<dyn WallClock>, wait: Duration) -> Result<Self, Error> {
        if wait > MAX_WAIT {
            return Err(Error::of("usage"));
        }
        let key = read_key(paths)?;
        let journal = waiting(paths, &key, wait, false, || {
            Journal::open_read_with_views(
                &paths.journal,
                key.as_ref(),
                Box::new(clock.clone()),
                Some(paths.views.clone()),
            )
        })?;
        if journal.workspaces()?.iter().any(|w| w != WORKSPACE) {
            return Err(Error::of("workspace_mismatch"));
        }
        journal::attach_installed_model(&journal, &paths.key);
        Ok(Self(journal))
    }
}

impl Engine {
    /// Encode live text that has no vector yet. The journal lock is dropped
    /// while the encoder runs, and each write checks the payload is still live.
    pub fn backfill(paths: &Paths, clock: Rc<dyn WallClock>, wait: Duration) -> Result<u64, Error> {
        if wait > MAX_WAIT {
            return Err(Error::of("usage"));
        }
        let key = read_key(paths)?;
        drop(open_waiting(paths, &key, &clock, wait)?);
        journal::backfill_installed_at(
            &paths.journal,
            key.as_ref(),
            &journal::model_dir(&paths.key),
            clock,
        )
        .map_err(Error::from)
    }
}

fn filter(journal: &Journal, query: &Query) -> Result<Filter, Error> {
    if !(1..=50).contains(&query.limit) || !(40..=2000).contains(&query.snippet_bytes) {
        return Err(Error::of("usage"));
    }
    let since = query
        .since
        .as_deref()
        .map(|s| since(journal, s))
        .transpose()?;
    Ok(Filter {
        since,
        feeders: query.feeders.clone(),
    })
}

/// `2h`, `1d` or an RFC 3339 time, by the engine's clock.
fn since(journal: &Journal, spec: &str) -> Result<String, Error> {
    let count = |n: &str, unit: u64| n.parse::<u64>().ok()?.checked_mul(unit);
    let ns = match spec.split_at_checked(spec.len().saturating_sub(1)) {
        Some((n, "h")) => count(n, 3_600_000_000_000),
        Some((n, "d")) => count(n, 86_400_000_000_000),
        _ => None,
    };
    match ns {
        Some(ns) => journal.wall_now_ns().checked_sub(ns).map(wall_utc),
        None => OffsetDateTime::parse(spec, &Rfc3339)
            .ok()
            .map(|_| spec.to_owned()),
    }
    .ok_or_else(|| Error::of("usage"))
}

fn codes(list: &'static str) -> impl Iterator<Item = &'static str> {
    list.split_whitespace()
}

fn agents() -> WorkspaceId {
    WorkspaceId::parse(WORKSPACE).expect("fixed workspace")
}

/// One fixed source per feeder, registered on every open.
fn source(feeder: Feeder) -> SourceId {
    let id = match feeder {
        Feeder::Git => "fa7f1500-0000-4000-8000-000000000001",
        Feeder::Note => "fa7f1500-0000-4000-8000-000000000002",
        Feeder::Window => "fa7f1500-0000-4000-8000-000000000003",
        Feeder::Shell => "fa7f1500-0000-4000-8000-000000000004",
        Feeder::Transcript => "fa7f1500-0000-4000-8000-000000000005",
        Feeder::Codex => "fa7f1500-0000-4000-8000-000000000006",
        Feeder::Cursor => "fa7f1500-0000-4000-8000-000000000007",
    };
    SourceId::parse(id).expect("fixed source")
}

fn source_off(feeder: Feeder) -> Error {
    Error {
        code: "source_disabled",
        newer_format: None,
        feeder: Some(feeder.id().to_owned()),
        detail: None,
    }
}

/// Whether `write_key` published its key or a racer's key was already there.
#[derive(Debug, PartialEq, Eq)]
enum KeyPublish {
    Published,
    LostRace,
}

/// Writes the key so it appears whole or not at all (FAT-1). The bytes go to a
/// temp file made `O_EXCL` 0600 (never a chmod after; umask can only narrow it) in
/// the key's folder and are fsynced; `link(2)` then publishes it under the real name,
/// failing if anything is already there, so a crash never leaves a short key and an
/// existing key is never replaced. The temp name is unlinked either way and the folder
/// fsynced. A crash between link and unlink leaves a 0600 temp file holding the key;
/// `reap_stale_key_temps` removes such orphans once their pid is gone.
fn write_key(path: &Path, key: &[u8; 32]) -> Result<KeyPublish, Error> {
    let internal = |_| Error::of("internal");
    let dir = path.parent().ok_or_else(|| Error::of("internal"))?;
    let mut nonce = [0u8; 8];
    fill_random(&mut nonce).map_err(internal)?;
    let tmp = dir.join(format!(
        ".agents.key.{}.{}",
        std::process::id(),
        u64::from_ne_bytes(nonce)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)
        .map_err(|_| Error::of("internal"))?;
    let linked = file
        .write_all(key)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::hard_link(&tmp, path));
    let _ = fs::remove_file(&tmp);
    match linked {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => return Ok(KeyPublish::LostRace),
        Err(_) => return Err(Error::of("internal")),
    }
    fs::File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|_| Error::of("internal"))?;
    Ok(KeyPublish::Published)
}

/// Removes key temp files whose creating pid is gone (FAT-1 follow-up). Best
/// effort: a failure or an unprovable temp never fails the caller. A temp counts
/// as ours only when its name is `.agents.key.<pid>.<nonce>`, it is a regular
/// file (never a symlink) owned by the euid with no group/other bits and at most
/// 32 bytes, and `kill(pid, 0)` says that pid no longer exists; a live pid, a
/// reused pid and this process are all left alone, so a racer mid-publish is
/// never reaped. Unlinking a hard-linked temp only drops that name: a published
/// `agents.key` keeps its bytes and goes back to one link.
fn reap_stale_key_temps(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    let mut removed = false;
    for entry in entries.flatten() {
        if !entry.file_name().to_str().is_some_and(is_stale_key_temp) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.uid() != euid || meta.mode() & 0o077 != 0 || meta.len() > 32 {
            continue;
        }
        if fs::remove_file(&path).is_ok() {
            removed = true;
        }
    }
    if removed && let Ok(dir_file) = fs::File::open(dir) {
        let _ = dir_file.sync_all();
    }
}

/// Whether a `.agents.key.<pid>.<nonce>` temp name's pid is gone.
fn is_stale_key_temp(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(".agents.key.") else {
        return false;
    };
    let Some((pid, nonce)) = rest.split_once('.') else {
        return false;
    };
    if nonce.contains('.') || nonce.parse::<u64>().is_err() {
        return false;
    }
    let Ok(pid) = pid.parse::<libc::pid_t>() else {
        return false;
    };
    pid > 0 && pid != libc::pid_t::try_from(std::process::id()).unwrap_or(-1) && !pid_alive(pid)
}

fn pid_alive(pid: libc::pid_t) -> bool {
    // SAFETY: signal 0 sends nothing; it only probes whether the pid exists.
    if unsafe { libc::kill(pid, 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Reads and verifies the 32-byte `agents.key` (same permission/owner/no-symlink checks as open).
pub fn read_key_bytes(paths: &Paths) -> Result<Zeroizing<[u8; 32]>, Error> {
    read_key(paths)
}

/// Applies Time Machine exclusion xattr on macOS (best effort, no-op on other OSes).
pub(crate) fn exclude_from_backup_path(path: &Path) {
    exclude_from_backup(path);
}

/// The key must be a 32-byte regular file this user owns, readable by no one
/// else, and never a symlink. Its bytes never pass through env or argv.
fn read_key(paths: &Paths) -> Result<Zeroizing<[u8; 32]>, Error> {
    let journal = fs::symlink_metadata(&paths.journal).is_ok();
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(&paths.key)
    {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Err(Error::of(if journal {
                "key_missing"
            } else {
                "not_initialized"
            }));
        }
        Err(_) => return Err(Error::of("key_invalid")),
    };
    let meta = file.metadata().map_err(|_| Error::of("key_invalid"))?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.len() != 32 {
        return Err(Error::of("key_invalid"));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(Error::of("key_permissions_too_open"));
    }
    key_dir_private(paths)?;
    // Only once the key and its folder have passed every check: clear temps a
    // crash left behind, so any command, not only `init`, tidies them.
    if let Some(dir) = paths.key.parent() {
        reap_stale_key_temps(dir);
    }
    let mut key = Zeroizing::new([0u8; 32]);
    file.read_exact(key.as_mut())
        .map_err(|_| Error::of("key_invalid"))?;
    Ok(key)
}

/// The key's folder, symlinks followed (a dotfile manager may link `~/.config`), must
/// be ours and closed to group and others, as OpenSSH wants of its key folder (FAT-1).
/// Nothing is chmodded: `key_permissions_too_open`, and the CLI names the folder and fix.
fn key_dir_private(paths: &Paths) -> Result<(), Error> {
    let dir = paths.key.parent().ok_or_else(|| Error::of("key_invalid"))?;
    let meta = fs::metadata(dir).map_err(|_| Error::of("key_invalid"))?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(Error::of("key_permissions_too_open"));
    }
    Ok(())
}

/// Time Machine's sticky exclusion, what `tmutil addexclusion` sets: the value is the
/// binary plist of the string `com.apple.backupd`.
pub const BACKUP_EXCLUDE_XATTR: &str = "com.apple.metadata:com_apple_backup_excludeItem";
pub const BACKUP_EXCLUDE_VALUE: [u8; 61] = *b"bplist00\x5f\x10\x11com.apple.backupd\x08\
    \0\0\0\0\0\0\x01\x01\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x1c";

/// Keeps the key out of Time Machine, best effort: a failure leaves the key where it is
/// and `init` carries on. Linux has no standard backup flag (docs/scope.md).
#[cfg(target_os = "macos")]
fn exclude_from_backup(key: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let (Ok(path), Ok(name)) = (
        std::ffi::CString::new(key.as_os_str().as_bytes()),
        std::ffi::CString::new(BACKUP_EXCLUDE_XATTR),
    ) else {
        return;
    };
    // SAFETY: both strings are NUL-terminated and outlive the call; the value is a
    // valid buffer of the length given. XATTR_NOFOLLOW: never tag a symlink's target.
    unsafe {
        libc::setxattr(
            path.as_ptr(),
            name.as_ptr(),
            BACKUP_EXCLUDE_VALUE.as_ptr().cast(),
            BACKUP_EXCLUDE_VALUE.len(),
            0,
            libc::XATTR_NOFOLLOW,
        );
    }
}

#[cfg(not(target_os = "macos"))]
fn exclude_from_backup(_key: &Path) {}

/// `init` on a setup that exists (BRA-187): WAL recovery under the writer lock and nothing
/// else (no upgrade, expiry, source registration or unpause), then the read-only checks an
/// open makes (key, format, workspace).
fn already_initialized(
    paths: &Paths,
    clock: Rc<dyn WallClock>,
    wait: Duration,
) -> Result<Init, Error> {
    if wait > MAX_WAIT {
        return Err(Error::of("usage"));
    }
    let key = read_key(paths)?;
    // `retry_missing`: a racing `init` may have published its key a moment ago
    // and still be creating the journal, so `journal_missing` is waited out
    // here (and only here) instead of being reported for a setup that exists.
    let recovered = waiting(paths, &key, wait, true, || {
        journal::recover(&paths.journal, key.as_ref())
    })?;
    let snapshot = waiting(paths, &key, wait, true, || {
        Snapshot::open(&paths.journal, key.as_ref(), Box::new(clock.clone()))
    })?;
    if snapshot.workspaces()?.iter().any(|w| w != WORKSPACE) {
        return Err(Error::of("workspace_mismatch"));
    }
    Ok(Init::AlreadyInitialized { recovered })
}

fn open_waiting(
    paths: &Paths,
    key: &[u8; 32],
    clock: &Rc<dyn WallClock>,
    wait: Duration,
) -> Result<Journal, Error> {
    waiting(paths, key, wait, false, || {
        Journal::open_at_with_views(
            &paths.journal,
            key,
            false,
            Box::new(clock.clone()),
            Some(paths.views.clone()),
        )
    })
}

fn ensure_private_dir(dir: &Path, create_parents: bool) -> Result<(), Error> {
    if create_parents && let Some(gp) = dir.parent() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(gp)
            .map_err(|_| Error::of("view_unsafe"))?;
    }
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            // SAFETY: geteuid has no preconditions and cannot fail.
            let euid = unsafe { libc::geteuid() };
            if meta.file_type().is_symlink()
                || !meta.is_dir()
                || meta.uid() != euid
                || meta.mode() & 0o077 != 0
            {
                return Err(Error::of("view_unsafe"));
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            DirBuilder::new()
                .mode(0o700)
                .create(dir)
                .map_err(|_| Error::of("view_unsafe"))?;
        }
        Err(_) => return Err(Error::of("view_unsafe")),
    }
    exclude_from_backup(dir);
    Ok(())
}

/// Ensures both the fatfish cache directory (`<cache>`) and `<cache>/views` exist with mode
/// `0700`, belong to this user, are not symlinks, and are marked Time-Machine-excluded on macOS.
fn ensure_private_views_dir(views_dir: &Path) -> Result<(), Error> {
    if let Some(parent) = views_dir.parent() {
        ensure_private_dir(parent, true)?;
    }
    ensure_private_dir(views_dir, false)?;
    Ok(())
}

/// Writes an image view file atomically (`0600` + `O_NOFOLLOW | O_EXCL` temp + `hard_link`),
/// refusing symlinks and never clobbering existing files blindly. Sets the Time Machine
/// exclusion xattr on macOS before publish.
fn write_view_atomically(dest: &Path, bytes: &[u8], explicit_out: bool) -> Result<(), Error> {
    let dir = dest.parent().ok_or_else(|| Error::of("usage"))?;
    let dir_ok = if explicit_out {
        fs::metadata(dir).is_ok_and(|m| m.is_dir())
    } else {
        fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir())
    };
    if !dir_ok {
        return Err(Error::of("usage"));
    }
    match fs::symlink_metadata(dest) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(Error::of("view_unsafe"));
            }
            if explicit_out {
                return Err(Error::of("view_exists"));
            }
            // SAFETY: geteuid has no preconditions and cannot fail.
            let euid = unsafe { libc::geteuid() };
            if meta.uid() != euid || meta.mode() & 0o077 != 0 {
                return Err(Error::of("view_unsafe"));
            }
            // Default cache path: reuse only when byte-identical; never clobber divergent data.
            let mut existing = Vec::new();
            let mut file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(dest)
                .map_err(|_| Error::of("view_unsafe"))?;
            file.read_to_end(&mut existing)
                .map_err(|_| Error::of("view_unsafe"))?;
            if existing == bytes {
                exclude_from_backup(dest);
                return Ok(());
            }
            return Err(Error::of("view_exists"));
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(Error::of("view_unsafe")),
    }

    let mut nonce = [0u8; 8];
    fill_random(&mut nonce).map_err(|_| Error::of("internal"))?;
    let tmp = dir.join(format!(
        ".fatfish-view.{}.{:016x}",
        std::process::id(),
        u64::from_ne_bytes(nonce)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)
        .map_err(|_| Error::of("internal"))?;
    let written = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .map(|()| exclude_from_backup(&tmp))
        .and_then(|()| fs::hard_link(&tmp, dest));
    let _ = fs::remove_file(&tmp);
    match written {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => return Err(Error::of("view_exists")),
        Err(_) => return Err(Error::of("internal")),
    }
    exclude_from_backup(dest);
    let _ = fs::File::open(dir).and_then(|d| d.sync_all());
    Ok(())
}

/// Retries a busy journal with jittered backoff, 5 ms doubling to 800 ms,
/// until `wait` runs out. With `retry_missing` a not-yet-created journal is
/// retried the same way; without it, it is refused at once. A newer journal
/// also reports its format, read under a shared lock.
fn waiting<T>(
    paths: &Paths,
    key: &[u8; 32],
    wait: Duration,
    retry_missing: bool,
    mut open: impl FnMut() -> Result<T, String>,
) -> Result<T, Error> {
    let start = Instant::now();
    let mut delay = Duration::from_millis(5);
    loop {
        match open() {
            Err(code)
                if (code == "journal_writer_already_open"
                    || (retry_missing && code == "journal_missing_no_reset"))
                    && start.elapsed() + delay <= wait =>
            {
                let mut jitter = [0u8];
                let _ = fill_random(&mut jitter);
                std::thread::sleep(delay + delay * u32::from(jitter[0]) / 512);
                delay = (delay * 2).min(Duration::from_millis(800));
            }
            Err(code) if code == "journal_schema_version_blocked" => {
                let stored = journal::stored_format(&paths.journal, key);
                return Err(Error {
                    newer_format: stored.ok().and_then(|f| journal::newer_format_line(&f)),
                    ..Error::of(&code)
                });
            }
            result => return result.map_err(Error::from),
        }
    }
}

fn scope(selector: &Selector) -> Forget {
    match selector {
        Selector::Id(id) => Forget::Item {
            workspace: agents(),
            observation_id: id.clone(),
        },
        Selector::Feeder(feeder) => Forget::Source {
            workspace: agents(),
            source: source(*feeder),
        },
        Selector::Ref(reference) => Forget::Ref {
            workspace: agents(),
            reference: reference.clone(),
        },
        Selector::All => Forget::All,
    }
}

fn surface_one_hop_onboard_briefs(
    journal: &Journal,
    words: &[&str],
    filter: &Filter,
    records: &mut Vec<Record>,
) -> Result<std::collections::BTreeMap<String, usize>, Error> {
    if !filter.feeders.is_empty() && !filter.feeders.contains(&Feeder::Note) {
        return Ok(std::collections::BTreeMap::new());
    }
    let existing_ids: std::collections::BTreeSet<String> = records
        .iter()
        .filter_map(|r| r.envelope["observation_id"].as_str().map(str::to_owned))
        .collect();
    let cand_ids: Vec<&str> = existing_ids.iter().map(String::as_str).collect();
    let cand_locators: Vec<String> = records
        .iter()
        .filter_map(|r| r.envelope["item"]["locator"].as_str().map(str::to_owned))
        .collect();
    let loc_refs: Vec<&str> = cand_locators.iter().map(String::as_str).collect();
    let matched =
        crate::onboard::compact::lookup_one_hop_briefs(journal, words, &cand_ids, &loc_refs)?;
    let mut boosts = std::collections::BTreeMap::new();
    let ws = agents();
    for (brief_id, count) in matched {
        boosts.insert(brief_id.clone(), count);
        if existing_ids.contains(&brief_id) {
            continue;
        }
        if let Some(record) = journal.item(&ws, &brief_id)? {
            let within_since = match filter.since.as_deref() {
                Some(since) => record.envelope["time"]["wall_start"]
                    .as_str()
                    .is_some_and(|w| w >= since),
                None => true,
            };
            if within_since {
                records.push(record);
            }
        }
    }
    Ok(boosts)
}

fn cleanup_forgotten_onboard_views(journal: &Journal, selector: &Selector) {
    let Ok(root) = crate::onboard::hot::onboard_root_from_journal_dir(journal.directory()) else {
        return;
    };
    if matches!(selector, Selector::All) {
        let _ = crate::onboard::hot::cleanup_views(&root, None);
        return;
    }
    let views_dir = root.join("views");
    if crate::onboard::verify_private_dir(&root).is_err()
        || crate::onboard::verify_private_dir(&views_dir).is_err()
    {
        return;
    }
    let Ok(entries) = fs::read_dir(&views_dir) else {
        return;
    };
    let mut live_sessions = std::collections::BTreeSet::new();
    if crate::onboard::compact::has_onboard_tables(journal.db()).unwrap_or(false) {
        let mut cursor = String::new();
        loop {
            let Ok(rows) = journal.db().query(
                "SELECT session_id FROM sessions WHERE session_id>?1 ORDER BY session_id ASC LIMIT 500",
                &[crate::storage::Param::Text(&cursor)],
            ) else {
                break;
            };
            if rows.is_empty() {
                break;
            }
            for r in &rows {
                if let Some(crate::storage::Cell::Text(s)) = r.first() {
                    cursor = s.clone();
                    live_sessions.insert(s.clone());
                }
            }
            if rows.len() < 500 {
                break;
            }
        }
    }
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(uuid) = name.to_str() else { continue };
        let still_hot = fs::symlink_metadata(root.join(uuid)).is_ok();
        if !still_hot && !live_sessions.contains(uuid) {
            let _ = crate::onboard::hot::cleanup_views(&root, Some(uuid));
        } else if !live_sessions.contains(uuid)
            || matches!(
                selector,
                Selector::Id(_) | Selector::Ref(_) | Selector::Feeder(_)
            )
        {
            // Wipe exported cold-frame view PNGs whenever a session is forgotten (even with
            // `--hold 24h`) or a frame/ref/feeder is forgotten; active hot `f-*.png` views stay intact.
            let sess_views = views_dir.join(uuid);
            if crate::onboard::verify_private_dir(&sess_views).is_ok()
                && let Ok(files) = fs::read_dir(&sess_views)
            {
                for f in files.flatten() {
                    let fname = f.file_name();
                    if fname.to_str().is_some_and(|n| n.starts_with("cold-f-")) {
                        let _ = fs::remove_file(f.path());
                    }
                }
            }
        }
    }
}

/// An RFC 3339 time to the whole second, as hits show it.
fn second(at: &str) -> Option<String> {
    let at = OffsetDateTime::parse(at, &Rfc3339).ok()?;
    at.replace_nanosecond(0).ok()?.format(&Rfc3339).ok()
}

/// A record's feeder, ref, locator, id, text, and whether an image is currently retained;
/// none when its text has expired.
fn fields(record: &Record) -> Option<context::Item<'_>> {
    let envelope = &record.envelope;
    let feeder = serde_json::from_value(envelope["source"]["agent"]["feeder"].clone()).ok()?;
    let reference = envelope["item"]["ref"].as_str();
    let locator = envelope["item"]["locator"].as_str();
    let id = envelope["observation_id"].as_str()?;
    Some(context::Item {
        feeder,
        reference,
        locator,
        id,
        text: record.text.as_ref()?.as_str(),
        has_image: record.image_availability == "retained",
    })
}

fn hits(records: Vec<Record>, query: &Query) -> Result<Vec<Hit>, Error> {
    records
        .iter()
        .map(|r| hit(r, query.snippet_bytes))
        .collect()
}

fn hit(record: &Record, snippet_bytes: usize) -> Result<Hit, Error> {
    let envelope = &record.envelope;
    let text = |value: &serde_json::Value| value.as_str().map(str::to_owned);
    let at = text(&envelope["time"]["wall_start"]).and_then(|at| second(&at));
    let feeder = serde_json::from_value(envelope["source"]["agent"]["feeder"].clone());
    let body = record.text.as_ref().map_or("", |t| t.as_str());
    match (text(&envelope["observation_id"]), feeder, at) {
        (Some(id), Ok(feeder), Some(at)) => Ok(Hit {
            id,
            feeder,
            reference: text(&envelope["item"]["ref"]),
            locator: text(&envelope["item"]["locator"]),
            at,
            snippet: journal::snippet(body, snippet_bytes),
        }),
        _ => Err(Error::of("internal")),
    }
}
