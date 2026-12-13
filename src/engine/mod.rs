//! The `fatfish` engine: the `agents` journal behind a fixed, code-owned
//! policy. Personal capture is unreachable from here: the workspace is a
//! constant, and a store holding any other workspace is refused.

mod consent;
mod context;
pub mod egress;
mod import;
mod ingest;
mod keyfile;
mod lens;
mod media;
mod moments;
mod secret;
pub mod similar;
mod status;
#[cfg(test)]
mod tests;
mod views;

pub use consent::{Ask, Consent, Hold, Set};
pub use egress::{SanitizedOutput, sanitize as sanitize_egress, sanitize_context_brief};
pub(crate) use ingest::Item;
pub use ingest::{Ingested, Issue, Line, Reject};
pub use keyfile::read_key_bytes;
use keyfile::{
    KeyPublish, key_dir_private, read_key, reap_stale_init_dirs, reap_stale_key_temps, write_key,
};
pub use lens::Window;
pub use media::{DEFAULT_CONTEXT_MAX_IMAGES, MAX_CONTEXT_IMAGES, MAX_SHOW_IMAGES, ShowImageItem};
pub use moments::{Moment, group_moments_with_images};
pub use secret::looks_secret;
pub use similar::{
    CAPTURE_NEAR_DUP_WINDOW_SECS, DEFAULT_SIMILAR_DISTANCE, DEFAULT_SIMILAR_LIMIT,
    MAX_SIMILAR_LIMIT, NEAR_DUPLICATE_DISTANCE, SimilarHit, SimilarQuery,
    TILE_CHANGED_BIT_THRESHOLD,
};
pub use status::{Continuity, Gap, Health, Source, State};
pub(crate) use views::exclude_from_backup as exclude_from_backup_path;
pub use views::{
    BACKUP_EXCLUDE_VALUE, BACKUP_EXCLUDE_XATTR, VIEW_TTL_SECS, exclude_from_backup,
    sweep_expired_views, sweep_expired_views_with_ttl,
};
use views::{cleanup_forgotten_onboard_views, surface_one_hop_onboard_briefs};

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use serde::Serialize;
use serde_json::json;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::{Zeroize, Zeroizing};

use crate::appshot::{APPSHOT_TEXT_PROJECTION, PreparedAppshot};
use crate::clock::{MonotonicClock, WallClock};
use crate::ids::{
    BootId, DeviceId, Feeder, GapReason, Modality, RetentionClass, SourceId, SubmissionId,
    WorkspaceId,
};
use crate::journal::{
    self, AppshotMeta, Filter, Forget, Journal, JournalSubmission, Outcome, Record, SYNTHETIC_BOOT,
    SYNTHETIC_DEVICE, Snapshot, StoredImage, TEXT_ENCODING, approved_text, wall_utc,
};
use crate::storage::StorageProbe;
use crate::storage::host::{fill_random, random_key, random_uuid, retry_busy};

const WORKSPACE: &str = "agents";
const FEED_ROOTS_KEY: &str = "feed_roots";
const AGENT_ADAPTERS_KEY: &str = "agent_adapters";
const MAX_LINES: usize = 500;
const MAX_INPUT_BYTES: usize = 8 * 1024 * 1024;
const MAX_WAIT: Duration = Duration::from_secs(60);

/// Exit 1: an ingest line, or the whole call, is refused, or `show`'s id names no item.
const INGEST: &str = "secret_detected text_too_large unknown_field invalid_json \
    unsupported_version unknown_feeder empty_text field_too_long field_invalid batch_too_large \
    not_found source_disabled source_paused appshot_excluded_app appshot_private_window \
    window_images_disabled invalid_image image_not_found view_exists view_unsafe \
    storage_quota_exceeded";
/// Exit 2: carry on without fatfish, do not retry. The journal's own
/// refusals (`journal::exit_code`) are all here, so none reads as `internal`.
const BLOCKED: &str = "not_initialized key_missing key_permissions_too_open key_invalid \
    key_unreadable wrong_key journal_schema_version_blocked \
    sqlcipher_build_not_verified workspace_mismatch internal journal_missing \
    journal_snapshot_unavailable journal_gap_feeder_unknown \
    storage_full journal_read_only journal_corrupt journal_io_error";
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
            "sqlite_query_13" | "journal_storage_reserve" => "storage_full",
            "sqlite_query_8" => "journal_read_only",
            "sqlite_query_11" => "journal_corrupt",
            "sqlite_query_10" => "journal_io_error",
            "sqlite_query_5" | "journal_wal_reader_blocked" => "journal_writer_already_open",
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
    /// When true, return only items with a live retained image payload.
    pub images_only: bool,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            limit: 10,
            since: None,
            feeders: Vec::new(),
            snippet_bytes: 240,
            images_only: false,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub near_duplicate_of: Option<String>,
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

/// `fatfish forget --dry-run`: how many items and coverage gaps match, and the
/// items' first and last capture times.
pub struct Preview {
    pub count: u64,
    pub gaps: u64,
    pub first_at: Option<String>,
    pub last_at: Option<String>,
}

/// `fatfish context` options. Out-of-range budgets are `budget_invalid`.
pub struct Brief {
    /// Tokens, about bytes/4: 100 to 4000.
    pub budget: usize,
    /// `2h`, `1d` or an RFC 3339 time; with no terms, required.
    pub since: Option<String>,
    /// Empty means every feeder.
    pub feeders: Vec<Feeder>,
    /// Maximum images materialized beneath selected bullets (`0` = text only, `1..=8` with `--with-images`).
    pub max_images: usize,
    /// When true, consider only items with a live retained image payload.
    pub images_only: bool,
}

impl Default for Brief {
    fn default() -> Self {
        Self {
            budget: 800,
            since: None,
            feeders: Vec::new(),
            max_images: 0,
            images_only: false,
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

/// Snapshot of journal identity and monotonic progress for `feed-stat.v1` invalidation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyncToken {
    pub owner_id: String,
    pub next_device_sequence: i64,
    pub feed_epoch: u64,
}

/// Outcome of [`Engine::ingest_feed_lines`]: per-line statuses plus how many feeder lines
/// were suppressed by active 30-day forget tombstones.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct FeedIngestReport {
    pub statuses: Vec<Status>,
    pub tombstoned: usize,
}

/// Revision resolution for a Markdown note section against live and tombstoned notes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NoteRevision {
    /// Emit a new note (base ref or next revision `-2`, `-3`, ...).
    New(String),
    /// Latest live revision already matches the section text byte-for-byte.
    Unchanged {
        reference: String,
        observation_id: String,
    },
    /// Candidate revision has an active 30-day forget tombstone.
    Tombstoned(String),
}

pub struct Engine {
    journal: Journal,
    monotonic: MonotonicClock,
    views_dir: PathBuf,
}

fn storage_write_error(journal: &mut Journal) -> Error {
    match journal.take_last_storage_error() {
        Some(cause) => Error::from(cause),
        None => Error::of("internal"),
    }
}

/// Content-free mid-batch failure note: kind + line number, never line text.
fn ingest_diag(line: usize, error: &Error) {
    let kind = error.detail.as_deref().unwrap_or(error.code);
    let _ = writeln!(std::io::stderr(), "ingest: line {line}: {kind}");
    #[cfg(test)]
    tests::record_ingest_diag(line, kind);
}

enum AdmittedPlan {
    Done(Status),
    Tombstoned,
    Write { now_ns: u64, sub_id: SubmissionId },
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
        let journal_parent = paths
            .journal
            .parent()
            .ok_or_else(|| Error::of("internal"))?;
        reap_stale_init_dirs(journal_parent);

