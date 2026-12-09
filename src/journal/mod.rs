//! Single-threaded encrypted journal. Stored provenance never grants capture authority.

mod compact;
mod embed_ipc;
mod evict;
#[cfg(feature = "embed-ort")]
mod gemma;
mod hybrid;
mod install;
mod intake;
mod model;
mod read;
mod schema;
#[cfg(test)]
mod tests;
mod write;

pub use embed_ipc::{
    DEFAULT_IDLE_SECS, embed_worker_ready, run_worker as run_embed_worker,
    worker_command as embed_worker_command,
};
pub(crate) use hybrid::backfill_installed_with;
pub use hybrid::{
    Encoder, MODEL_ID, QuantizedVec, backfill_installed_at, extreme_value_z_top, relative_z_cut,
};
pub use install::{
    RUNTIME_TELEMETRY_OFF, attach_installed_model, embedding_runtime, install_model,
    install_runtime, load_installed_encoder, model_dir, model_installed, runtime_dir, runtime_file,
    runtime_telemetry_off, verify_model_pins,
};
pub use model::{
    AppshotMeta, Filter, Forget, Gap, JournalSubmission, Outcome, Payload, Record, StoredImage,
};
pub use read::snippet;
pub(crate) use schema::approved_text;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::{Zeroize, Zeroizing};

use crate::clock::WallClock;
use crate::ids::{
    BootId, DeviceId, Feeder, GapReason, Modality, RetentionClass, SourceId, SubmissionId,
    WorkspaceId,
};
use crate::storage::host::random_uuid as random_id;
use crate::storage::{Cell, Connection, Param, VerifiedCipher};

pub(crate) const TEXT_ENCODING: &str = "approved-text-json";
pub(crate) const TEXT_PROJECTION: &str = "synthetic-text/1";
pub(crate) const SYNTHETIC_DEVICE: &str = "00000000-0000-4000-8000-000000000001";
pub(crate) const SYNTHETIC_BOOT: &str = "00000000-0000-4000-8000-000000000003";

const STORE_QUOTA: u64 = 8 * 1024 * 1024 * 1024;
const FREE_RESERVE: u64 = 2 * 1024 * 1024 * 1024;
/// How long text and its observation stay: from the capture time, `expires_at_utc`.
pub const TEXT_RETENTION_DAYS: i64 = 30;
/// How long image payloads stay: from the capture time, `expires_at_utc`.
pub const IMAGE_RETENTION_DAYS: i64 = 7;
const WAL_CEILING: u64 = 64 * 1024 * 1024;
const DIGEST_SCHEME_VERSION: i64 = 1;
const MAX_PENDING_GAPS: usize = 32;
const GAP_FLUSH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

fn wal_ceiling() -> u64 {
    #[cfg(test)]
    {
        tests::wal_byte_cap()
    }
    #[cfg(not(test))]
    {
        WAL_CEILING
    }
}

const SCHEMA: &str = include_str!("schema.sql");

pub struct Journal {
    db: Connection,
    directory: PathBuf,
    _lock: Option<WriterLock>,
    digest_key: Zeroizing<[u8; 32]>,
    submission_key: Zeroizing<[u8; 32]>,
    owner_principal_id: String,
    pending_gaps: Vec<(DeviceId, GapReason, String)>,
    next_gap_flush: Instant,
    maintenance_failed: bool,
    write_failed: u64,
    clock: Option<Box<dyn WallClock>>,
    /// Inside `begin_batch`..`commit_batch`: items commit as savepoints.
    batch: bool,
    /// Whether the current open batch committed at least one image payload.
    batch_stored_image: bool,
    /// Last SQLite/journal cause for a per-item storage failure (content-free).
    last_storage_error: Option<String>,
    #[cfg(test)]
    fault: Option<Fault>,
    /// Test hook: a bare ROLLBACK at the nth hit of this fault point.
    #[cfg(test)]
    rollback: Option<(&'static str, u32)>,
    /// Test hook: fail `read_source_consent` on the Nth call (1-based), then clear.
    #[cfg(test)]
    consent_read_fault_in: std::cell::Cell<u32>,
    embed: RefCell<hybrid::Embed>,
    /// Optional `<cache>/views` folder whose materialized view files are unlinked on
    /// `forget`, `expire`, and image-ring eviction.
    views_dir: Option<PathBuf>,
    /// Rolling cap on unpinned live image payload bytes (512 MiB default, configurable in tests).
    image_ring_cap: u64,
}

impl Journal {
    /// Stamps, reads and expiry follow `clock` instead of the system time.
    #[cfg(test)]
    pub(crate) fn open_at(
        directory: &Path,
        key: &[u8],
        create: bool,
        clock: Box<dyn WallClock>,
    ) -> Result<Self, String> {
        Self::open_at_with_views(directory, key, create, clock, None)
    }

    /// Opens or creates a writer journal, wiring `<cache>/views` so `expire`, `forget`, and ring
    /// eviction atomically unlink materialized view files.
    pub fn open_at_with_views(
        directory: &Path,
        key: &[u8],
        create: bool,
        clock: Box<dyn WallClock>,
        views_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        let cipher = VerifiedCipher::linked()?;
        Self::open_clocked(&cipher, directory, key, create, Some(clock), views_dir)
    }

