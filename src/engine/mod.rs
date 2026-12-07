//! The `fatfish` engine: the `agents` journal behind a fixed, code-owned
//! policy. Personal capture is unreachable from here: the workspace is a
//! constant, and a store holding any other workspace is refused.

mod consent;
mod context;
mod ingest;
mod lens;
mod status;
#[cfg(test)]
mod tests;

pub use crate::runtime::sink::Issue;
pub use consent::{Ask, Consent, Hold, Set};
pub use ingest::{Ingested, Line, Reject, looks_secret};
pub use lens::Window;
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

use crate::journal::{self, Filter, Forget, Journal, Record, Snapshot};
use crate::policy::authority::PolicyAuthority;
use crate::policy::clock::{MonotonicClock, WallClock};
use crate::policy::identity::SourceIdentity;
use crate::policy::ids::{Feeder, SourceId, WorkspaceId};
use crate::runtime::adapter::Candidate;
use crate::runtime::sink::{Sink, wall_utc};
use crate::runtime::{CaptureOutcome, CaptureRuntime};
use crate::storage::StorageProbe;
use crate::storage::host::{fill_random, random_key};

const WORKSPACE: &str = "agents";
const POLICY: &str = r#"{"schema_version":1,"capture_enabled":true,"grants":[{"id":"agents-git-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"git"},"text":true},{"id":"agents-note-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"note"},"text":true},{"id":"agents-window-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"window"},"text":true},{"id":"agents-shell-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"shell"},"text":true},{"id":"agents-transcript-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"transcript"},"text":true},{"id":"agents-codex-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"codex"},"text":true},{"id":"agents-cursor-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"cursor"},"text":true}]}"#;
const MAX_LINES: usize = 500;
const MAX_INPUT_BYTES: usize = 8 * 1024 * 1024;
const MAX_WAIT: Duration = Duration::from_secs(60);

/// Exit 1: an ingest line, or the whole call, is refused, or `show`'s id names no item.
const INGEST: &str = "secret_detected text_too_large unknown_field invalid_json \
    unsupported_version unknown_feeder empty_text field_too_long field_invalid batch_too_large \
    not_found source_disabled source_paused";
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

/// Where the key and the journal live: `~/.config/fatfish/agents.key` and
/// `~/.local/share/fatfish/agents/` by default (the binary resolves those).
pub struct Paths {
    pub key: PathBuf,
    pub journal: PathBuf,
}

impl Paths {
    /// `DIR/agents.key` and `DIR/agents/`.
    pub fn under(home: &Path) -> Result<Self, Error> {
        let home = std::path::absolute(home).map_err(|_| Error::of("usage"))?;
        Ok(Self {
            key: home.join("agents.key"),
            journal: home.join("agents"),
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
    /// `AlreadyInitialized`, a partial or unsafe one is refused. Nothing is ever
    /// deleted or replaced.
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
        write_key(&paths.key, &key)?;
        exclude_from_backup(&paths.key);
        drop(Journal::open_at(
            &paths.journal,
            key.as_ref(),
            true,
            Box::new(clock.clone()),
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
        for feeder in Feeder::ALL {
            let approved = json!({"source_id": source(feeder).as_str(), "kind": "agent",
                "identity_method": "agent_feeder", "agent": {"feeder": feeder},
                "approved_label": null, "approved_locator": null});
            journal.register_source(&agents(), &source(feeder), &approved)?;
        }
        let mut authority = PolicyAuthority::new(MonotonicClock::default());
        authority
            .activate_policy(POLICY)
            .map_err(|_| Error::of("internal"))?;
        let mut runtime = CaptureRuntime::with_sink(authority, journal);
        runtime.gate_mut().verify_session();
        runtime.resume().map_err(|_| Error::of("internal"))?;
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
        let snapshot = waiting(paths, &key, wait, || {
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

    /// One item by its id, its whole text as the snippet; `not_found` when no
    /// retained item has that id.
    fn show(&self, id: &str) -> Result<Hit, Error> {
        match self.journal().item(&agents(), id)? {
            Some(record) => hit(&record, usize::MAX),
            None => Err(Error::of("not_found")),
        }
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
        let fields: Vec<_> = records.iter().filter_map(fields).collect();
        let items: Vec<_> = fields
            .iter()
            .map(|(feeder, reference, id, text)| context::Item {
                feeder: *feeder,
                reference: reference.as_deref(),
                id,
                text,
            })
            .collect();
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
        let journal = waiting(paths, &key, wait, || {
            Journal::open_read(&paths.journal, key.as_ref(), Box::new(clock.clone()))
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
        journal::backfill_installed(
            &paths.journal,
            key.as_ref(),
            &journal::model_dir(&paths.key),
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

/// Writes the key so it appears whole or not at all (FAT-1). The bytes go to a
/// temp file made `O_EXCL` 0600 (never a chmod after; umask can only narrow it) in
/// the key's folder and are fsynced; `link(2)` then publishes it under the real name,
/// failing if anything is already there, so a crash never leaves a short key and an
/// existing key is never replaced. The temp name is unlinked either way and the folder
/// fsynced. A crash between link and unlink leaves an unused 0600 temp file.
fn write_key(path: &Path, key: &[u8; 32]) -> Result<(), Error> {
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
    linked.map_err(|_| Error::of("internal"))?;
    fs::File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|_| Error::of("internal"))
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
    let recovered = waiting(paths, &key, wait, || {
        journal::recover(&paths.journal, key.as_ref())
    })?;
    let snapshot = waiting(paths, &key, wait, || {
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
    waiting(paths, key, wait, || {
        Journal::open_at(&paths.journal, key, false, Box::new(clock.clone()))
    })
}

/// Retries a busy journal with jittered backoff, 50 ms doubling to 800 ms,
/// until `wait` runs out. A newer journal also reports its format, read
/// under the writer lock.
fn waiting<T>(
    paths: &Paths,
    key: &[u8; 32],
    wait: Duration,
    mut open: impl FnMut() -> Result<T, String>,
) -> Result<T, Error> {
    let start = Instant::now();
    let mut delay = Duration::from_millis(50);
    loop {
        match open() {
            Err(code)
                if code == "journal_writer_already_open" && start.elapsed() + delay <= wait =>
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

/// A record's feeder, ref, id and text; none when its text has expired.
fn fields(record: &Record) -> Option<(Feeder, Option<String>, &str, &str)> {
    let envelope = &record.envelope;
    let feeder = serde_json::from_value(envelope["source"]["agent"]["feeder"].clone()).ok()?;
    let reference = envelope["item"]["ref"].as_str().map(str::to_owned);
    let id = envelope["observation_id"].as_str()?;
    Some((feeder, reference, id, record.text.as_ref()?.as_str()))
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