        // Initialize the encrypted journal in a private staging dir using the in-memory key
        // BEFORE publishing `agents.key`: if SCHEMA fails (e.g. ENOSPC/EACCES), staging is
        // removed and `--home` is left unbricked, while `paths.journal/journal.db` still never
        // appears before `agents.key`.
        let mut nonce = [0u8; 8];
        fill_random(&mut nonce).map_err(|_| Error::of("internal"))?;
        let staging = journal_parent.join(format!(
            ".agents.init.{}.{:016x}",
            std::process::id(),
            u64::from_ne_bytes(nonce)
        ));
        match Journal::open_at_with_views(
            &staging,
            key.as_ref(),
            true,
            Box::new(clock.clone()),
            Some(paths.views.clone()),
        ) {
            Ok(journal) => drop(journal),
            Err(err) => {
                let _ = fs::remove_dir_all(&staging);
                return Err(Error::from(err));
            }
        }

        // A racer published its key first: discard our staging dir and wait out its rename.
        match write_key(&paths.key, &key) {
            Ok(KeyPublish::Published) => {}
            Ok(KeyPublish::LostRace) => {
                let _ = fs::remove_dir_all(&staging);
                return already_initialized(paths, clock, wait);
            }
            Err(err) => {
                let _ = fs::remove_dir_all(&staging);
                return Err(err);
            }
        }
        let published_key_id = regular_file_identity(&paths.key);
        exclude_from_backup(&paths.key);
        if let Err(err) = publish_staged_journal(&staging, &paths.journal) {
            let _ = fs::remove_dir_all(&staging);
            if let Some(expected_id) = published_key_id {
                rollback_published_key(&paths.key, expected_id, &key);
            }
            return Err(Error::with_detail("internal", Some(err.to_string())));
        }
        let _ = fs::File::open(journal_parent).and_then(|d| d.sync_all());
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
        Ok(Self {
            journal,
            monotonic: MonotonicClock::default(),
            views_dir: paths.views.clone(),
        })
    }

    pub(crate) fn journal_mut(&mut self) -> &mut Journal {
        &mut self.journal
    }

    /// One result per stdin line, in order. Over 500 lines or 8 MiB, nothing
    /// is stored (`batch_too_large`). The lines commit in one transaction and no
    /// result is returned before it does. A line that fails to store rolls back
    /// alone: the others still commit, and that line is
    /// `Status::Rejected` with `write_failed`. If SQLite rolls the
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
        self.ingest_batch(
            lines.into_iter().map(Line::parse),
            input.len() as u64,
            false,
        )
        .map(|report| report.statuses)
    }

    /// One result per pre-validated `Line`, in order. Enforces the same 500-line /
    /// 8 MiB batch cap, single consent read, lazy write transaction, and per-line
    /// savepoint rollback semantics as [`Self::ingest`] without a JSON round-trip.
    pub fn ingest_lines(&mut self, lines: Vec<Line>) -> Result<Vec<Status>, Error> {
        self.ingest_lines_inner(lines, false)
            .map(|report| report.statuses)
    }

    /// Like [`Self::ingest_lines`], but checks active 30-day forget tombstones for any
    /// line carrying a `ref`. Tombstoned items are skipped (counted in `tombstoned` and
    /// not emitted as failures) so forgotten feeder items stay forgotten for 30 days.
    pub fn ingest_feed_lines(&mut self, lines: Vec<Line>) -> Result<FeedIngestReport, Error> {
        self.ingest_lines_inner(lines, true)
    }

    fn ingest_lines_inner(
        &mut self,
        lines: Vec<Line>,
        check_tombstones: bool,
    ) -> Result<FeedIngestReport, Error> {
        let incoming = lines
            .iter()
            .map(|line| line.approx_bytes() as u64)
            .fold(0u64, u64::saturating_add);
        if lines.len() > MAX_LINES || incoming > MAX_INPUT_BYTES as u64 {
            return Err(Error::of("batch_too_large"));
        }
        self.ingest_batch(
            lines.into_iter().map(|line| Ok(Ingested::Item(line))),
            incoming,
            check_tombstones,
        )
    }

    fn ingest_batch<I>(
        &mut self,
        items: I,
        incoming_bytes: u64,
        check_tombstones: bool,
    ) -> Result<FeedIngestReport, Error>
    where
        I: IntoIterator<Item = Result<Ingested, Reject>>,
    {
        let mut read_tx = false;
        let result = self.ingest_batch_inner(items, incoming_bytes, check_tombstones, &mut read_tx);
        if read_tx {
            let _ = self.journal.db().execute("ROLLBACK", &[]);
        }
        result
    }

    fn ingest_batch_inner<I>(
        &mut self,
        items: I,
        incoming_bytes: u64,
        check_tombstones: bool,
        read_tx: &mut bool,
    ) -> Result<FeedIngestReport, Error>
    where
        I: IntoIterator<Item = Result<Ingested, Reject>>,
    {
        let iter = items.into_iter();
        let mut statuses = Vec::with_capacity(iter.size_hint().0);
        let mut tombstoned = 0usize;
        let (mut failed, mut batch) = (None, false);
        let mut consent: Option<consent::Book> = None;
        let workspace = agents();
        let mut cached_src: Option<(Feeder, SourceId)> = None;
        for (index, item) in iter.enumerate() {
            let line_no = index + 1;
            let item = match item {
                Ok(item) => item,
                Err(code) => {
                    statuses.push(Status::Rejected(code));
                    continue;
                }
            };
            let feeder = match &item {
                Ingested::Item(line) => line.feeder,
                Ingested::Gap(feeder) => *feeder,
            };
            // Hold one read-only DEFERRED transaction across consent + duplicate/tombstone probes
            // so 100%-duplicate or tombstoned batches acquire a single WAL read-mark instead of
            // one per item, while still performing zero WAL writes or fsyncs.
            if !batch && !*read_tx && !self.journal.batch_open() {
                self.journal.db().execute("BEGIN DEFERRED", &[])?;
                *read_tx = true;
            }
            // One consent read covers the batch: Engine holds the exclusive writer lock
            // and ingest never mutates source_consent.
            let book = match &consent {
                Some(book) => book,
                None => consent.insert(self.book()?),
            };
            if let Some(hold) = book.hold(feeder) {
                statuses.push(Status::Refused { feeder, hold });
                continue;
            }
            // Check captured time bounds and existing/tombstoned refs before lazily opening a
            // write transaction, so refused, out-of-window, tombstoned, or 100%-duplicate batches
            // execute zero SQLite write transactions and zero WAL fsyncs.
            let stored = match item {
                Ingested::Item(line) => {
                    let src = match &cached_src {
                        Some((cached_feeder, src)) if *cached_feeder == line.feeder => src,
                        _ => &cached_src.insert((line.feeder, source(line.feeder))).1,
                    };
                    match self.check_existing_admitted_in(&line, &workspace, src, check_tombstones)
                    {
                        Ok(AdmittedPlan::Done(status)) => Ok(status),
                        Ok(AdmittedPlan::Tombstoned) => {
                            tombstoned += 1;
                            continue;
                        }
                        Ok(AdmittedPlan::Write { now_ns, sub_id }) => {
                            if !batch {
                                if *read_tx {
                                    self.journal.db().execute("ROLLBACK", &[])?;
                                    *read_tx = false;
                                }
                                self.journal.begin_batch(incoming_bytes)?;
                                batch = true;
                            }
                            let res = self.store_prepared(&line, &workspace, src, now_ns, sub_id);
                            if check_tombstones
                                && matches!(res, Ok(Status::Ok(_)))
                                && line.feeder == Feeder::Note
                                && let Some(reference) = line.reference()
                                && reference.starts_with("md:")
                            {
                                let (base, rev) = context::split_revision(reference);
                                self.journal.record_md_head_in_tx(src, base, rev)?;
                            }
                            res
                        }
                        Err(error) if !batch => return Err(error),
                        Err(error) => Err(error),
                    }
                }
                Ingested::Gap(feeder) => {
                    if !batch {
                        if *read_tx {
                            self.journal.db().execute("ROLLBACK", &[])?;
                            *read_tx = false;
                        }
                        self.journal.begin_batch(incoming_bytes)?;
                        batch = true;
                    }
                    self.journal
                        .record_feeder_gap(feeder)
                        .map(|()| Status::Gap)
                        .map_err(Error::from)
                }
            };
            match stored {
                Ok(status) => statuses.push(status),
                Err(error) => {
                    // SQLite rolled the whole batch back by itself: write nothing
                    // more, nothing is acked, and the COMMIT below fails.
                    if !self.journal.batch_open() {
                        failed.get_or_insert(error);
                        break;
                    }
                    // Savepoint rolled back alone: report this line, keep going.
                    // The others still commit.
                    ingest_diag(line_no, &error);
                    statuses.push(Status::Rejected(Reject::from("write_failed")));
                }
            }
        }
        if batch {
            self.journal.commit_batch()?;
        }
        failed.map_or(
            Ok(FeedIngestReport {
                statuses,
                tombstoned,
            }),
            Err,
        )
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

    /// Validates `line.captured` against the journal clock and checks whether a referenced
    /// submission is already stored. Returns `AdmittedPlan::Done` when no write is needed
    /// (out-of-window rejection or existing duplicate), or `AdmittedPlan::Write` with the
    /// resolved write plan.
    fn check_existing_admitted_in(
        &self,
        line: &Line,
        workspace: &WorkspaceId,
        src: &SourceId,
        check_tombstones: bool,
    ) -> Result<AdmittedPlan, Error> {
        let now_ns = self.journal.wall_now_ns();
        let now = OffsetDateTime::from_unix_timestamp_nanos(now_ns.into())
            .map_err(|_| Error::of("internal"))?;
        let issue = match line.captured {
            Some(at) if at > now => Some(Issue::Future),
            Some(at) if at + time::Duration::days(journal::TEXT_RETENTION_DAYS) <= now => {
                Some(Issue::Expired)
            }
            _ => None,
        };
        if let Some(issue) = issue {
            return Ok(AdmittedPlan::Done(Status::Rejected(Reject {
                code: "field_invalid",
                field: Some(("captured", issue)),
            })));
        }
        match self.resolve_submission_id(
            workspace,
            src,
            line.feeder,
            line.item.reference(),
            check_tombstones,
        )? {
            ResolveId::Write(sub_id) => Ok(AdmittedPlan::Write { now_ns, sub_id }),
            ResolveId::Dup(dup) => Ok(AdmittedPlan::Done(dup)),
            ResolveId::Tombstoned => Ok(AdmittedPlan::Tombstoned),
        }
    }

    fn store_admitted(&mut self, line: &Line) -> Result<Status, Error> {
        let (workspace, src) = (agents(), source(line.feeder));
        match self.check_existing_admitted_in(line, &workspace, &src, false)? {
            AdmittedPlan::Write { now_ns, sub_id } => {
                self.store_prepared(line, &workspace, &src, now_ns, sub_id)
            }
            AdmittedPlan::Done(status) => Ok(status),
            AdmittedPlan::Tombstoned => unreachable!("store_admitted disables tombstone check"),
        }
    }

    fn store_prepared(
        &mut self,
        line: &Line,
        workspace: &WorkspaceId,
        src: &SourceId,
        now_ns: u64,
        sub_id: SubmissionId,
    ) -> Result<Status, Error> {
        let mono_start = self.monotonic.monotonic_ns();
        let mono_end = mono_start.saturating_add(1);
        let (wall_start_ns, wall_end_ns) = match line.captured {
            Some(at) => {
                let ns = at.unix_timestamp_nanos() as u64;
                (ns, ns)
            }
            None => (now_ns, now_ns.saturating_add(1)),
        };
        let submission = self
            .journal
            .agent_text_submission(
                workspace,
                src,
                line.feeder,
                sub_id,
                &line.text,
                &line.item,
                wall_start_ns,
                wall_end_ns,
                mono_start,
                mono_end,
            )
            .map_err(|_| Error::of("internal"))?;
        match self.journal.store(submission) {
            Outcome::Committed { observation_id, .. } => Ok(Status::Ok(observation_id)),
            Outcome::Superseded { observation_id } => Ok(Status::Dup(Some(observation_id))),
            Outcome::WriteFailed => Err(storage_write_error(&mut self.journal)),
            Outcome::Rejected(_) => Err(Error::of("internal")),
        }
    }

    fn resolve_submission_id(
        &self,
        workspace: &WorkspaceId,
        src: &SourceId,
        feeder: Feeder,
        reference: Option<&str>,
        check_tombstones: bool,
    ) -> Result<ResolveId, Error> {
        match reference {
            Some(r) => {
                let id = self.journal.ref_submission_id(feeder, r);
                if let Some(stored) = self.journal.observation_for(workspace, src, &id)? {
                    return Ok(ResolveId::Dup(Status::Dup(Some(stored))));
                }
                if check_tombstones && self.journal.is_tombstoned(src, &id)? {
                    return Ok(ResolveId::Tombstoned);
                }
                Ok(ResolveId::Write(id))
            }
            None => {
                let raw = random_uuid().map_err(|_| Error::of("internal"))?;
                SubmissionId::parse(&raw)
                    .map(ResolveId::Write)
                    .map_err(|_| Error::of("internal"))
            }
        }
    }

    /// Sets one source. Already being in that state writes nothing.
    /// Pause and resume of a source that is off, or was never set, are `source_disabled`.
    pub fn set_source(&mut self, feeder: Feeder, ask: Ask) -> Result<Set, Error> {
        let mut book = self.book()?;
        let (state, changed) = book.apply(feeder, ask).map_err(|_| source_off(feeder))?;
        if changed {
            self.journal.store_source_consent(&book.encode())?;
        }
        Ok(Set {
            state,
            changed,
            capture_enabled: book.capture_enabled(),
        })
    }

    /// Apply a single explicit choice to all feeders and the current adapter registry.
    /// No discovery, hook installation or file imports happen during this transaction.
    pub fn set_all_sources(
        &mut self,
        enable: bool,
        images: bool,
        adapters: &[&str],
    ) -> Result<Set, Error> {
        let mut book = self.book()?;
        let ask = if enable { Ask::Enable } else { Ask::Disable };
        let mut changed = false;
        for feeder in Feeder::ALL {
            changed |= book.apply(feeder, ask).map_err(|_| source_off(feeder))?.1;
        }
        // As with a single source, disabling Window revokes pictures, and enabling
        // text alone never grants picture access.
        if enable && images {
            changed |= book.apply_window_images(true).1;
        }
        let names = if enable { adapters } else { &[] };
        let names = normalize_meta_list(names.iter().copied())?;
        changed |= self.agent_adapters()? != names;
        if changed {
            let encoded = serde_json::to_string(&names).map_err(|_| Error::of("internal"))?;
            self.journal.store_schema_meta_bumping_epoch(&[
                ("source_consent", &book.encode()),
                (AGENT_ADAPTERS_KEY, &encoded),
            ])?;
        }
        Ok(Set {
            state: if enable {
                Consent::Enabled
            } else {
                Consent::Off
            },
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
            self.journal.store_source_consent(&book.encode())?;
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
        self.journal.set_image_ring_cap(cap_bytes);
    }

    /// Pins or unpins an observation's image so ring eviction preserves it (`p_i = 1`).
    pub fn set_image_pinned(&mut self, observation_id: &str, pinned: bool) -> Result<(), Error> {
        self.journal
            .set_image_pinned(observation_id, pinned)
            .map_err(Error::from)
    }

    /// Runs the rolling image ring eviction utility $U(i)$ against `cap_bytes`.
    pub fn evict_image_ring(&mut self, cap_bytes: u64) -> Result<Vec<String>, Error> {
        self.journal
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
        let book = self.book()?;
        if let Some(hold) = book.hold(Feeder::Window) {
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
        if !book.window_images_allowed() {
            if !fallback_text {
                return Ok(AppshotStore::Status(Status::Rejected(Reject::from(
                    "window_images_disabled",
                ))));
            }
            return Ok(match self.store_admitted(&line)? {
                Status::Ok(id) => AppshotStore::TextOnlyFallback(id),
                other => AppshotStore::Status(other),
            });
        }
        let (workspace, src) = (agents(), source(Feeder::Window));
        let sub_id = match self.resolve_submission_id(
            &workspace,
            &src,
            Feeder::Window,
            line.item.reference(),
            false,
        )? {
            ResolveId::Write(id) => id,
            ResolveId::Dup(dup) => return Ok(AppshotStore::Status(dup)),
            ResolveId::Tombstoned => unreachable!("appshot disables tombstone check"),
        };

        let submission =
            self.build_appshot_submission(workspace.clone(), src, sub_id, appshot, &line.item)?;
        let outcome = if fallback_text {
            self.journal.store(submission)
        } else {
            self.journal.store_without_image_fallback(submission)
        };
        match outcome {
            Outcome::Committed { observation_id, .. } => {
                let retained_image = self
                    .journal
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
            Outcome::WriteFailed => Err(storage_write_error(&mut self.journal)),
            Outcome::Rejected(GapReason::StorageBlocked) => Ok(AppshotStore::Status(
                Status::Rejected(Reject::from("storage_quota_exceeded")),
            )),
            Outcome::Rejected(_) => Ok(AppshotStore::Status(Status::Rejected(Reject::from(
                "invalid_image",
            )))),
        }
    }

    /// Like [`Self::store_appshot`], also checking the last 24h of stored `tiled_dhash`
    /// entries for an earlier visual near-duplicate when a paired appshot commits.
    ///
    /// Never drops the capture; returns `(store_outcome, near_duplicate_of)`.
    pub fn store_appshot_with_near_dup(
        &mut self,
        appshot: &PreparedAppshot,
        fallback_text: bool,
    ) -> Result<(AppshotStore, Option<String>), Error> {
        let stored = self.store_appshot(appshot, fallback_text)?;
        let near_dup = match (&stored, appshot.tiled_dhash) {
            (AppshotStore::Paired(id), Some(dhash)) => self
                .journal
                .find_nearest_prior_dhash(
                    &agents(),
                    &dhash,
                    NEAR_DUPLICATE_DISTANCE,
                    CAPTURE_NEAR_DUP_WINDOW_SECS,
                    Some(id),
                )
                .ok()
                .flatten(),
            _ => None,
        };
        Ok((stored, near_dup))
    }

    fn build_appshot_submission(
        &mut self,
        workspace: WorkspaceId,
        src: SourceId,
        sub_id: SubmissionId,
        appshot: &PreparedAppshot,
        item: &Item,
    ) -> Result<JournalSubmission, Error> {
        let mono_start = self.monotonic.monotonic_ns();
        let mono_end = mono_start.saturating_add(1);
        let wall_start_ns = self.journal.wall_now_ns();
        let wall_end_ns = wall_start_ns.saturating_add(1);
        let wall_start = wall_utc(wall_start_ns);
        let wall_end = wall_utc(wall_end_ns);
        let capture_group = random_uuid().map_err(|_| Error::of("internal"))?;

        let text_payload = self.journal.prepare_payload(
            &workspace,
            Modality::Text,
            TEXT_ENCODING,
            APPSHOT_TEXT_PROJECTION,
            approved_text(&appshot.text),
        );
        let image_payload = self.journal.prepare_payload(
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
                "policy_epoch": "0",
                "session_epoch": "0",
                "source_epoch": "0",
                "grant_ids": ["agents-window-text"],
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
        Ok(JournalSubmission {
            id: sub_id,
            workspace,
            source: src,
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
        })
    }

    fn book(&self) -> Result<consent::Book, Error> {
        consent::Book::decode(self.journal.read_source_consent()?.as_deref())
            .map_err(|_| Error::of("internal"))
    }

    fn admit(&self, feeder: Feeder) -> Result<Option<Hold>, Error> {
        Ok(self.book()?.hold(feeder))
    }

    /// `None` when this source may store. Off when it was never enabled.
    pub fn source_hold(&self, feeder: Feeder) -> Result<Option<Hold>, Error> {
        self.admit(feeder)
    }

    /// Snapshot of `(owner_id, next_device_sequence, feed_epoch)` for `feed-stat.v1`.
    pub fn sync_token(&self) -> Result<SyncToken, Error> {
        Reads::sync_token(self)
    }

    /// Encrypted canonical watched Markdown folders (`schema_meta['feed_roots']`).
    pub fn feed_roots(&self) -> Result<Vec<String>, Error> {
        Reads::feed_roots(self)
    }

    /// Updates `schema_meta['feed_roots']` (sorted, deduplicated), bumping `feed_epoch`
    /// atomically when the list changes. Returns `true` if modified.
    pub fn set_feed_roots(&mut self, roots: &[String]) -> Result<bool, Error> {
        self.store_string_list_meta(FEED_ROOTS_KEY, roots)
    }

    /// Encrypted opt-in extra agent adapters (`schema_meta['agent_adapters']`), default empty.
    pub fn agent_adapters(&self) -> Result<Vec<String>, Error> {
        Reads::agent_adapters(self)
    }

    /// Updates `schema_meta['agent_adapters']` (sorted, deduplicated), bumping `feed_epoch`
    /// atomically when the list changes. Returns `true` if modified.
    pub fn set_agent_adapters(&mut self, adapters: &[String]) -> Result<bool, Error> {
        self.store_string_list_meta(AGENT_ADAPTERS_KEY, adapters)
    }

    fn store_string_list_meta(&mut self, key: &str, items: &[String]) -> Result<bool, Error> {
        let normalized = normalize_meta_list(items.iter().map(String::as_str))?;
        let current = read_string_list_meta(&self.journal, key)?;
        if current == normalized {
            return Ok(false);
        }
        let encoded = serde_json::to_string(&normalized).map_err(|_| Error::of("internal"))?;
        self.journal
            .store_schema_meta_bumping_epoch(&[(key, &encoded)])?;
        Ok(true)
    }

    /// Returns how many items and coverage gaps were forgotten.
    pub fn forget(&mut self, selector: &Selector) -> Result<Forgot, Error> {
        let (items, gaps) = self.journal.forget_counted(&scope(selector))?;
        cleanup_forgotten_onboard_views(&self.journal, selector);
        Ok(Forgot { items, gaps })
    }

    /// What `forget` would delete, read without opening the engine: no expiry,
    /// checkpoint or maintenance, so the journal stays byte for byte as it was.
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
        })
    }

    /// Which build is running. Fails closed when the SQLCipher self-check does.
    pub fn version() -> Result<Version, Error> {
        let info = StorageProbe::inspect_linked()?;
        if !info.eligible {
            return Err(Error::of("sqlcipher_build_not_verified"));
        }
        Ok(Version {
            version: env!("CARGO_PKG_VERSION"),
            git_sha: option_env!("FATFISH_GIT_SHA").unwrap_or("unknown"),
            journal_format: journal::journal_format(),
            cipher_version: info.cipher_version,
            sqlite_source_id: info.sqlite_source_id,
            crypto_provider: info.crypto_provider,
            self_check: "ok",
        })
    }
}

/// The read commands, over the writer's journal (`Engine`) or a read-only one (`Reader`).
pub trait Reads {
    fn journal(&self) -> &Journal;
    fn views_dir(&self) -> &Path;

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
        let mut fetched = fetch_recent_moments(self.journal(), query, now, offset)?;
        for (h, _) in &mut fetched.pairs {
            scrub_hit(h);
        }
        Ok(fetched.moments)
    }

    /// Clusters recent items into calm Moments and returns the deduplicated `Hit`s
    /// referenced by the surviving moments in wire order (moment order, then each
    /// moment's `item_ids` order) from a single journal read pass.
    fn recent_moments_with_items(
        &self,
        query: &Query,
        now: OffsetDateTime,
        offset: &dyn Fn(i64) -> time::UtcOffset,
    ) -> Result<(Vec<Moment>, Vec<Hit>), Error> {
        let fetched = fetch_recent_moments(self.journal(), query, now, offset)?;
        let grouped = fetched.moments;
        // `fetched.pairs` comes directly from `recent_for_moments` (newest first by full
        // nanosecond `wall_start_utc DESC, device_sequence DESC`), so reversing yields true
        // chronological oldest-first ranks even for captures within the same wall-clock second.
        let chronological_rank: std::collections::HashMap<String, usize> = fetched
            .pairs
            .iter()
            .rev()
            .enumerate()
            .map(|(rank, (h, _))| (h.id.clone(), rank))
            .collect();
        let mut hits: Vec<Option<Hit>> = fetched.pairs.into_iter().map(|(h, _)| Some(h)).collect();
        let chosen: Vec<usize> = {
            let mut index_by_id: std::collections::HashMap<&str, usize> =
                std::collections::HashMap::with_capacity(hits.len());
            for (idx, slot) in hits.iter().enumerate() {
                if let Some(h) = slot {
                    index_by_id.entry(h.id.as_str()).or_insert(idx);
                }
            }
            let total_refs = grouped.iter().map(|m| m.item_ids.len()).sum();
            let mut chosen = Vec::with_capacity(total_refs);
            for moment in &grouped {
                for id in &moment.item_ids {
                    if let Some(idx) = index_by_id.remove(id.as_str()) {
                        chosen.push(idx);
                    }
                }
            }
            chosen
        };
        let mut items: Vec<Hit> = chosen
            .into_iter()
            .filter_map(|idx| hits[idx].take())
            .collect();
        for h in hits.iter_mut().flatten() {
            scrub_hit(h);
        }
        if !fetched.visual_ids.is_empty() {
            let mut candidate_ids: Vec<&str> = Vec::new();
            for moment in &grouped {
                if moment.item_ids.len() < 2 {
                    continue;
                }
                let count = moment
                    .item_ids
                    .iter()
                    .filter(|id| fetched.visual_ids.contains(id.as_str()))
                    .count();
                if count >= 2 {
                    for id in &moment.item_ids {
                        if fetched.visual_ids.contains(id.as_str()) {
                            candidate_ids.push(id.as_str());
                        }
                    }
                }
            }
            if !candidate_ids.is_empty() {
                let dhashes = self
                    .journal()
                    .dhash_by_observation_ids(&agents(), &candidate_ids)?;
                moments::tag_near_duplicates(&grouped, &mut items, &dhashes, &chronological_rank);
            }
        }
        Ok((grouped, items))
    }

    /// Visually similar items across the 30-day retention window, nearest first
    /// (tie-break by newest `wall_start_utc`, then id), never returning `id` itself.
    ///
    /// Returns `not_found` when `id` does not exist or has expired, and `image_not_found`
    /// when `id` exists without a 128-byte `tiled_dhash`.
    fn similar(&self, id: &str, query: &SimilarQuery) -> Result<Vec<SimilarHit>, Error> {
        if !(1..=MAX_SIMILAR_LIMIT).contains(&query.limit)
            || !query.max_distance.is_finite()
            || !(0.0..=1.0).contains(&query.max_distance)
            || !(40..=2000).contains(&query.snippet_bytes)
        {
            return Err(Error::of("usage"));
        }
        let since_canon = query
            .since
            .as_deref()
            .map(|s| since(self.journal(), s))
            .transpose()?;
        let ws = agents();
        let query_dhash = match self.journal().item_dhash(&ws, id)? {
            None => return Err(Error::of("not_found")),
            Some(None) => return Err(Error::of("image_not_found")),
            Some(Some(dhash)) => dhash,
        };
        let records = self.journal().similar_records(
            &ws,
            &query_dhash,
            Some(id),
            query.max_distance,
            since_canon.as_deref(),
            query.limit,
            TILE_CHANGED_BIT_THRESHOLD,
        )?;
        let mut out = Vec::with_capacity(records.len());
        for (record, metrics) in records {
            out.push(SimilarHit {
                hit: hit(&record, query.snippet_bytes)?,
                distance: metrics.distance,
                changed_tiles: metrics.changed_tiles,
            });
        }
        Ok(out)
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
        views::materialize_image(self, id, views_dir, out_path)
    }

    /// Materializes a retained image to a per-request ephemeral owner-only file in `views_dir`
    /// (`<views_dir>/<id>-rpc-<pid>-<nonce>.<ext>`) so app decode-and-unlink calls never remove
    /// 15-minute CLI/agent view files (`<views_dir>/<id>.<ext>`).
    fn materialize_ephemeral_image(
        &self,
        id: &str,
        views_dir: &Path,
    ) -> Result<MaterializedImage, Error> {
        views::materialize_ephemeral_image(self, id, views_dir)
    }

    /// Materializes 1 to [`MAX_SHOW_IMAGES`] requested items' images in caller order.
    fn materialize_show_images(
        &self,
        ids: &[&str],
        views_dir: &Path,
        out_path: Option<&Path>,
    ) -> Result<Vec<ShowImageItem>, Error> {
        media::materialize_show_images(self, ids, views_dir, out_path)
    }

    /// Retained items matching `ids`, in caller order, each with its whole text.
    fn show_many(&self, ids: &[&str]) -> Result<Vec<Hit>, Error> {
        self.journal()
            .items(&agents(), ids)?
            .iter()
            .map(|record| hit(record, usize::MAX))
            .collect()
    }

    /// A markdown brief for a task: items matching any term,
    /// best bm25 first (ties newest first, then by id), or with no terms the
    /// newest since `brief.since`, packed to `brief.budget` x 4 bytes.
    fn context(&self, terms: &str, brief: &Brief) -> Result<String, Error> {
        if !(100..=4000).contains(&brief.budget) {
            return Err(Error::of("budget_invalid"));
        }
        if brief.max_images > MAX_CONTEXT_IMAGES {
            return Err(Error::of("usage"));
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
            images_only: brief.images_only,
        };
        let journal = self.journal();
        let terms = (!words.is_empty()).then_some(terms);
        let (mut records, more) = journal.context(&agents(), terms, &filter)?;
        let one_hop_hits = surface_one_hop_onboard_briefs(journal, &words, &filter, &mut records)?;
        let visual_ids: Vec<&str> = records
            .iter()
            .filter(|r| r.image_availability != "unavailable")
            .filter_map(|r| r.envelope["observation_id"].as_str())
            .collect();
        let dhashes = if visual_ids.is_empty() {
            std::collections::HashMap::new()
        } else {
            journal.dhash_by_observation_ids(&agents(), &visual_ids)?
        };
        let items: Vec<_> = records.iter().filter_map(|r| fields(r, &dhashes)).collect();
        let hop_refs: std::collections::BTreeMap<&str, usize> = one_hop_hits
            .iter()
            .map(|(id, count)| (id.as_str(), *count))
            .collect();
        let items = context::rank_with_onboard_prior(items, &hop_refs);
        let empty =
            items.is_empty() && journal.recent(&agents(), &Filter::default(), 1)?.is_empty();
        if brief.max_images == 0 {
            return Ok(context::pack(
                &words,
                brief.since.as_deref(),
                &items,
                more,
                empty,
                brief.budget,
            ));
        }
        let image_costs = media::context_image_line_costs(self.views_dir(), &records);
        let outcome = context::pack_with_image_budget(
            &words,
            brief.since.as_deref(),
            &items,
            &image_costs,
            brief.max_images,
            more,
            empty,
            brief.budget,
        );
        media::render_context_with_images(
            self,
            self.views_dir(),
            outcome,
            brief.max_images,
            brief.budget,
        )
    }

    fn status(&self) -> Result<Health, Error> {
        status::status(self.journal())
    }

    /// The oldest open coverage gap and the journal's formatted `generated_at`, if any.
    fn open_gap(&self) -> Result<Option<(Gap, String)>, Error> {
        status::open_gap(self.journal())
    }

    /// Snapshot of `(owner_id, next_device_sequence, feed_epoch)` for `feed-stat.v1`.
    fn sync_token(&self) -> Result<SyncToken, Error> {
        let (owner_id, next_device_sequence, feed_epoch) = self.journal().sync_token()?;
        Ok(SyncToken {
            owner_id,
            next_device_sequence,
            feed_epoch,
        })
    }

    /// `None` when `feeder` may store. Off when it was never enabled.
    fn source_hold(&self, feeder: Feeder) -> Result<Option<Hold>, Error> {
        let book = consent::Book::decode(self.journal().read_source_consent()?.as_deref())
            .map_err(|_| Error::of("internal"))?;
        Ok(book.hold(feeder))
    }

    /// Canonical watched Markdown folder paths from encrypted `schema_meta['feed_roots']`.
    fn feed_roots(&self) -> Result<Vec<String>, Error> {
        read_string_list_meta(self.journal(), FEED_ROOTS_KEY)
    }

    /// Opt-in extra agent adapters from encrypted `schema_meta['agent_adapters']`.
    fn agent_adapters(&self) -> Result<Vec<String>, Error> {
        read_string_list_meta(self.journal(), AGENT_ADAPTERS_KEY)
    }

    /// Resolves whether a Markdown note section (`base_ref`, `text`) is unchanged,
    /// tombstoned, or needs a new/bumped revision (`base`, `base-2`, `base-3`, ...).
    /// Uses the persisted `mdhead` pointer in `schema_meta` so expired earlier revisions
    /// (`base`, `-2`) never cause a live or forgotten `-3`+ head to wrap back to `base`.
    fn resolve_note_revision(&self, base_ref: &str, text: &str) -> Result<NoteRevision, Error> {
        let journal = self.journal();
        let ws = agents();
        let src = source(Feeder::Note);

        let rev_ref = |rev: u32| -> String {
            if rev == 1 {
                base_ref.to_owned()
            } else {
                format!("{base_ref}-{rev}")
            }
        };

        let probe_live = |reference: &str| -> Result<Option<String>, Error> {
            let id = journal.ref_submission_id(Feeder::Note, reference);
            journal.observation_for(&ws, &src, &id).map_err(Error::from)
        };

        let stored_head = journal.md_head(&src, base_ref)?;
        let start = stored_head.max(1);
        let start_ref = rev_ref(start);

        let (mut latest_rev, mut latest_ref, mut latest_obs) =
            if let Some(obs_id) = probe_live(&start_ref)? {
                (start, start_ref, obs_id)
            } else if stored_head > 0 {
                // Persisted head is not live: if it was explicitly forgotten, keep it tombstoned
                // rather than falling back to `base` or advancing past the forgotten head.
                if journal.is_ref_tombstoned(&src, Feeder::Note, &start_ref)? {
                    return Ok(NoteRevision::Tombstoned(start_ref));
                }
                let next_rev = stored_head
                    .checked_add(1)
                    .ok_or_else(|| Error::of("internal"))?;
                let next_ref = rev_ref(next_rev);
                if let Some(obs_id) = probe_live(&next_ref)? {
                    (next_rev, next_ref, obs_id)
                } else if journal.is_ref_tombstoned(&src, Feeder::Note, &next_ref)?
                    || journal.is_md_body_tombstoned(&src, text)?
                {
                    return Ok(NoteRevision::Tombstoned(next_ref));
                } else {
                    // Earlier head naturally expired after 30 days without being forgotten:
                    // advance monotonically instead of wrapping back to `base`.
                    return Ok(NoteRevision::New(next_ref));
                }
            } else {
                // No persisted head yet (legacy/direct-ingested note): probe `base` and `-2`.
                if journal.is_ref_tombstoned(&src, Feeder::Note, base_ref)? {
                    return Ok(NoteRevision::Tombstoned(base_ref.to_owned()));
                }
                let rev2 = rev_ref(2);
                if let Some(obs_id) = probe_live(&rev2)? {
                    (2u32, rev2, obs_id)
                } else if journal.is_ref_tombstoned(&src, Feeder::Note, &rev2)? {
                    return Ok(NoteRevision::Tombstoned(rev2));
                } else if journal.is_md_body_tombstoned(&src, text)? {
                    return Ok(NoteRevision::Tombstoned(base_ref.to_owned()));
                } else {
                    return Ok(NoteRevision::New(base_ref.to_owned()));
                }
            };

        // Advance to the highest contiguous live revision (`-2`, `-3`, ...).
        while let Some(next_rev) = latest_rev.checked_add(1) {
            let candidate = rev_ref(next_rev);
            if let Some(obs_id) = probe_live(&candidate)? {
                latest_rev = next_rev;
                latest_ref = candidate;
                latest_obs = obs_id;
            } else {
                break;
            }
        }

        let unchanged = journal
            .item(&ws, &latest_obs)?
            .is_some_and(|record| record.text.as_deref().map(String::as_str) == Some(text));
        if unchanged {
            return Ok(NoteRevision::Unchanged {
                reference: latest_ref,
                observation_id: latest_obs,
            });
        }
        let next_rev = latest_rev
            .checked_add(1)
            .ok_or_else(|| Error::of("internal"))?;
        let next_ref = rev_ref(next_rev);
        if journal.is_ref_tombstoned(&src, Feeder::Note, &next_ref)?
            || journal.is_md_body_tombstoned(&src, text)?
        {
            return Ok(NoteRevision::Tombstoned(next_ref));
        }
        Ok(NoteRevision::New(next_ref))
    }
}

impl Reads for Engine {
    fn journal(&self) -> &Journal {
        &self.journal
    }

    fn views_dir(&self) -> &Path {
        &self.views_dir
    }
}

/// What `search`, `recent`, `show`, `context` and `status` read through: `Journal::open_read`,
/// so the journal stays byte for byte as it was unless rows were due to expire.
pub struct Reader {
    journal: Journal,
    views_dir: PathBuf,
}

impl Reads for Reader {
    fn journal(&self) -> &Journal {
        &self.journal
    }

    fn views_dir(&self) -> &Path {
        &self.views_dir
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
        Ok(Self {
            journal,
            views_dir: paths.views.clone(),
        })
    }
}

/// Hourly refresh cadence matching `evict::EXPIRY_CADENCE_SECS`, so a long-lived `rpc`
/// reader periodically re-runs physical expiry and drops any expired vectors from RAM.
const PERSISTENT_EXPIRY_REFRESH_NS: u64 = 3_600_000_000_000;

#[derive(Clone, Copy, Eq, PartialEq)]
struct KeyIdentity {
    dev: u64,
    ino: u64,
    len: u64,
    mtime_secs: i64,
    mtime_nsec: i64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct FileIdentity {
    dev: u64,
    ino: u64,
}

struct CachedReader {
    reader: Reader,
    key_id: KeyIdentity,
    journal_dir_id: FileIdentity,
    db_path: PathBuf,
    db_id: FileIdentity,
    data_version: i64,
    schema_version: i64,
    checked_wall_ns: u64,
}

/// Persistent read-only `Reader` cache for `fatfish rpc`: keeps SQLCipher, the
/// prepared-statement LRU, and the in-memory vector cache warm across read commands
/// while never holding `writer.lock` across idle waits.
#[derive(Default)]
pub struct ReaderCache {
    cached: Option<CachedReader>,
    #[cfg(test)]
    opens: u64,
    #[cfg(test)]
    reuses: u64,
    #[cfg(test)]
    external_reloads: u64,
}

impl ReaderCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Drops the cached connection immediately, finalizing every prepared statement and
    /// releasing SQLCipher state. Called on every write command, storage/I/O error, and shutdown.
    pub fn invalidate(&mut self) {
        self.cached = None;
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> (bool, u64, u64, u64) {
        (
            self.cached.is_some(),
            self.opens,
            self.reuses,
            self.external_reloads,
        )
    }

    /// Runs `f` against a warm read-only `Reader`, checking file/key identity and
    /// `PRAGMA data_version` before reuse. Acquires a shared `writer.lock` only for the
    /// duration of `f` and drops it before returning.
    pub fn with_reader<T>(
        &mut self,
        paths: &Paths,
        clock: Rc<dyn WallClock>,
        wait: Duration,
        f: impl FnOnce(&Reader) -> Result<T, Error>,
    ) -> Result<T, Error> {
        if wait > MAX_WAIT {
            return Err(Error::of("usage"));
        }
        let now_ns = clock.wall_ns();
        let still_valid = self.cached.as_ref().is_some_and(|c| {
            key_identity(paths) == Some(c.key_id)
                && dir_identity(&paths.journal) == Some(c.journal_dir_id)
                && regular_file_identity(&c.db_path) == Some(c.db_id)
                && now_ns >= c.checked_wall_ns
                && now_ns - c.checked_wall_ns < PERSISTENT_EXPIRY_REFRESH_NS
        });
        if !still_valid {
            self.cached = None;
        }

        if self.cached.is_some() {
            let lock_res = {
                let c = self.cached.as_ref().expect("checked");
                lock_shared_waiting(c.reader.journal(), wait)
            };
            let _guard = match lock_res {
                Ok(guard) => guard,
                Err(err) => {
                    self.cached = None;
                    return Err(err);
                }
            };
            let sync_res = {
                let c = self.cached.as_mut().expect("checked");
                c.reader
                    .journal()
                    .sync_external_changes(&mut c.data_version, &mut c.schema_version)
            };
            match sync_res {
                Ok(changed) => {
                    #[cfg(test)]
                    {
                        self.reuses += 1;
                        if changed {
                            self.external_reloads += 1;
                        }
                    }
                    let c = self.cached.as_ref().expect("checked");
                    if changed && !c.reader.journal().has_encoder() {
                        journal::attach_installed_model(c.reader.journal(), &paths.key);
                    }
                    let res = f(&c.reader);
                    drop(_guard);
                    if res.as_ref().is_err_and(should_invalidate_on_error) {
                        self.cached = None;
                    }
                    return res;
                }
                Err(_) => {
                    drop(_guard);
                    self.cached = None;
                }
            }
        }

        let key = read_key(paths)?;
        let key_id = key_identity(paths);
        let journal_dir_id = dir_identity(&paths.journal);
        match waiting(paths, &key, wait, false, || {
            Journal::open_persistent_read_with_views(
                &paths.journal,
                key.as_ref(),
                Box::new(clock.clone()),
                Some(paths.views.clone()),
            )
        }) {
            Ok((journal, _guard, data_version, schema_version)) => {
                if journal.workspaces()?.iter().any(|w| w != WORKSPACE) {
                    return Err(Error::of("workspace_mismatch"));
                }
                journal::attach_installed_model(&journal, &paths.key);
                #[cfg(test)]
                {
                    self.opens += 1;
                }
                let db_path = journal.directory().join("journal.db");
                let db_id = regular_file_identity(&db_path);
                let reader = Reader {
                    journal,
                    views_dir: paths.views.clone(),
                };
                let res = f(&reader);
                drop(_guard);
                if res.as_ref().is_err_and(should_invalidate_on_error) {
                    return res;
                }
                if let (Some(key_id), Some(journal_dir_id), Some(db_id)) =
                    (key_id, journal_dir_id, db_id)
                {
                    self.cached = Some(CachedReader {
                        reader,
                        key_id,
                        journal_dir_id,
                        db_path,
                        db_id,
                        data_version,
                        schema_version,
                        checked_wall_ns: now_ns,
                    });
                }
                res
            }
            Err(err) if is_readonly_shm_open_error(&err) => {
                let reader = Reader::open(paths, clock, wait)?;
                f(&reader)
            }
            Err(err) => Err(err),
        }
    }
}

fn should_invalidate_on_error(err: &Error) -> bool {
    !matches!(
        err.code,
        "not_found" | "image_not_found" | "usage" | "budget_invalid"
    )
}

fn is_readonly_shm_open_error(err: &Error) -> bool {
    err.code == "journal_read_only" || err.detail.as_deref() == Some("sqlite_query_14")
}

fn key_identity(paths: &Paths) -> Option<KeyIdentity> {
    let meta = fs::symlink_metadata(&paths.key).ok()?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    if meta.file_type().is_symlink()
        || !meta.is_file()
        || meta.uid() != euid
        || meta.len() != 32
        || meta.mode() & 0o077 != 0
    {
        return None;
    }
    key_dir_private(paths).ok()?;
    Some(KeyIdentity {
        dev: meta.dev(),
        ino: meta.ino(),
        len: meta.len(),
        mtime_secs: meta.mtime(),
        mtime_nsec: meta.mtime_nsec(),
    })
}

fn dir_identity(path: &Path) -> Option<FileIdentity> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return None;
    }
    Some(FileIdentity {
        dev: meta.dev(),
        ino: meta.ino(),
    })
}