    pub(crate) fn open_clocked(
        cipher: &VerifiedCipher,
        directory: &Path,
        key: &[u8],
        create: bool,
        clock: Option<Box<dyn WallClock>>,
        views_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        if key.len() != 32 || !directory.is_absolute() {
            return Err("journal_key_or_path_invalid".into());
        }
        if create {
            DirBuilder::new()
                .mode(0o700)
                .create(directory)
                .map_err(|_| "journal_directory_must_be_new")?;
        } else if !fs::symlink_metadata(directory).is_ok_and(|m| m.is_dir()) {
            return Err("journal_missing_no_reset".into());
        }
        let directory = fs::canonicalize(directory).map_err(|_| "journal_directory_unavailable")?;
        let path = directory.join("journal.db");
        if create {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .map_err(|_| "journal_file_reservation_failed")?;
        } else {
            refuse_missing_or_empty_journal(&path)?;
        }
        let lock = WriterLock::take(&directory, create)?;
        #[cfg(test)]
        tests::inherit_writer_lock(&lock.0);
        if !create {
            refuse_plaintext_journal(&path)?;
        }
        let now = clock
            .as_ref()
            .map_or_else(now_utc, |c| wall_utc(c.wall_ns()));
        let db = cipher.open(&path, key, false)?;
        let owner_principal_id = if create {
            let owner = random_id()?;
            transaction(&db, || {
                execute_script(&db, SCHEMA)?;
                db.execute(
                    "INSERT INTO schema_meta VALUES('owner_principal_id', ?1)",
                    &[Param::Text(&owner)],
                )
            })?;
            owner
        } else {
            let version = db.scalar(
                "SELECT value FROM schema_meta WHERE key='schema_version'",
                &[],
            )?;
            if !supported_format(&version) {
                return Err("journal_schema_version_blocked".into());
            }
            db.query(
                "SELECT cleanup_pending FROM journal_maintenance WHERE singleton=1",
                &[],
            )?;
            match db.scalar(
                "SELECT value FROM schema_meta WHERE key='owner_principal_id'",
                &[],
            )? {
                Cell::Text(value) if (8..=128).contains(&value.len()) => value,
                _ => return Err("journal_schema_version_blocked".into()),
            }
        };
        verify_control_state(&db)?;
        if !create {
            ensure_secondary_indexes(&db);
        }
        let mut journal = Self::assemble(
            db,
            directory,
            Some(lock),
            key,
            owner_principal_id,
            clock,
            views_dir,
        );
        if journal.expire_if_due(&now).is_err() {
            // Authentication/version checks already succeeded. Keep recovery and
            // deletion available even when storage cannot complete maintenance.
            journal.write_failed += 1;
        }
        Ok(journal)
    }

    /// For the read commands: the store as `forget --dry-run` reads it, under a shared lock on
    /// `writer.lock` and through a read-only connection, so nothing is registered, checkpointed,
    /// or recovered. Rows due to expire still go first (privacy before a byte-identical store):
    /// expiry alone tries a brief exclusive upgrade (skipped if another reader holds the shared
    /// lock), then downgrades back to shared; if expiry cannot run the reads leave due rows out
    /// themselves. WAL frames without their index are refused (`journal_snapshot_unavailable`);
    /// `recover` (`fatfish init`) fixes that.
    pub fn open_read_with_views(
        directory: &Path,
        key: &[u8],
        clock: Box<dyn WallClock>,
        views_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        let cipher = VerifiedCipher::linked()?;
        let Snapshot {
            mut db,
            directory,
            clock,
            _lock,
        } = Snapshot::open_with(&cipher, directory, key, clock)?;
        let now = canonical(&wall_utc(clock.wall_ns()))?;
        let due = if evict::expiry_sweep_due(&db, &now)? {
            evict::expired(&db, &now)?
        } else {
            (false, false)
        };
        if due != (false, false) {
            // Drop the snapshot before touching locks: LOCK_SH <-> LOCK_EX conversions are not
            // atomic on Linux/BSD and may transiently release the lock.
            drop(db);
            let path = directory.join("journal.db");
            if _lock.try_exclusive() {
                // Re-verify store invariants under LOCK_EX before opening a writer connection.
                drop(open_verified_snapshot(&cipher, &path, key, false)?);
                let _ = cipher.open(&path, key, false).and_then(|writer| {
                    evict::expire_due_chunk(
                        &writer,
                        views_dir.as_deref(),
                        &now,
                        evict::EXPIRE_CHUNK_LIMIT,
                    )?;
                    if fs::metadata(directory.join("journal.db-wal"))
                        .map(|m| m.len())
                        .unwrap_or(0)
                        >= wal_ceiling() / 2
                    {
                        let _ = writer.query("PRAGMA wal_checkpoint(TRUNCATE)", &[]);
                    }
                    Ok(())
                });
            }
            // Always hold LOCK_SH (never LOCK_EX) for the Reader's lifetime: downgrades after
            // an exclusive expiry, and re-acquires LOCK_SH if a failed upgrade dropped it.
            _lock.relock_shared()?;
            db = open_verified_snapshot(&cipher, &path, key, true)?;
        }
        let owner = text(&db.scalar(
            "SELECT value FROM schema_meta WHERE key='owner_principal_id'",
            &[],
        )?)?
        .to_owned();
        Ok(Self::assemble(
            db,
            directory,
            Some(_lock),
            key,
            owner,
            Some(clock),
            views_dir,
        ))
    }

    /// Opens a long-lived read-only WAL `Journal` for `fatfish rpc` without keeping `writer.lock`
    /// inside `Journal`. Returns `(journal, shared_lock_guard, data_version, schema_version)` so
    /// the caller drops the shared lock as soon as the initial read finishes and never holds
    /// `writer.lock` across idle waits.
    pub(crate) fn open_persistent_read_with_views(
        directory: &Path,
        key: &[u8],
        clock: Box<dyn WallClock>,
        views_dir: Option<PathBuf>,
    ) -> Result<(Self, SharedLockGuard, i64, i64), String> {
        if key.len() != 32 || !directory.is_absolute() {
            return Err("journal_key_or_path_invalid".into());
        }
        if !fs::symlink_metadata(directory).is_ok_and(|m| m.is_dir()) {
            return Err("journal_missing_no_reset".into());
        }
        let directory = fs::canonicalize(directory).map_err(|_| "journal_directory_unavailable")?;
        let path = directory.join("journal.db");
        refuse_missing_or_empty_journal(&path)?;
        let lock = WriterLock::take_shared(&directory)?;
        refuse_plaintext_journal(&path)?;
        check_wal_for_persistent_read(&directory)?;
        let cipher = VerifiedCipher::linked()?;
        let mut db =
            cipher.open_readonly_with_init(&path, key, &read::typo::init_fts5vocab_if_present)?;
        if !supported_format(&db.scalar(
            "SELECT value FROM schema_meta WHERE key='schema_version'",
            &[],
        )?) {
            return Err("journal_schema_version_blocked".into());
        }
        let now = canonical(&wall_utc(clock.wall_ns()))?;
        let due = if evict::expiry_sweep_due(&db, &now)? {
            evict::expired(&db, &now)?
        } else {
            (false, false)
        };
        if due != (false, false) {
            // Drop the connection before touching locks: LOCK_SH <-> LOCK_EX conversions are not
            // atomic on Linux/BSD and may transiently release the lock.
            drop(db);
            if lock.try_exclusive() {
                drop(open_verified_snapshot(&cipher, &path, key, false)?);
                let _ = cipher.open(&path, key, false).and_then(|writer| {
                    evict::expire_due_chunk(
                        &writer,
                        views_dir.as_deref(),
                        &now,
                        evict::EXPIRE_CHUNK_LIMIT,
                    )?;
                    if fs::metadata(directory.join("journal.db-wal"))
                        .map(|m| m.len())
                        .unwrap_or(0)
                        >= wal_ceiling() / 2
                    {
                        let _ = writer.query("PRAGMA wal_checkpoint(TRUNCATE)", &[]);
                    }
                    Ok(())
                });
            }
            lock.relock_shared()?;
            check_wal_for_persistent_read(&directory)?;
            db = cipher.open_readonly_with_init(
                &path,
                key,
                &read::typo::init_fts5vocab_if_present,
            )?;
            if !supported_format(&db.scalar(
                "SELECT value FROM schema_meta WHERE key='schema_version'",
                &[],
            )?) {
                return Err("journal_schema_version_blocked".into());
            }
        }
        let owner = text(&db.scalar(
            "SELECT value FROM schema_meta WHERE key='owner_principal_id'",
            &[],
        )?)?
        .to_owned();
        let (data_version, schema_version) = db_versions(&db)?;
        let journal = Self::assemble(db, directory, None, key, owner, Some(clock), views_dir);
        Ok((journal, SharedLockGuard(lock), data_version, schema_version))
    }

