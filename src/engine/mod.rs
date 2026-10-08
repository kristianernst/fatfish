//! The `fatfish` engine: the `agents` journal behind a fixed, code-owned
//! policy. Personal capture is unreachable from here: the workspace is a
//! constant, and a store holding any other workspace is refused.

#[cfg(test)]
mod tests;

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::json;
use zeroize::Zeroizing;

use crate::journal::{self, Forget, Journal};
use crate::policy::authority::PolicyAuthority;
use crate::policy::clock::{MonotonicClock, WallClock};
use crate::policy::ids::{Feeder, SourceId, WorkspaceId};
use crate::runtime::CaptureRuntime;
use crate::storage::StorageProbe;
use crate::storage::host::{fill_random, random_key};

const WORKSPACE: &str = "agents";
const POLICY: &str = r#"{"schema_version":1,"capture_enabled":true,"grants":[{"id":"agents-git-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"git"},"text":true},{"id":"agents-note-text","workspace_id":"agents","selector":{"kind":"agent_feeder","feeder":"note"},"text":true}]}"#;
const MAX_WAIT: Duration = Duration::from_secs(60);

/// Exit 1: an ingest line, or the whole call, is refused.
const INGEST: &str = "secret_detected text_too_large unknown_field invalid_json \
    unsupported_version unknown_feeder empty_text field_too_long field_invalid batch_too_large";
/// Exit 2: carry on without fatfish, do not retry. The journal's own
/// refusals (`journal::exit_code`) are all here, so none reads as `internal`.
const BLOCKED: &str = "not_initialized key_missing key_permissions_too_open key_invalid \
    wrong_key journal_schema_version_blocked journal_migration_failed rekey_failed \
    journal_pre_upgrade_copy_not_removed journal_upgrade_needs_space \
    sqlcipher_build_not_verified workspace_mismatch internal journal_missing";
/// Exit 3 and 64.
const OTHER: &str = "journal_writer_already_open usage budget_invalid";

/// A content-free v1 code. Anything off the lists above becomes `internal`.
#[derive(Debug, Eq, PartialEq)]
pub struct Error {
    pub code: &'static str,
    /// `Journal format N is newer than this build. Upgrade fatfish`, when that
    /// is why the journal was refused.
    pub newer_format: Option<String>,
}

impl Error {
    fn of(code: &str) -> Self {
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
        }
    }

    pub fn exit_code(&self) -> i32 {
        match self.code {
            "journal_writer_already_open" => 3,
            "usage" | "budget_invalid" => 64,
            code if codes(INGEST).any(|c| c == code) => 1,
            _ => 2,
        }
    }

    /// Only a busy journal is worth retrying.
    pub fn retryable(&self) -> bool {
        self.code == "journal_writer_already_open"
    }
}

impl From<String> for Error {
    fn from(code: String) -> Self {
        Self::of(&code)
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
    AlreadyInitialized,
}

pub enum Selector {
    Id(String),
    Feeder(Feeder),
    All,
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

pub struct Engine {
    runtime: CaptureRuntime<Journal, PolicyAuthority<MonotonicClock>>,
}

impl Engine {
    /// Creates the key and the journal when neither exists. Otherwise it only
    /// opens: a working setup is `AlreadyInitialized`, a partial or unsafe one
    /// is refused. Nothing is ever deleted, replaced or repaired.
    pub fn init(
        paths: &Paths,
        clock: Rc<dyn WallClock>,
        wait: Duration,
    ) -> Result<(Self, Init), Error> {
        let exists = |path: &Path| fs::symlink_metadata(path).is_ok();
        if exists(&paths.key) || exists(&paths.journal) {
            return Ok((Self::open(paths, clock, wait)?, Init::AlreadyInitialized));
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
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&paths.key)
            .map_err(|_| Error::of("internal"))?;
        file.write_all(key.as_ref())
            .and_then(|()| file.sync_all())
            .map_err(|_| Error::of("internal"))?;
        drop(Journal::open_at(
            &paths.journal,
            key.as_ref(),
            true,
            Box::new(clock.clone()),
        )?);
        Ok((Self::open(paths, clock, wait)?, Init::Created))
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
        for feeder in [Feeder::Git, Feeder::Note] {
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

    /// Returns how many items were forgotten. Any forget first deletes the
    /// pre-upgrade copy; if it can't, nothing is forgotten.
    pub fn forget(&mut self, selector: &Selector) -> Result<u64, Error> {
        let scope = match selector {
            Selector::Id(id) => Forget::Item {
                workspace: agents(),
                observation_id: id.clone(),
            },
            Selector::Feeder(feeder) => Forget::Source {
                workspace: agents(),
                source: source(*feeder),
            },
            Selector::All => Forget::All,
        };
        // Nothing is in flight between calls: each line commits before the next.
        Ok(self.runtime.sink_mut().forget(&scope, || Ok(()))?)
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
    };
    SourceId::parse(id).expect("fixed source")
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
    let mut key = Zeroizing::new([0u8; 32]);
    file.read_exact(key.as_mut())
        .map_err(|_| Error::of("key_invalid"))?;
    Ok(key)
}

/// Retries a busy journal with jittered backoff, 50 ms doubling to 800 ms,
/// until `wait` runs out. A newer journal also reports its format, read
/// under the writer lock.
fn open_waiting(
    paths: &Paths,
    key: &[u8; 32],
    clock: &Rc<dyn WallClock>,
    wait: Duration,
) -> Result<Journal, Error> {
    let start = Instant::now();
    let mut delay = Duration::from_millis(50);
    loop {
        match Journal::open_at(&paths.journal, key, false, Box::new(clock.clone())) {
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