fn regular_file_identity(path: &Path) -> Option<FileIdentity> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    Some(FileIdentity {
        dev: meta.dev(),
        ino: meta.ino(),
    })
}

/// Unlinks a newly published key after `fs::rename(staging, journal)` failed, only after
/// verifying the path still refers to the exact same regular-file inode and 32-byte key we
/// just published.
fn rollback_published_key(path: &Path, expected_id: FileIdentity, expected_key: &[u8; 32]) {
    let Ok(mut file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
    else {
        return;
    };
    let Ok(meta) = file.metadata() else {
        return;
    };
    if !meta.is_file()
        || meta.len() != 32
        || meta.dev() != expected_id.dev
        || meta.ino() != expected_id.ino
    {
        return;
    }
    let mut bytes = Zeroizing::new([0u8; 32]);
    if file.read_exact(bytes.as_mut()).is_err() || bytes.as_ref() != expected_key {
        return;
    }
    drop(file);
    if regular_file_identity(path) == Some(expected_id)
        && fs::remove_file(path).is_ok()
        && let Some(dir) = path.parent()
    {
        let _ = fs::File::open(dir).and_then(|d| d.sync_all());
    }
}

fn publish_staged_journal(staging: &Path, journal: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if let Some(hook) = init_rename_fault::take() {
        return hook(staging, journal);
    }
    fs::rename(staging, journal)
}

fn lock_shared_waiting(
    journal: &Journal,
    wait: Duration,
) -> Result<journal::SharedLockGuard, Error> {
    retry_busy(
        wait,
        |code: &String| code == "journal_writer_already_open",
        || journal.lock_shared(),
    )
    .map_err(Error::from)
}

impl Engine {
    /// Encode live text that has no vector yet. The journal lock is dropped
    /// while the encoder runs, and each write checks the payload is still live.
    pub fn backfill(paths: &Paths, clock: Rc<dyn WallClock>, wait: Duration) -> Result<u64, Error> {
        if wait > MAX_WAIT {
            return Err(Error::of("usage"));
        }
        let key = read_key(paths)?;
        let mut validated_workspace = false;
        journal::backfill_installed_with(&journal::model_dir(&paths.key), wait, || {
            let journal = open_waiting(paths, &key, &clock, wait)?;
            if !validated_workspace {
                if journal.workspaces()?.iter().any(|w| w != WORKSPACE) {
                    return Err(Error::of("workspace_mismatch"));
                }
                validated_workspace = true;
            }
            Ok(journal)
        })
    }
}

fn filter(journal: &Journal, query: &Query) -> Result<Filter, Error> {
    filter_with_max_limit(journal, query, 50)
}

fn filter_with_max_limit(
    journal: &Journal,
    query: &Query,
    max_limit: usize,
) -> Result<Filter, Error> {
    if !(1..=max_limit).contains(&query.limit) || !(40..=2000).contains(&query.snippet_bytes) {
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
        images_only: query.images_only,
    })
}