    /// Acquires a scoped shared lock on `writer.lock` for one read on a persistent `Journal`.
    pub(crate) fn lock_shared(&self) -> Result<SharedLockGuard, String> {
        WriterLock::take_shared(&self.directory).map(SharedLockGuard)
    }

    /// Checks `PRAGMA data_version` (and WAL file hygiene) on a persistent `Journal` to detect
    /// external writes. Returns `Ok(true)` when external changes occurred (invalidating the
    /// in-memory vector cache and, if `PRAGMA schema_version` changed, the statement cache).
    pub(crate) fn sync_external_changes(
        &self,
        last_data_version: &mut i64,
        last_schema_version: &mut i64,
    ) -> Result<bool, String> {
        check_wal_for_persistent_read(&self.directory)?;
        let dv = integer(self.db.scalar("PRAGMA data_version", &[])?)?;
        if dv == *last_data_version {
            return Ok(false);
        }
        *last_data_version = dv;
        let sv = integer(self.db.scalar("PRAGMA schema_version", &[])?)?;
        if sv != *last_schema_version {
            *last_schema_version = sv;
            self.db.clear_statement_cache();
        }
        if !supported_format(&self.db.scalar(
            "SELECT value FROM schema_meta WHERE key='schema_version'",
            &[],
        )?) {
            return Err("journal_schema_version_blocked".into());
        }
        self.invalidate_vectors();
        Ok(true)
    }

    pub(crate) fn has_encoder(&self) -> bool {
        self.embed.borrow().encoder.is_some()
    }

    /// Temporarily releases `writer.lock` while an encoder runs during `backfill_batches`,
    /// keeping SQLCipher and its page/statement caches warm without blocking writers.
    #[cfg(any(feature = "embed-ort", test))]
    pub(super) fn release_writer_lock(&mut self) {
        debug_assert!(
            self.db.is_autocommit(),
            "cannot release writer.lock inside an open transaction"
        );
        self._lock = None;
    }

    /// Re-acquires the exclusive `writer.lock` with jittered backoff up to `wait`.
    #[cfg(any(feature = "embed-ort", test))]
    pub(super) fn acquire_writer_lock_waiting(
        &mut self,
        wait: std::time::Duration,
    ) -> Result<(), String> {
        if self._lock.is_some() {
            return Ok(());
        }
        let start = Instant::now();
        let mut delay = std::time::Duration::from_millis(5);
        loop {
            match WriterLock::take(&self.directory, false) {
                Ok(lock) => {
                    self._lock = Some(lock);
                    return Ok(());
                }
                Err(code)
                    if code == "journal_writer_already_open" && start.elapsed() + delay <= wait =>
                {
                    let mut jitter = [0u8];
                    let _ = crate::storage::host::fill_random(&mut jitter);
                    std::thread::sleep(delay + delay * u32::from(jitter[0]) / 512);
                    delay = (delay * 2).min(std::time::Duration::from_millis(50));
                }
                Err(code) => return Err(code),
            }
        }
    }

    /// Captures `(dev, ino, data_version, schema_version)` of `journal.db` so a single-open
    /// backfill can detect external writes or file replacement across unlocked intervals.
    #[cfg(any(feature = "embed-ort", test))]
    pub(super) fn db_state_stamp(&self) -> Result<(u64, u64, i64, i64), String> {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::symlink_metadata(self.directory.join("journal.db"))
            .map_err(|_| "journal_missing_no_reset")?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err("journal_missing_no_reset".into());
        }
        let (dv, sv) = db_versions(&self.db)?;
        Ok((meta.dev(), meta.ino(), dv, sv))
    }

    /// Re-synchronizes a writer `Journal` after re-acquiring `writer.lock`. Returns `Ok(false)`
    /// if `journal.db` was replaced (new inode/dev) so the caller can drop and reopen cleanly.
    #[cfg(any(feature = "embed-ort", test))]
    pub(super) fn sync_writer_after_unlock(
        &self,
        expected_dev: u64,
        expected_ino: u64,
        last_data_version: &mut i64,
        last_schema_version: &mut i64,
    ) -> Result<bool, String> {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::symlink_metadata(self.directory.join("journal.db"))
            .map_err(|_| "journal_missing_no_reset")?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err("journal_missing_no_reset".into());
        }
        if meta.dev() != expected_dev || meta.ino() != expected_ino {
            return Ok(false);
        }
        let wal = self.directory.join("journal.db-wal");
        match fs::symlink_metadata(&wal) {
            Ok(wal_meta) if !wal_meta.is_file() => {
                return Err("journal_file_unavailable_no_reset".into());
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("journal_file_unavailable_no_reset".into()),
        }
        let dv = integer(self.db.scalar("PRAGMA data_version", &[])?)?;
        if dv != *last_data_version {
            *last_data_version = dv;
            let sv = integer(self.db.scalar("PRAGMA schema_version", &[])?)?;
            if sv != *last_schema_version {
                *last_schema_version = sv;
                self.db.clear_statement_cache();
            }
            if !supported_format(&self.db.scalar(
                "SELECT value FROM schema_meta WHERE key='schema_version'",
                &[],
            )?) {
                return Err("journal_schema_version_blocked".into());
            }
            verify_control_state(&self.db)?;
            self.invalidate_vectors();
        }
        Ok(true)
    }

    fn assemble(
        db: Connection,
        directory: PathBuf,
        lock: Option<WriterLock>,
        key: &[u8],
        owner_principal_id: String,
        clock: Option<Box<dyn WallClock>>,
        views_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            db,
            directory,
            _lock: lock,
            digest_key: derive_key(key, b"fatfish/journal/payload-digest/v1"),
            submission_key: derive_key(key, b"fatfish/agents/submission/v1"),
            owner_principal_id,
            pending_gaps: Vec::new(),
            next_gap_flush: Instant::now(),
            maintenance_failed: false,
            write_failed: 0,
            clock,
            batch: false,
            batch_stored_image: false,
            last_storage_error: None,
            #[cfg(test)]
            fault: None,
            #[cfg(test)]
            rollback: None,
            #[cfg(test)]
            consent_read_fault_in: std::cell::Cell::new(0),
            embed: RefCell::new(hybrid::Embed::default()),
            views_dir,
            image_ring_cap: crate::appshot::DEFAULT_IMAGE_RING_BYTES,
        }
    }

    pub fn set_image_ring_cap(&mut self, cap_bytes: u64) {
        self.image_ring_cap = cap_bytes;
    }

    pub(crate) fn directory(&self) -> &Path {
        &self.directory
    }

    pub(crate) fn db(&self) -> &Connection {
        &self.db
    }

    pub fn wall_now_ns(&self) -> u64 {
        self.clock
            .as_ref()
            .map_or_else(wall_now_ns, |c| c.wall_ns())
    }

    #[cfg(test)]
    pub(crate) fn write_failed_count(&self) -> u64 {
        self.write_failed
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn agent_text_submission(
        &self,
        workspace: &WorkspaceId,
        source: &SourceId,
        feeder: Feeder,
        id: SubmissionId,
        text: &str,
        item: &crate::engine::Item,
        wall_start_ns: u64,
        wall_end_ns: u64,
        mono_start: u64,
        mono_end: u64,
    ) -> Result<JournalSubmission, &'static str> {
        let wall_start = wall_utc(wall_start_ns);
        let wall_end = wall_utc(wall_end_ns);
        let bytes = approved_text(text);
        let metadata = schema::agent_text_metadata(
            workspace,
            source,
            feeder,
            &id,
            &bytes,
            item,
            &wall_start,
            &wall_end,
            mono_start,
            mono_end,
        )?;
        let payload = self.prepare_payload(
            workspace,
            Modality::Text,
            TEXT_ENCODING,
            TEXT_PROJECTION,
            bytes,
        );
        Ok(JournalSubmission {
            id,
            workspace: workspace.clone(),
            source: source.clone(),
            device: DeviceId::parse(SYNTHETIC_DEVICE).expect("fixed device"),
            boot: BootId::parse(SYNTHETIC_BOOT).expect("fixed boot"),
            wall_start_utc: wall_start,
            wall_end_utc: wall_end,
            monotonic_start_ns: mono_start,
            monotonic_end_ns: mono_end,
            retention: RetentionClass::Text,
            metadata,
            payloads: vec![payload],
            appshot_meta: None,
        })
    }

    fn now(&self) -> String {
        self.clock
            .as_ref()
            .map_or_else(now_utc, |c| wall_utc(c.wall_ns()))
    }

    /// Trusted enrollment/control input, never called by a submission or a reader.
    pub fn register_source(
        &mut self,
        workspace: &WorkspaceId,
        source: &SourceId,
        approved_source: &Value,
    ) -> Result<(), String> {
        if approved_source["source_id"] != source.as_str() {
            return Err("source_registration_mismatch".into());
        }
        let kind = approved_source["kind"]
            .as_str()
            .ok_or("source_kind_missing")?;
        let encoded = Zeroizing::new(
            serde_json::to_string(approved_source).map_err(|_| "source_registration_invalid")?,
        );
        transaction(&self.db, || {
            self.db.execute(
                "INSERT INTO workspaces VALUES(?1,?1,?2) ON CONFLICT DO NOTHING",
                &[
                    Param::Text(workspace.as_str()),
                    Param::Text(&self.owner_principal_id),
                ],
            )?;
            self.db.execute("INSERT INTO sources VALUES(?1,?2,?3,?4) ON CONFLICT(source_id) DO UPDATE SET approved_identity_json=excluded.approved_identity_json WHERE sources.workspace_id=excluded.workspace_id AND sources.kind=excluded.kind",
                &[Param::Text(source.as_str()), Param::Text(workspace.as_str()), Param::Text(kind), Param::Text(&encoded)])?;
            self.check_scope(workspace, source, approved_source)?
                .then_some(())
                .ok_or_else(|| "journal_scope_mismatch".into())
        })
    }

    /// One coverage gap at the journal clock: the feeder failed, so nothing was stored.
    pub(crate) fn record_feeder_gap(&mut self, feeder: Feeder) -> Result<(), String> {
        let now = canonical(&self.now())?;
        let id = random_id()?;
        let insert = || {
            self.db.execute(
                "INSERT INTO coverage_gaps VALUES(?1,?2,?3,?3,'adapter_unavailable','all',?4)",
                &[
                    Param::Text(&id),
                    Param::Text(SYNTHETIC_DEVICE),
                    Param::Text(&now),
                    Param::Text(feeder.id()),
                ],
            )
        };
        // The engine only writes gaps inside a batch; this keeps a direct call outside one
        // atomic on its own rather than leaving the INSERT in autocommit.
        if !self.batch {
            return transaction(&self.db, insert);
        }
        // In a batch the gap is one savepoint inside its transaction, durable only at its
        // COMMIT; outside an open transaction a savepoint would commit by itself.
        if !self.batch_open() {
            return Err("internal".into());
        }
        self.db.execute("SAVEPOINT gap", &[])?;
        match insert().and_then(|()| self.db.execute("RELEASE gap", &[])) {
            Ok(()) => Ok(()),
            Err(error) => {
                let _ = self.db.execute("ROLLBACK TO gap", &[]);
                let _ = self.db.execute("RELEASE gap", &[]);
                Err(error)
            }
        }
    }

    /// One test coverage gap: `Some` stores that feeder, `None` stores NULL. The writer stores `git` or `note` on a feeder failure and NULL on other gaps.
    #[cfg(test)]
    pub(crate) fn insert_gap(&self, gap_id: &str, at: &str, reason: &str, feeder: Option<&str>) {
        let sql = match feeder {
            Some(_) => "INSERT INTO coverage_gaps VALUES(?1,'test',?2,?2,?3,'all',?4)",
            None => "INSERT INTO coverage_gaps VALUES(?1,'test',?2,?2,?3,'all',NULL)",
        };
        let at = canonical(at).unwrap();
        let mut params = vec![Param::Text(gap_id), Param::Text(&at), Param::Text(reason)];
        params.extend(feeder.map(Param::Text));
        self.db.execute(sql, &params).unwrap();
    }

    #[cfg(test)]
    pub(crate) fn inject_storage_fault(&mut self, point: &'static str) {
        self.fault = Some(Fault {
            point,
            crash: false,
        });
    }

    #[cfg(test)]
    pub(crate) fn inject_sqlite_rollback(&mut self, point: &'static str, hit: u32) {
        self.rollback = Some((point, hit));
    }

    /// Content-free cause of the last per-item storage failure, if any.
    pub(crate) fn take_last_storage_error(&mut self) -> Option<String> {
        self.last_storage_error.take()
    }

    /// Test hook: `read_source_consent` fails on the Nth call (1-based), then clears.
    #[cfg(test)]
    pub(crate) fn inject_consent_read_fault_on(&self, nth: u32) {
        self.consent_read_fault_in.set(nth);
    }

    /// Consent JSON, or none if no source was ever set. Open does not write this row.
    pub(crate) fn read_source_consent(&self) -> Result<Option<String>, String> {
        #[cfg(test)]
        {
            let left = self.consent_read_fault_in.get();
            if left > 0 {
                self.consent_read_fault_in.set(left - 1);
                if left == 1 {
                    return Err("injected_consent_read_fault".into());
                }
            }
        }
        match self.db.scalar(
            "SELECT value FROM schema_meta WHERE key='source_consent'",
            &[],
        )? {
            Cell::Text(json) => Ok(Some(json)),
            Cell::Null => Ok(None),
            _ => Err("journal_column_type".into()),
        }
    }

    pub(crate) fn store_source_consent(&mut self, json: &str) -> Result<(), String> {
        transaction(&self.db, || {
            self.db.execute(
                "INSERT INTO schema_meta VALUES('source_consent', ?1) \
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                &[Param::Text(json)],
            )?;
            evict::bump_feed_epoch(&self.db)?;
            Ok(())
        })
    }

    /// Returns `(owner_principal_id, next_device_sequence, feed_epoch)` for feeder
    /// stat-cache invalidation (`feed-stat.v1`). Reads `next_device_sequence` and
    /// `feed_epoch` from SQLite on demand so persistent readers see external updates.
    pub fn sync_token(&self) -> Result<(String, i64, u64), String> {
        let next_device_sequence = integer(self.db.scalar(
            "SELECT next_device_sequence FROM control_state WHERE singleton=1",
            &[],
        )?)?;
        let feed_epoch = evict::read_feed_epoch(&self.db)?;
        Ok((
            self.owner_principal_id.clone(),
            next_device_sequence,
            feed_epoch,
        ))
    }

    /// Registered sources for `workspace`: `source_id -> (kind, approved_identity_json)`.
    pub(crate) fn registered_sources(
        &self,
        workspace: &WorkspaceId,
    ) -> Result<BTreeMap<String, (String, String)>, String> {
        let rows = Zeroizing::new(self.db.query(
            "SELECT source_id, kind, approved_identity_json FROM sources WHERE workspace_id=?1",
            &[Param::Text(workspace.as_str())],
        )?);
        let mut out = BTreeMap::new();
        for row in rows.iter() {
            out.insert(
                text(&row[0])?.to_owned(),
                (text(&row[1])?.to_owned(), text(&row[2])?.to_owned()),
            );
        }
        Ok(out)
    }

    /// Validates and synchronously commits one submission in a single transaction
    /// (or savepoint inside an open batch). Under storage quota pressure on a paired
    /// `[text, image]` submission, optional image evidence is suppressed so text still
    /// commits.
    pub fn store(&mut self, submission: JournalSubmission) -> Outcome {
        self.store_inner(submission, true)
    }

    /// Like [`Self::store`], but refuses to fall back to text-only if a paired
    /// submission's image fails validation or exceeds storage quota.
    pub(crate) fn store_without_image_fallback(
        &mut self,
        submission: JournalSubmission,
    ) -> Outcome {
        self.store_inner(submission, false)
    }

    fn store_inner(
        &mut self,
        mut submission: JournalSubmission,
        allow_image_suppression: bool,
    ) -> Outcome {
        self.flush_gaps();
        let had_image = submission
            .payloads
            .iter()
            .any(|p| p.modality == Modality::Image);
        if let Err(reason) = self.validate_submission(&mut submission) {
            if reason == GapReason::StorageBlocked {
                self.write_failed += 1;
                return Outcome::WriteFailed;
            }
            // Rejected metadata is never used as the content of a gap.
            self.record_gap(&submission, reason);
            return Outcome::Rejected(reason);
        }
        if !allow_image_suppression
            && had_image
            && !submission
                .payloads
                .iter()
                .any(|p| p.modality == Modality::Image)
        {
            return Outcome::Rejected(GapReason::SizeLimit);
        }
        match self.existing(&submission) {
            Ok(Some(id)) => return Outcome::Superseded { observation_id: id },
            Err(_) => {
                self.write_failed += 1;
                return Outcome::WriteFailed;
            }
            Ok(None) => {}
        }
        if submission.payloads.len() == 2 {
            let image_fits = match self.payload_budget_after_cleanup(&submission) {
                Ok(fits) => fits,
                Err(_) => {
                    self.write_failed += 1;
                    return Outcome::WriteFailed;
                }
            };
            if !image_fits {
                if !allow_image_suppression {
                    return Outcome::Rejected(GapReason::StorageBlocked);
                }
                submission
                    .payloads
                    .retain(|payload| payload.modality == Modality::Text);
                let reps = submission.metadata["representations"]
                    .as_array_mut()
                    .expect("validated representations");
                for rep in reps.iter_mut().filter(|rep| rep["kind"] == "image") {
                    model::erase_json(rep);
                }
                reps.retain(|rep| rep["kind"] == "text");
                submission.metadata["modality_status"]["image"] = json!("suppressed");
                submission.metadata["temporal_relation"] = json!("single_modality");
                submission.metadata["capture_group_id"] = Value::Null;
                submission.appshot_meta = None;
            }
        }
        if self.maintenance_failed {
            self.write_failed += 1;
            return Outcome::WriteFailed;
        }
        let outcome = match self.commit_transaction(&submission) {
            Ok(outcome) => outcome,
            Err(CommitError::Storage) => {
                self.write_failed += 1;
                self.record_gap(&submission, GapReason::StorageBlocked);
                Outcome::WriteFailed
            }
            Err(CommitError::StorageCause(cause)) => {
                self.write_failed += 1;
                self.last_storage_error = Some(cause);
                self.record_gap(&submission, GapReason::StorageBlocked);
                Outcome::WriteFailed
            }
        };
        let has_image = submission
            .payloads
            .iter()
            .any(|p| p.modality == Modality::Image);
        // `submission` owns zeroizing buffers, including failed/dropped modalities.
        drop(submission);
        if matches!(outcome, Outcome::Committed { .. }) && has_image {
            if self.batch {
                self.batch_stored_image = true;
            } else {
                let _ = self.evict_image_ring(self.image_ring_cap);
            }
        }
        outcome
    }
}