/// `2h`, `1d` or an RFC 3339 time, canonicalized to UTC (`YYYY-MM-DDTHH:MM:SS.NNNNNNNNNZ`)
/// so lexicographical comparisons in SQL and `views.rs` always agree.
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
            .map(journal::format_utc),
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

/// `init` on a setup that exists: WAL recovery under the writer lock and nothing
/// else (no expiry, source registration or unpause), then the read-only checks an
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

/// Retries a busy journal with jittered backoff, 5 ms doubling to 50 ms,
/// until `wait` runs out. With `retry_missing` a not-yet-created journal is
/// retried the same way; without it, it is refused at once. A newer journal
/// also reports its format, read under a shared lock.
fn waiting<T>(
    paths: &Paths,
    key: &[u8; 32],
    wait: Duration,
    retry_missing: bool,
    open: impl FnMut() -> Result<T, String>,
) -> Result<T, Error> {
    match retry_busy(
        wait,
        |code: &String| {
            code == "journal_writer_already_open"
                || (retry_missing && code == "journal_missing_no_reset")
        },
        open,
    ) {
        Err(code) if code == "journal_schema_version_blocked" => {
            let stored = journal::stored_format(&paths.journal, key);
            Err(Error {
                newer_format: stored.ok().and_then(|f| journal::newer_format_line(&f)),
                ..Error::of(&code)
            })
        }
        result => result.map_err(Error::from),
    }
}