/// Held `writer.lock` flock (exclusive for writers, shared for readers). Close alone would not
/// release it while a child forked meanwhile still holds the inherited fd (until its exec), so a
/// prompt reopen after a failed open or drop would see `journal_writer_already_open`.
struct WriterLock(File);

/// Scoped shared `writer.lock` guard held only for the duration of one persistent-reader call.
pub(crate) struct SharedLockGuard(#[allow(dead_code)] WriterLock);

fn db_versions(db: &Connection) -> Result<(i64, i64), String> {
    let data_version = integer(db.scalar("PRAGMA data_version", &[])?)?;
    let schema_version = integer(db.scalar("PRAGMA schema_version", &[])?)?;
    Ok((data_version, schema_version))
}

/// Fail closed on symlinked/non-regular WAL or unrecovered WAL frames without a `-shm` index.
fn check_wal_for_persistent_read(directory: &Path) -> Result<(), String> {
    let wal = directory.join("journal.db-wal");
    match fs::symlink_metadata(&wal) {
        Ok(meta) if !meta.is_file() => return Err("journal_snapshot_unavailable".into()),
        Ok(meta) if meta.len() > 0 => {
            let shm = directory.join("journal.db-shm");
            if !fs::symlink_metadata(&shm).is_ok_and(|m| m.is_file()) {
                return Err("journal_snapshot_unavailable".into());
            }
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("journal_snapshot_unavailable".into()),
    }
    Ok(())
}

impl WriterLock {
    fn take(directory: &Path, create: bool) -> Result<Self, String> {
        Self::open(directory, create, libc::LOCK_EX | libc::LOCK_NB)
    }

    fn take_shared(directory: &Path) -> Result<Self, String> {
        Self::open(directory, false, libc::LOCK_SH | libc::LOCK_NB)
    }

    fn open(directory: &Path, create: bool, op: libc::c_int) -> Result<Self, String> {
        // flock needs no write access, so a read-only journal directory can still be read.
        let lock = OpenOptions::new()
            .read(true)
            .write(create)
            .create_new(create)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(directory.join("writer.lock"))
            .map_err(|_| "journal_file_unavailable_no_reset")?;
        // SAFETY: the file descriptor stays open for as long as this guard lives.
        if unsafe { libc::flock(lock.as_raw_fd(), op) } != 0 {
            return Err("journal_writer_already_open".into());
        }
        Ok(Self(lock))
    }

    fn try_exclusive(&self) -> bool {
        // SAFETY: this fd stays open for as long as this guard lives.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
    }

    fn relock_shared(&self) -> Result<(), String> {
        // SAFETY: this fd stays open for as long as this guard lives.
        if unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } != 0 {
            return Err("journal_writer_already_open".into());
        }
        Ok(())
    }
}

impl Drop for WriterLock {
    fn drop(&mut self) {
        // SAFETY: this fd holds the flock until this guard drops.
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

#[cfg(test)]
#[derive(Clone, Copy)]
struct Fault {
    point: &'static str,
    crash: bool,
}

#[cfg(test)]
fn kill_test_process() -> ! {
    // SAFETY: this test-only fault kills its own subprocess; SIGKILL creates no core dump.
    if unsafe { libc::kill(libc::getpid(), libc::SIGKILL) } != 0 {
        std::process::exit(74);
    }
    // SIGKILL may be delivered after kill() returns (macOS); never fall through.
    loop {
        // SAFETY: pause() only blocks this thread until the pending SIGKILL lands.
        unsafe { libc::pause() };
    }
}

#[cfg(test)]
thread_local! {
    /// When set, `format_read_only` pretends `open_snapshot` failed with this reason so tests
    /// can pin fail-closed behaviour on non-`journal_snapshot_unavailable` errors.
    static SNAPSHOT_PROBE_ERROR: std::cell::Cell<Option<&'static str>> =
        const { std::cell::Cell::new(None) };
}

/// Test-only: force the newer-format probe to see a snapshot error other than
/// `journal_snapshot_unavailable`. Pass `None` to clear. Returns the previous reason.
#[cfg(test)]
pub(crate) fn force_snapshot_probe_error(reason: Option<&'static str>) -> Option<&'static str> {
    SNAPSHOT_PROBE_ERROR.replace(reason)
}

enum CommitError {
    /// Structural failure with no SQLite/journal string (validation, missing fields).
    Storage,
    /// A journal/SQLite string cause; kept for ingest diagnostics.
    StorageCause(String),
}
impl From<String> for CommitError {
    fn from(cause: String) -> Self {
        Self::StorageCause(cause)
    }
}

/// Stat only. Opening the DB file would drop a live writer's POSIX locks.
fn refuse_missing_or_empty_journal(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|_| "journal_missing_no_reset")?;
    if !meta.is_file() || meta.len() == 0 {
        return Err("journal_missing_no_reset".into());
    }
    Ok(())
}

/// Call only when no live writer holds this store, or after taking `writer.lock`.
fn refuse_plaintext_journal(path: &Path) -> Result<(), String> {
    let mut header = [0u8; 16];
    let read = File::open(path)
        .and_then(|mut file| file.read(&mut header))
        .map_err(|_| "journal_file_unavailable_no_reset")?;
    if header[..read].starts_with(b"SQLite format 3") {
        return Err("journal_plaintext_refused".into());
    }
    Ok(())
}

/// One HMAC subkey per purpose, so no keyed value can stand in for another.
fn derive_key(key: &[u8], purpose: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(purpose);
    Zeroizing::new(mac.finalize().into_bytes().into())
}

fn transaction<T>(db: &Connection, body: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    db.execute("BEGIN IMMEDIATE", &[])?;
    match body().and_then(|result| {
        db.execute("COMMIT", &[])?;
        Ok(result)
    }) {
        Ok(result) => Ok(result),
        Err(error) => {
            let _ = db.execute("ROLLBACK", &[]);
            Err(error)
        }
    }
}

const CURRENT_FORMAT: &str = "6";

fn supported_format(version: &Cell) -> bool {
    *version == Cell::Text(CURRENT_FORMAT.into())
}

/// Exit code for the journal refusals the CLI allowlists, so neither
/// ever reports as `internal`.
pub fn exit_code(code: &str) -> Option<i32> {
    matches!(
        code,
        "journal_schema_version_blocked" | "journal_snapshot_unavailable"
    )
    .then_some(2)
}

/// The journal format this build writes, as `version` reports it.
pub fn journal_format() -> u32 {
    CURRENT_FORMAT.parse().expect("numeric format")
}

/// The TTY line for `journal_schema_version_blocked` when the stored format is
/// newer than this build; the CLI prints JSON when piped.
pub fn newer_format_line(stored: &str) -> Option<String> {
    let (Ok(n), Ok(current)) = (stored.parse::<u32>(), CURRENT_FORMAT.parse::<u32>()) else {
        return None;
    };
    (n > current && n.to_string() == stored)
        .then(|| format!("Journal format {n} is newer than this build. Upgrade fatfish"))
}

/// The stored format, read without modifying the store. Takes a shared lock first.
pub fn stored_format(directory: &Path, key: &[u8]) -> Result<String, String> {
    let _lock = WriterLock::take_shared(directory)?;
    stored_format_with(&VerifiedCipher::linked()?, directory, key)
}

fn stored_format_with(
    cipher: &VerifiedCipher,
    directory: &Path,
    key: &[u8],
) -> Result<String, String> {
    let path = directory.join("journal.db");
    refuse_missing_or_empty_journal(&path)?;
    match format_read_only(cipher, &path, key)? {
        Cell::Text(version) => Ok(version),
        _ => Err("journal_schema_version_blocked".into()),
    }
}

/// The stored format, with nothing written beside the store (`journal.db`, `-wal` and `-shm`
/// stay byte-identical): through the dry run's snapshot, the WAL included, or with frames but
/// no `-shm`, which that refuses, from the main file. Call under a shared or exclusive
/// `writer.lock`.
fn format_read_only(cipher: &VerifiedCipher, path: &Path, key: &[u8]) -> Result<Cell, String> {
    let opened = cipher.open_snapshot(path, key);
    #[cfg(test)]
    let opened = match SNAPSHOT_PROBE_ERROR.get() {
        Some(reason) => Err(reason.into()),
        None => opened,
    };
    let db = match opened {
        Err(code) if code == "journal_snapshot_unavailable" => cipher.open_main_file(path, key),
        opened => opened,
    }?;
    db.scalar(
        "SELECT value FROM schema_meta WHERE key='schema_version'",
        &[],
    )
}

/// A read-only view for `forget --dry-run`. It takes a shared lock on `writer.lock`
/// and opens the store query_only, so it never expires, checkpoints, or repairs anything.
pub struct Snapshot {
    db: Connection,
    directory: PathBuf,
    clock: Box<dyn WallClock>,
    _lock: WriterLock,
}

impl Snapshot {
    pub fn open(directory: &Path, key: &[u8], clock: Box<dyn WallClock>) -> Result<Self, String> {
        Self::open_with(&VerifiedCipher::linked()?, directory, key, clock)
    }

    pub(crate) fn open_with(
        cipher: &VerifiedCipher,
        directory: &Path,
        key: &[u8],
        clock: Box<dyn WallClock>,
    ) -> Result<Self, String> {
        if key.len() != 32 || !directory.is_absolute() {
            return Err("journal_key_or_path_invalid".into());
        }
        if !fs::symlink_metadata(directory).is_ok_and(|m| m.is_dir()) {
            return Err("journal_missing_no_reset".into());
        }
        let directory = fs::canonicalize(directory).map_err(|_| "journal_directory_unavailable")?;
        let path = directory.join("journal.db");
        refuse_missing_or_empty_journal(&path)?;
        let lock = WriterLock::take_shared(&directory)?;
        let db = open_verified_snapshot(cipher, &path, key, true)?;
        Ok(Self {
            db,
            directory,
            clock,
            _lock: lock,
        })
    }

    #[cfg(test)]
    pub(super) fn db(&self) -> &Connection {
        &self.db
    }
}

/// Opens a verified read-only snapshot under a held `writer.lock`: checks presence, non-plaintext
/// header, and Format 6 schema version before returning the connection.
fn open_verified_snapshot(
    cipher: &VerifiedCipher,
    path: &Path,
    key: &[u8],
    with_vocab: bool,
) -> Result<Connection, String> {
    refuse_missing_or_empty_journal(path)?;
    refuse_plaintext_journal(path)?;
    let db = if with_vocab {
        cipher.open_snapshot_with_init(path, key, &read::typo::init_fts5vocab_if_present)?
    } else {
        cipher.open_snapshot(path, key)?
    };
    if !supported_format(&db.scalar(
        "SELECT value FROM schema_meta WHERE key='schema_version'",
        &[],
    )?) {
        return Err("journal_schema_version_blocked".into());
    }
    Ok(db)
}

/// `fatfish init` on a journal that exists: under the writer lock, WAL frames a killed writer
/// left behind are recovered by a writer's open (which rebuilds a missing index) and checkpointed
/// by its close. Nothing else is written: no expiry, maintenance, source, or control change.
/// With no frames nothing is opened for writing. Format is checked read-only first: a newer
/// store is refused before any recovery or checkpoint, so `journal.db`, `-wal` and `-shm` stay
/// byte-identical, unless the newer format is only in WAL frames with no `-shm`: then the WAL
/// is merged and `-wal`/`-shm` removed before the refusal. Returns whether there were frames to
/// recover.
pub fn recover(directory: &Path, key: &[u8]) -> Result<bool, String> {
    let cipher = VerifiedCipher::linked()?;
    if key.len() != 32 || !directory.is_absolute() {
        return Err("journal_key_or_path_invalid".into());
    }
    if !fs::symlink_metadata(directory).is_ok_and(|m| m.is_dir()) {
        return Err("journal_missing_no_reset".into());
    }
    let directory = fs::canonicalize(directory).map_err(|_| "journal_directory_unavailable")?;
    let path = directory.join("journal.db");
    refuse_missing_or_empty_journal(&path)?;
    let _lock = WriterLock::take(&directory, false)?;
    refuse_plaintext_journal(&path)?;
    // The format first, read-only, so a newer store is refused before any recovery or
    // checkpoint touches it.
    if !supported_format(&format_read_only(&cipher, &path, key)?) {
        return Err("journal_schema_version_blocked".into());
    }
    let frames = fs::metadata(directory.join("journal.db-wal")).is_ok_and(|wal| wal.len() > 0);
    if frames {
        let db = cipher.open(&path, key, false)?;
        if !supported_format(&db.scalar(
            "SELECT value FROM schema_meta WHERE key='schema_version'",
            &[],
        )?) {
            return Err("journal_schema_version_blocked".into());
        }
    }
    Ok(frames)
}

fn execute_script(db: &Connection, sql: &str) -> Result<(), String> {
    let sql = sql
        .lines()
        .filter(|line| !line.trim_start().starts_with("--"))
        .collect::<Vec<_>>()
        .join("\n");
    for statement in sql.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        db.execute(statement, &[])?;
    }
    Ok(())
}

fn json_text(value: &Value) -> Result<&str, CommitError> {
    value.as_str().ok_or(CommitError::Storage)
}

fn json_counter(value: &Value) -> Result<i64, CommitError> {
    value
        .as_str()
        .and_then(|value| value.parse().ok())
        .ok_or(CommitError::Storage)
}

fn text(cell: &Cell) -> Result<&str, String> {
    match cell {
        Cell::Text(value) => Ok(value),
        _ => Err("journal_column_type".into()),
    }
}
fn integer(cell: Cell) -> Result<i64, String> {
    match cell {
        Cell::Integer(value) => Ok(value),
        _ => Err("journal_column_type".into()),
    }
}
fn modality_name(modality: Modality) -> &'static str {
    match modality {
        Modality::Text => "text",
        Modality::Image => "image",
    }
}
fn verify_control_state(db: &Connection) -> Result<(), String> {
    match db.scalar("SELECT paused FROM control_state WHERE singleton=1", &[])? {
        Cell::Integer(0) | Cell::Integer(1) => Ok(()),
        _ => Err("journal_control_state_invalid".into()),
    }
}

/// Ensures secondary FK and expiry indexes exist on existing Format 6 journals without
/// bumping the schema version. No-op (zero writes) when all indexes are already present.
fn ensure_secondary_indexes(db: &Connection) {
    let present = db
        .scalar(
            "SELECT count(*) FROM sqlite_master WHERE type='index' AND name IN (\
             'embedding_by_payload','sessions_by_brief','session_frames_by_item','session_frames_by_created')",
            &[],
        )
        .ok();
    if present == Some(Cell::Integer(4)) {
        return;
    }
    for sql in [
        "CREATE INDEX IF NOT EXISTS embedding_by_payload ON embedding(payload_id)",
        "CREATE INDEX IF NOT EXISTS sessions_by_brief ON sessions(brief_item_id) WHERE brief_item_id IS NOT NULL",
        "CREATE INDEX IF NOT EXISTS session_frames_by_item ON session_frames(item_id) WHERE item_id IS NOT NULL",
        "CREATE INDEX IF NOT EXISTS session_frames_by_created ON session_frames(created_at)",
    ] {
        let _ = db.execute(sql, &[]);
    }
}

pub(crate) fn wall_now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("wall clock")
        .as_nanos() as u64
}

pub(crate) fn wall_utc(ns: u64) -> String {
    format_utc(OffsetDateTime::from_unix_timestamp_nanos(i128::from(ns)).expect("wall ns"))
}

pub(crate) fn format_utc(value: OffsetDateTime) -> String {
    let value = value.to_offset(time::UtcOffset::UTC);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:09}Z",
        value.year(),
        u8::from(value.month()),
        value.day(),
        value.hour(),
        value.minute(),
        value.second(),
        value.nanosecond()
    )
}
fn canonical(value: &str) -> Result<String, String> {
    Ok(format_utc(
        OffsetDateTime::parse(value, &Rfc3339).map_err(|_| "journal_wall_time_invalid")?,
    ))
}
pub(crate) fn format_utc_ns(wall_ns: u64) -> String {
    format_utc(
        OffsetDateTime::from_unix_timestamp_nanos(i128::from(wall_ns))
            .unwrap_or(OffsetDateTime::UNIX_EPOCH),
    )
}

pub(crate) fn format_utc_ms(wall_ms: i64) -> String {
    format_utc(
        OffsetDateTime::from_unix_timestamp_nanos(i128::from(wall_ms) * 1_000_000)
            .unwrap_or(OffsetDateTime::UNIX_EPOCH),
    )
}

pub(crate) fn expiry(value: &str, days: i64) -> Result<String, String> {
    let parsed = OffsetDateTime::parse(value, &Rfc3339).map_err(|_| "journal_wall_time_invalid")?;
    Ok(format_utc(
        parsed
            .checked_add(Duration::days(days))
            .ok_or("journal_expiry_overflow")?,
    ))
}
fn now_utc() -> String {
    #[cfg(test)]
    return "2026-09-15T00:00:00.000000000Z".into();
    #[cfg(not(test))]
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .expect("current UTC date")
}
pub(crate) fn directory_bytes(directory: &Path) -> Result<u64, String> {
    fs::read_dir(directory)
        .map_err(|_| "journal_stat_failed")?
        .try_fold(0u64, |sum, entry| {
            let entry = entry.map_err(|_| "journal_stat_failed")?;
            let metadata = entry.metadata().map_err(|_| "journal_stat_failed")?;
            if !metadata.is_file() {
                return Err("journal_unexpected_directory_entry".into());
            }
            sum.checked_add(metadata.len())
                .ok_or_else(|| "journal_size_overflow".into())
        })
}
fn free_bytes(directory: &Path) -> Result<u64, String> {
    let path = std::ffi::CString::new(directory.as_os_str().as_encoded_bytes())
        .map_err(|_| "journal_path_invalid")?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: NUL-terminated path and writable stat output; read only on success.
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err("journal_stat_failed".into());
    }
    // SAFETY: statvfs initialized the output above.
    let stat = unsafe { stat.assume_init() };
    u64::try_from(u128::from(stat.f_bavail) * u128::from(stat.f_frsize))
        .map_err(|_| "journal_size_overflow".into())
}