enum ResolveId {
    Write(SubmissionId),
    Dup(Status),
    Tombstoned,
}

fn normalize_meta_list<'a>(items: impl Iterator<Item = &'a str>) -> Result<Vec<String>, Error> {
    let mut normalized = Vec::with_capacity(items.size_hint().0);
    for item in items {
        if item.is_empty() || item.chars().any(char::is_control) {
            return Err(Error::of("usage"));
        }
        normalized.push(item.to_owned());
    }
    normalized.sort();
    normalized.dedup();
    Ok(normalized)
}

fn read_string_list_meta(journal: &Journal, key: &str) -> Result<Vec<String>, Error> {
    match journal.read_schema_meta(key)? {
        None => Ok(Vec::new()),
        Some(raw) => serde_json::from_str::<Vec<String>>(&raw).map_err(|_| Error::of("internal")),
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

/// An RFC 3339 time to the whole second, as hits show it.
fn second(at: &str) -> Option<String> {
    let at = OffsetDateTime::parse(at, &Rfc3339).ok()?;
    at.replace_nanosecond(0).ok()?.format(&Rfc3339).ok()
}

/// A record's feeder, ref, locator, id, text, whether an image is currently retained,
/// and optional `tiled_dhash`; none when its text has expired.
fn fields<'a>(
    record: &'a Record,
    dhashes: &std::collections::HashMap<String, crate::appshot::TiledDhash>,
) -> Option<context::Item<'a>> {
    let envelope = &record.envelope;
    let feeder = envelope["source"]["agent"]["feeder"]
        .as_str()
        .and_then(Feeder::parse)?;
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
        tiled_dhash: dhashes.get(id).copied(),
    })
}

struct FetchedMoments {
    moments: Vec<Moment>,
    pairs: Vec<(Hit, bool)>,
    visual_ids: std::collections::HashSet<String>,
}

fn fetch_recent_moments(
    journal: &Journal,
    query: &Query,
    now: OffsetDateTime,
    offset: &dyn Fn(i64) -> time::UtcOffset,
) -> Result<FetchedMoments, Error> {
    let filter = filter_with_max_limit(journal, query, 100)?;
    let fetch_limit = query.limit.saturating_mul(8).clamp(80, 400);
    let records = journal.recent_for_moments(&agents(), &filter, fetch_limit)?;
    let mut pairs = Vec::with_capacity(records.len());
    let mut visual_ids = std::collections::HashSet::new();
    for record in &records {
        let has_image = record.image_availability == "retained";
        match hit(record, query.snippet_bytes) {
            Ok(h) => {
                if record.image_availability != "unavailable" {
                    visual_ids.insert(h.id.clone());
                }
                pairs.push((h, has_image));
            }
            Err(err) => {
                for (h, _) in &mut pairs {
                    scrub_hit(h);
                }
                return Err(err);
            }
        }
    }
    let mut moments = moments::group_moments_with_images(&pairs, now, offset);
    moments.truncate(query.limit);
    Ok(FetchedMoments {
        moments,
        pairs,
        visual_ids,
    })
}

fn scrub_hit(hit: &mut Hit) {
    hit.id.zeroize();
    if let Some(r) = &mut hit.reference {
        r.zeroize();
    }
    if let Some(l) = &mut hit.locator {
        l.zeroize();
    }
    hit.at.zeroize();
    hit.snippet.zeroize();
    if let Some(dup) = &mut hit.near_duplicate_of {
        dup.zeroize();
    }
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
    let feeder = envelope["source"]["agent"]["feeder"]
        .as_str()
        .and_then(Feeder::parse);
    let body = record.text.as_ref().map_or("", |t| t.as_str());
    match (text(&envelope["observation_id"]), feeder, at) {
        (Some(id), Some(feeder), Some(at)) => Ok(Hit {
            id,
            feeder,
            reference: text(&envelope["item"]["ref"]),
            locator: text(&envelope["item"]["locator"]),
            at,
            snippet: journal::snippet(body, snippet_bytes),
            image: (record.image_availability == "retained").then_some(true),
            near_duplicate_of: None,
        }),
        _ => Err(Error::of("internal")),
    }
}

#[cfg(test)]
mod init_rename_fault {
    use std::cell::RefCell;
    use std::path::Path;

    type Hook = Box<dyn FnOnce(&Path, &Path) -> std::io::Result<()>>;

    thread_local! {
        static HOOK: RefCell<Option<Hook>> = RefCell::new(None);
    }

    pub(super) fn inject(hook: impl FnOnce(&Path, &Path) -> std::io::Result<()> + 'static) {
        HOOK.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    }

    pub(super) fn take() -> Option<Hook> {
        HOOK.with(|slot| slot.borrow_mut().take())
    }
}
