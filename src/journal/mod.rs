//! Single-threaded encrypted journal. Stored provenance never grants capture authority.

mod compact;
mod embed_ipc;
#[cfg(feature = "embed-ort")]
mod gemma;
mod hybrid;
mod intake;
mod model;
mod read;
mod schema;
#[cfg(test)]
mod tests;
mod write;

pub use embed_ipc::{DEFAULT_IDLE_SECS, run_worker as run_embed_worker};
pub use hybrid::{
    Encoder, FakeEncoder, FnEncoder, MODEL_ID, QuantizedVec, RUNTIME_TELEMETRY_OFF,
    attach_installed_model, backfill, backfill_at, backfill_installed, backfill_installed_at,
    embedding_runtime, extreme_value_z_top, install_model, install_runtime, load_installed_encoder,
    model_dir, model_installed, relative_z_cut, runtime_dir, runtime_file, runtime_telemetry_off,
    verify_model_pins,
};
pub use model::{
    Acceptance, AppshotMeta, Filter, Forget, Gap, Inspection, JournalSubmission, Outcome, Payload,
    Record, StoredImage,
};
pub use read::snippet;
pub(crate) use schema::approved_text;

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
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
const PRE_UPGRADE_COPY_DAYS: i64 = 7;
/// How long text and its observation stay: from the capture time, `expires_at_utc`.
pub const TEXT_RETENTION_DAYS: i64 = 30;
/// How long image payloads stay: from the capture time, `expires_at_utc`.
pub const IMAGE_RETENTION_DAYS: i64 = 7;
const WAL_CEILING: u64 = 64 * 1024 * 1024;
const QUEUE_BYTES: usize = 32 * 1024 * 1024;
const DIGEST_SCHEME_VERSION: i64 = 1;
const MAX_PENDING_GAPS: usize = 32;
const GAP_FLUSH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
fn queue_bytes() -> usize {
    #[cfg(test)]
    {
        tests::queue_byte_cap()
    }
    #[cfg(not(test))]
    {
        QUEUE_BYTES
    }
}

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
const EXTENSION: &str = include_str!("maintenance.sql");
const MIGRATE_3: &str = include_str!("migrate_3.sql");
const MIGRATE_4: &str = include_str!("migrate_4.sql");
const MIGRATE_5: &str = include_str!("migrate_5.sql");
const MIGRATE_6: &str = include_str!("migrate_6.sql");
const MIGRATE_6_SWAP: &str = include_str!("migrate_6_swap.sql");
pub(crate) type Live<'a> = &'a dyn Fn(&SourceId) -> Result<(), GapReason>;

pub struct Journal {
    db: Connection,
    directory: PathBuf,
    _lock: WriterLock,
    digest_key: Zeroizing<[u8; 32]>,
    submission_key: Zeroizing<[u8; 32]>,
    owner_principal_id: String,
    pending: BTreeMap<SubmissionId, JournalSubmission>,
    outcomes: VecDeque<(SubmissionId, Outcome)>,
    pending_gaps: Vec<(DeviceId, GapReason, String)>,
    next_gap_flush: Instant,
    maintenance_failed: bool,
    write_failed: u64,
    clock: Option<Box<dyn WallClock>>,
    /// Whether a pre-upgrade copy was there when this handle took the writer lock, then at its
    /// last `pre_upgrade_copy_dropped`.
    copy_seen: bool,
    /// Inside `begin_batch`..`commit_batch`: items commit as savepoints.
    batch: bool,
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
    pub fn create(directory: &Path, key: &[u8]) -> Result<Self, String> {
        let cipher = VerifiedCipher::linked()?;
        Self::open_with(&cipher, directory, key, true)
    }

    pub fn open(directory: &Path, key: &[u8]) -> Result<Self, String> {
        let cipher = VerifiedCipher::linked()?;
        Self::open_with(&cipher, directory, key, false)
    }

    /// Stamps, reads and expiry follow `clock` instead of the system time.
    pub fn open_at(
        directory: &Path,
        key: &[u8],
        create: bool,
        clock: Box<dyn WallClock>,
    ) -> Result<Self, String> {
        Self::open_at_with_views(directory, key, create, clock, None)
    }

    /// Like [`Self::open_at`], wiring `<cache>/views` so `expire`, `forget`, and ring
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

    pub(crate) fn open_with(
        cipher: &VerifiedCipher,
        directory: &Path,
        key: &[u8],
        create: bool,
    ) -> Result<Self, String> {
        Self::open_clocked(cipher, directory, key, create, None, None)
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
        // Under the lock, before this open's upgrade or expiry can drop it: no other writer can
        // delete the copy from here on, so a copy gone later went by this handle's hand.
        let copy_seen = fs::symlink_metadata(directory.join("journal.pre-upgrade.db")).is_ok();
        if !create {
            refuse_plaintext_journal(&path)?;
        }
        let now = clock
            .as_ref()
            .map_or_else(now_utc, |c| wall_utc(c.wall_ns()));
        let mut db = cipher.open(&path, key, false)?;
        let owner_principal_id = if create {
            let owner = random_id()?;
            transaction(&db, || {
                execute_script(&db, SCHEMA)?;
                execute_script(&db, EXTENSION)?;
                db.execute(
                    "INSERT INTO schema_meta VALUES('owner_principal_id', ?1)",
                    &[Param::Text(&owner)],
                )
            })?;
            owner
        } else {
            // Only format 2 upgrades, after it proves to be a journal. Never
            // reinterpret a contract-only, newer or interrupted database.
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
            let owner = match db.scalar(
                "SELECT value FROM schema_meta WHERE key='owner_principal_id'",
                &[],
            )? {
                Cell::Text(value) if (8..=128).contains(&value.len()) => value,
                _ => return Err("journal_schema_version_blocked".into()),
            };
            db = upgrade_store(cipher, &path, key, db, &version, &now)?;
            owner
        };
        verify_control_state(&db)?;
        let mut journal = Self::assemble(
            db,
            directory,
            lock,
            key,
            owner_principal_id,
            clock,
            views_dir,
        );
        journal.copy_seen = copy_seen;
        if journal.expire(&now).is_err() {
            // Authentication/version checks already succeeded. Keep recovery and
            // deletion available even when storage cannot complete maintenance.
            journal.write_failed += 1;
        }
        Ok(journal)
    }

    /// For the read commands (BRA-187): the store as `forget --dry-run` reads it, under a shared
    /// lock on `writer.lock` and through a read-only connection, so nothing is registered, resumed,
    /// checkpointed, recovered or upgraded; an older format is read at its stored format. Rows
    /// due to expire still go first (privacy before a byte-identical store): expiry alone tries a
    /// brief exclusive upgrade (skipped if another reader holds the shared lock), with its
    /// copy-drop rule, then downgrades back to shared; if expiry cannot run the reads leave due
    /// rows out themselves. WAL frames without their index are refused
    /// (`journal_snapshot_unavailable`); `recover` (`fatfish init`) fixes that.
    pub fn open_read(
        directory: &Path,
        key: &[u8],
        clock: Box<dyn WallClock>,
    ) -> Result<Self, String> {
        Self::open_read_with_views(directory, key, clock, None)
    }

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
        let due = read::expired(&db, &now)?;
        if due != (false, false) {
            // Drop the snapshot before touching locks: LOCK_SH <-> LOCK_EX conversions are not
            // atomic on Linux/BSD and may transiently release the lock.
            drop(db);
            let path = directory.join("journal.db");
            if _lock.try_exclusive() {
                // Re-verify store invariants under LOCK_EX before opening a writer connection.
                drop(open_verified_snapshot(&cipher, &path, key)?);
                let _ = cipher.open(&path, key, false).and_then(|writer| {
                    read::expire_due(&writer, &directory, views_dir.as_deref(), &now)
                });
            }
            // Always hold LOCK_SH (never LOCK_EX) for the Reader's lifetime: downgrades after
            // an exclusive expiry, and re-acquires LOCK_SH if a failed upgrade dropped it.
            _lock.relock_shared()?;
            db = open_verified_snapshot(&cipher, &path, key)?;
        }
        let owner = text(&db.scalar(
            "SELECT value FROM schema_meta WHERE key='owner_principal_id'",
            &[],
        )?)?
        .to_owned();
        Ok(Self::assemble(
            db,
            directory,
            _lock,
            key,
            owner,
            Some(clock),
            views_dir,
        ))
    }

    fn assemble(
        db: Connection,
        directory: PathBuf,
        lock: WriterLock,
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
            pending: BTreeMap::new(),
            outcomes: VecDeque::new(),
            pending_gaps: Vec::new(),
            next_gap_flush: Instant::now(),
            maintenance_failed: false,
            write_failed: 0,
            clock,
            copy_seen: false,
            batch: false,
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

    pub fn set_views_dir(&mut self, views_dir: Option<PathBuf>) {
        self.views_dir = views_dir;
    }

    pub fn set_image_ring_cap(&mut self, cap_bytes: u64) {
        self.image_ring_cap = cap_bytes;
    }

    pub fn image_ring_cap(&self) -> u64 {
        self.image_ring_cap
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

    pub fn is_pending(&self, id: &SubmissionId) -> bool {
        self.pending.contains_key(id)
    }

    #[cfg(test)]
    pub(crate) fn write_failed_count(&self) -> u64 {
        self.write_failed
    }

    #[cfg(test)]
    pub(crate) fn in_flight_bytes(&self) -> usize {
        self.pending.values().map(JournalSubmission::byte_len).sum()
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
        self.cancel_where(|s| s.source == *source);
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

    pub fn latest_source(&self, workspace: &WorkspaceId) -> Result<Option<SourceId>, String> {
        match self.db.scalar(
            "SELECT source_id FROM sources WHERE workspace_id=?1 ORDER BY rowid DESC LIMIT 1",
            &[Param::Text(workspace.as_str())],
        )? {
            Cell::Text(id) => Ok(Some(
                SourceId::parse(&id).map_err(|err| err.code().to_string())?,
            )),
            Cell::Null => Ok(None),
            _ => Err("journal_column_type".into()),
        }
    }

    /// One coverage gap at the journal clock: the feeder failed, so nothing was stored.
    pub(crate) fn record_feeder_gap(&mut self, feeder: Feeder) -> Result<(), String> {
        let now = canonical(&self.now())?;
        // TODO(FAT-26): Format 5's `coverage_gaps.feeder` CHECK only permits `'git'` and `'note'`
        // (plus NULL). Store NULL for other feeders (such as `window`) until Format 6 relaxes it.
        let stored = match feeder {
            Feeder::Git | Feeder::Note => Some(feeder.id()),
            _ => None,
        };
        let id = random_id()?;
        let insert = || match stored {
            Some(feeder) => self.db.execute(
                "INSERT INTO coverage_gaps VALUES(?1,?2,?3,?3,'adapter_unavailable','all',?4)",
                &[
                    Param::Text(&id),
                    Param::Text(SYNTHETIC_DEVICE),
                    Param::Text(&now),
                    Param::Text(feeder),
                ],
            ),
            None => self.db.execute(
                "INSERT INTO coverage_gaps VALUES(?1,?2,?3,?3,'adapter_unavailable','all',NULL)",
                &[
                    Param::Text(&id),
                    Param::Text(SYNTHETIC_DEVICE),
                    Param::Text(&now),
                ],
            ),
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
            )
        })
    }

    /// Test hook: drop the consent row so status can see an old journal.
    #[cfg(test)]
    pub(crate) fn clear_source_consent(&mut self) -> Result<(), String> {
        transaction(&self.db, || {
            self.db
                .execute("DELETE FROM schema_meta WHERE key='source_consent'", &[])
        })
    }

    pub fn source_registered(
        &self,
        workspace: &WorkspaceId,
        source: &SourceId,
    ) -> Result<bool, String> {
        Ok(self.approved_identity(workspace, source)?.is_some())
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

    pub fn approved_identity(
        &self,
        workspace: &WorkspaceId,
        source: &SourceId,
    ) -> Result<Option<Value>, String> {
        let rows = Zeroizing::new(self.db.query(
            "SELECT approved_identity_json FROM sources WHERE source_id=?1 AND workspace_id=?2",
            &[
                Param::Text(source.as_str()),
                Param::Text(workspace.as_str()),
            ],
        )?);
        match rows.first().and_then(|row| row.first()) {
            Some(Cell::Text(json)) => Ok(Some(
                serde_json::from_str(json).map_err(|_| "stored_identity_invalid")?,
            )),
            None => Ok(None),
            Some(_) => Err("journal_column_type".into()),
        }
    }

    pub fn accept(&mut self, mut submission: JournalSubmission, live: Live<'_>) -> Acceptance {
        self.flush_gaps();
        let checked = self.validate_submission(&mut submission, live);
        if let Err(reason) = checked {
            if reason == GapReason::StorageBlocked {
                self.write_failed += 1;
                return Acceptance::Terminal(Outcome::WriteFailed);
            }
            // Rejected metadata is never used as the content of a gap.
            self.record_gap(&submission, reason);
            return Acceptance::Terminal(Outcome::RejectedBeforeAccept(reason));
        }
        match self.existing(&submission) {
            Ok(Some(id)) => {
                return Acceptance::Terminal(Outcome::Superseded { observation_id: id });
            }
            Err(_) => {
                self.write_failed += 1;
                return Acceptance::Terminal(Outcome::WriteFailed);
            }
            Ok(None) => {}
        }
        let image_fits = if submission.payloads.len() == 2 {
            match self.payload_budget_after_cleanup(&submission) {
                Ok(fits) => fits,
                Err(_) => {
                    self.write_failed += 1;
                    return Acceptance::Terminal(Outcome::WriteFailed);
                }
            }
        } else {
            true
        };
        if !image_fits {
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
        if self.pending.contains_key(&submission.id)
            || self.outcomes.iter().any(|(id, _)| id == &submission.id)
        {
            return Acceptance::Terminal(Outcome::RejectedBeforeAccept(GapReason::SourceChanged));
        }
        let bytes: usize = self.pending.values().map(JournalSubmission::byte_len).sum();
        let images = self
            .pending
            .values()
            .filter(|s| s.payloads.iter().any(|p| p.modality == Modality::Image))
            .count();
        if self.pending.len() + self.outcomes.len() >= 32
            || (images >= 2
                && submission
                    .payloads
                    .iter()
                    .any(|p| p.modality == Modality::Image))
            || bytes.saturating_add(submission.byte_len()) > queue_bytes()
        {
            self.record_gap(&submission, GapReason::QueueFull);
            return Acceptance::Terminal(Outcome::RejectedBeforeAccept(GapReason::QueueFull));
        }
        let id = submission.id.clone();
        self.pending.insert(id.clone(), submission);
        Acceptance::Accepted(id)
    }

    pub fn pending_has_image(&self, id: &SubmissionId) -> bool {
        self.pending
            .get(id)
            .is_some_and(|s| s.payloads.iter().any(|p| p.modality == Modality::Image))
    }

    pub fn cancel_accepted(&mut self, id: &SubmissionId) {
        self.pending.remove(id);
    }

    pub fn commit_accepted(&mut self, id: &SubmissionId, live: Live<'_>) -> Option<Outcome> {
        if let Some(index) = self.outcomes.iter().position(|(pending, _)| pending == id) {
            return self.outcomes.remove(index).map(|(_, outcome)| outcome);
        }
        let submission = self.pending.remove(id)?;
        if self.maintenance_failed {
            self.write_failed += 1;
            return Some(Outcome::WriteFailed);
        }
        if let Err(reason) = live(&submission.source) {
            self.record_gap(&submission, reason);
            return Some(Outcome::RevokedInFlight(reason));
        }
        let result = self.commit_transaction(&submission, live);
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(CommitError::Revoked(reason)) => {
                self.record_gap(&submission, reason);
                Outcome::RevokedInFlight(reason)
            }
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
        if !self.batch && matches!(outcome, Outcome::Committed { .. }) {
            if has_image {
                let _ = self.evict_image_ring(self.image_ring_cap);
            }
            self.enqueue_missing();
        }
        Some(outcome)
    }
}

/// Held `writer.lock` flock (exclusive for writers, shared for readers). Close alone would not
/// release it while a child forked meanwhile still holds the inherited fd (until its exec), so a
/// prompt reopen after a failed open or drop would see `journal_writer_already_open`.
struct WriterLock(File);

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
    /// can pin fail-closed behaviour on non-`journal_snapshot_unavailable` errors (BRA-206).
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
    Revoked(GapReason),
    /// Structural failure with no SQLite/journal string (validation, missing fields).
    Storage,
    /// A journal/SQLite string cause; kept for ingest diagnostics (BRA-251 P3).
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

type Step = fn(&Connection) -> Result<(), String>;
/// Ordered schema steps: (stored format, step to the next format). Together with
/// CURRENT_FORMAT this is the only list of formats a build opens.
const SCHEMA_STEPS: &[(&str, Step)] = &[
    ("2", migrate_3),
    ("3", migrate_4),
    ("4", migrate_5),
    ("5", migrate_6),
];
const CURRENT_FORMAT: &str = "6";

fn supported_format(version: &Cell) -> bool {
    let at = |format: &str| *version == Cell::Text(format.into());
    at(CURRENT_FORMAT) || SCHEMA_STEPS.iter().any(|(from, _)| at(from))
}

/// Exit code for the journal refusals the CLI allowlists (BRA-186), so neither
/// ever reports as `internal`.
pub fn exit_code(code: &str) -> Option<i32> {
    matches!(
        code,
        "journal_schema_version_blocked"
            | "journal_migration_failed"
            | "journal_upgrade_needs_space"
            | "rekey_failed"
            | "journal_pre_upgrade_copy_not_removed"
            | "journal_snapshot_unavailable"
    )
    .then_some(2)
}

/// The journal format this build writes, as `version` reports it.
pub fn journal_format() -> u32 {
    CURRENT_FORMAT.parse().expect("numeric format")
}

/// The TTY line for `journal_schema_version_blocked` when the stored format is
/// newer than this build; the CLI (BRA-186) prints JSON when piped.
pub fn newer_format_line(stored: &str) -> Option<String> {
    let (Ok(n), Ok(current)) = (stored.parse::<u32>(), CURRENT_FORMAT.parse::<u32>()) else {
        return None;
    };
    (n > current && n.to_string() == stored)
        .then(|| format!("Journal format {n} is newer than this build. Upgrade fatfish"))
}

/// The stored format, read without upgrading the store. It takes a shared
/// lock first, so the read can never busy-fail another process's upgrade.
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

/// A read-only view for `forget --dry-run` (BRA-199). It takes a shared lock on `writer.lock`
/// and opens the store query_only, so it never upgrades, expires, checkpoints or repairs anything.
/// It reads the store at its stored format and key form: the forget predicates use only
/// `observations` and `observation_expiry` columns that every format this build opens has.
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
        let db = open_verified_snapshot(cipher, &path, key)?;
        Ok(Self {
            db,
            directory,
            clock,
            _lock: lock,
        })
    }
}

/// Opens a verified read-only snapshot under a held `writer.lock`: checks presence, non-plaintext
/// header, and supported schema format before returning the connection.
fn open_verified_snapshot(
    cipher: &VerifiedCipher,
    path: &Path,
    key: &[u8],
) -> Result<Connection, String> {
    refuse_missing_or_empty_journal(path)?;
    refuse_plaintext_journal(path)?;
    let db = cipher.open_snapshot(path, key)?;
    if !supported_format(&db.scalar(
        "SELECT value FROM schema_meta WHERE key='schema_version'",
        &[],
    )?) {
        return Err("journal_schema_version_blocked".into());
    }
    Ok(db)
}

/// `fatfish init` on a journal that exists (BRA-187): under the writer lock, WAL frames a
/// killed writer left behind are recovered by a writer's open (which rebuilds a missing index)
/// and checkpointed by its close. Nothing else is written: no upgrade, expiry, checkpoint of
/// maintenance, source or control change. With no frames nothing is opened for writing.
/// Format is checked read-only first: a newer store is refused before any recovery or
/// checkpoint, so `journal.db`, `-wal` and `-shm` stay byte-identical, unless the newer format
/// is only in WAL frames with no `-shm`: then the WAL is merged and `-wal`/`-shm` removed
/// before the refusal. Nothing is lost, but the files change (contracts/journal-handoff.md).
/// Returns whether there were frames to recover.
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

/// The one store-upgrade entry point, run under the writer lock only after the
/// store proves to be a journal: key format first, then the schema steps.
fn upgrade_store(
    cipher: &VerifiedCipher,
    path: &Path,
    key: &[u8],
    mut db: Connection,
    version: &Cell,
    now: &str,
) -> Result<Connection, String> {
    let marker = path.with_extension("upgrade-pending");
    let from = SCHEMA_STEPS
        .iter()
        .position(|(from, _)| *version == Cell::Text((*from).into()));
    let mut finishing = upgrading(path.parent().unwrap_or(path));
    if db.legacy_key() || from.is_some() {
        finishing = true;
        // Expired rows never reach the copy: expire the old store first, in its own transaction
        // (secure_delete scrubs the freed pages), and the checkpoint below truncates the WAL.
        // If that fails nothing is copied or marked, and the rollback leaves the store as it was.
        let at = canonical(now)?;
        let (records, gaps) = read::expired(&db, &at).map_err(|_| "journal_migration_failed")?;
        // An older copy predates this expiry. Until the rekey commits the store is still the
        // original, so the copy goes first (durably, failing closed) and the fresh one below is
        // as good a restore point. After it, the older copy may be the only one the previous
        // build opens, so as at the current format only an expiry that deletes rows (records or
        // gaps) drops it.
        if db.legacy_key() || records || gaps {
            drop_pre_upgrade_copy(path.parent().unwrap_or(path), None)?;
        }
        if records || gaps {
            read::delete_expired(&db, &at).map_err(|_| "journal_migration_failed")?;
        }
        // Fold the WAL in and close first: the copy is then complete, and its
        // descriptor cannot drop SQLite's POSIX locks on the live file.
        if !checkpoint(&db)? {
            return Err("journal_migration_failed".into());
        }
        drop(db);
        keep_pre_upgrade_copy(path)?;
        // From here the store may differ from its copy, which must then stay.
        create_durably(&marker, None).map_err(|_| "journal_migration_failed")?;
        #[cfg(test)]
        tests::rekey::crash_point("copied");
        db = cipher.open(path, key, false)?;
    }
    let db = upgrade_key(cipher, path, key, db)?;
    for (_, step) in &SCHEMA_STEPS[from.unwrap_or(SCHEMA_STEPS.len())..] {
        step(&db)?;
    }
    // The store is at the current format now, so nothing below is a failed migration: if
    // finishing fails, the marker stays (keeping the copy) and the next open retries it.
    if finishing {
        // Reclaim freed pages from any table rebuild (e.g., 5 -> 6, including reopen after
        // a crash at after_commit) so the migrated file shrinks on disk.
        let _ = reclaim_freelist(&db);
        // The copy's 7 days count from here, when the upgrade is complete.
        if restamp(&path.with_extension("pre-upgrade.db"), now).is_err() {
            return Ok(db);
        }
    }
    // Unlinked and synced, or a power loss can bring the marker back and the next open would
    // restamp the copy again, keeping it up to another window. An unlink or sync that fails
    // leaves that to the next open.
    #[cfg(test)]
    let marker = tests::rekey::unlink_target(&marker);
    let directory = path.parent().unwrap_or(path);
    #[cfg(test)]
    let directory = &tests::rekey::sync_target(directory);
    if fs::remove_file(&marker).is_ok() && File::open(directory).and_then(|d| d.sync_all()).is_ok()
    {
        #[cfg(test)]
        tests::rekey::marker_synced();
    }
    Ok(db)
}

fn restamp(copy: &Path, now: &str) -> std::io::Result<()> {
    #[cfg(test)]
    tests::rekey::restamp_fault()?;
    let now = OffsetDateTime::parse(now, &Rfc3339).map_err(std::io::Error::other)?;
    let file = match OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(copy)
    {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        file => file?,
    };
    file.set_modified(now.into())?;
    file.sync_all()?;
    File::open(copy.parent().unwrap_or(copy))?.sync_all()
}

/// Passphrase form to raw-key form. The pending marker makes a crash after the
/// commit re-run verification on the next open.
fn upgrade_key(
    cipher: &VerifiedCipher,
    path: &Path,
    key: &[u8],
    mut db: Connection,
) -> Result<Connection, String> {
    let pending = path.with_extension("rekey-pending");
    if db.legacy_key() {
        create_durably(&pending, None).map_err(|_| "rekey_failed")?;
        #[cfg(test)]
        tests::rekey::crash_point("rekey");
        // One write transaction: a crash leaves either form, never a mix.
        db.rekey(key, true)?;
        drop(db);
        #[cfg(test)]
        tests::rekey::crash_point("rekeyed");
        db = cipher.open(path, key, false)?;
        if db.legacy_key() {
            return Err("rekey_failed".into());
        }
    }
    // cipher_integrity_check reads the main file, so it runs after the checkpoint.
    if fs::symlink_metadata(&pending).is_ok() {
        if !checkpoint(&db)?
            || db.query("PRAGMA quick_check", &[])? != [vec![Cell::Text("ok".into())]]
            || !db.query("PRAGMA cipher_integrity_check", &[])?.is_empty()
        {
            return Err("rekey_failed".into());
        }
        #[cfg(test)]
        tests::rekey::crash_point("verified");
        fs::remove_file(&pending).map_err(|_| "rekey_failed")?;
    }
    Ok(db)
}

fn checkpoint(db: &Connection) -> Result<bool, String> {
    let rows = db.query("PRAGMA wal_checkpoint(TRUNCATE)", &[])?;
    Ok(rows.first().and_then(|r| r.first()) == Some(&Cell::Integer(0)))
}

/// The restore point for every store upgrade: written under the writer lock
/// and verified byte-identical (journal-handoff.md). A copy still here is one
/// `upgrade_store` kept for a store already rekeyed, and it stays.
fn keep_pre_upgrade_copy(path: &Path) -> Result<(), String> {
    let copy = path.with_extension("pre-upgrade.db");
    let directory = path.parent().unwrap_or(path);
    // A crash mid-copy leaves a `.partial`; the space check must not count it.
    let partial = path.with_extension("pre-upgrade.db.partial");
    remove_durably(directory, [partial.clone()])?;
    if fs::symlink_metadata(&copy).is_ok() {
        return Ok(());
    }
    let failed = |error: std::io::Error| match error.kind() {
        std::io::ErrorKind::StorageFull => "journal_upgrade_needs_space",
        _ => "journal_migration_failed",
    };
    let free = free_bytes(directory).map_err(|_| "journal_migration_failed")?;
    #[cfg(test)]
    let free = tests::rekey::simulated_free(free, directory);
    if free < FREE_RESERVE.saturating_add(fs::metadata(path).map_err(failed)?.len()) {
        return Err("journal_upgrade_needs_space".into());
    }
    let written = create_durably(&partial, Some(path)).and_then(|()| {
        #[cfg(test)]
        tests::rekey::crash_point("partial");
        #[cfg(test)]
        tests::rekey::copy_fault()?;
        if same_bytes(path, &partial)? {
            Ok(())
        } else {
            Err(std::io::ErrorKind::InvalidData.into())
        }
    });
    if let Err(error) = written {
        let _ = fs::remove_file(&partial);
        return Err(failed(error).into());
    }
    fs::rename(&partial, &copy)
        .and_then(|()| File::open(directory)?.sync_all())
        .map_err(|error| failed(error).into())
}

fn same_bytes(a: &Path, b: &Path) -> std::io::Result<bool> {
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut x, mut y) = (vec![0; 1 << 16], vec![0; 1 << 16]);
    loop {
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(true);
        }
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
    }
}

/// Dropped `PRE_UPGRADE_COPY_DAYS` after it was written (mtime), or by any forget; a leftover
/// `.partial` always goes. Mid-upgrade the copy may be the only restore point, so
/// it never expires then.
fn drop_pre_upgrade_copy(directory: &Path, now: Option<&str>) -> Result<(), String> {
    let copy = directory.join("journal.pre-upgrade.db");
    let partial = directory.join("journal.pre-upgrade.db.partial");
    let doomed = match now {
        Some(now) if upgrading(directory) || !copy_expired(&copy, now)? => vec![partial],
        _ => vec![partial, copy],
    };
    remove_durably(directory, doomed)
}

fn copy_expired(copy: &Path, now: &str) -> Result<bool, String> {
    match fs::symlink_metadata(copy).and_then(|m| m.modified()) {
        Ok(written) => {
            Ok(expiry(&format_utc(written.into()), PRE_UPGRADE_COPY_DAYS)? <= canonical(now)?)
        }
        Err(_) => Ok(false),
    }
}

/// An upgrade started and has not finished verifying.
fn upgrading(directory: &Path) -> bool {
    upgrade_marker(directory).is_some()
}

/// The marker an upgrade or rekey left in `directory`, if any.
fn upgrade_marker(directory: &Path) -> Option<PathBuf> {
    ["journal.upgrade-pending", "journal.rekey-pending"]
        .iter()
        .map(|marker| directory.join(marker))
        .find(|marker| fs::symlink_metadata(marker).is_ok())
}

/// The unlinks count only once the directory is synced.
fn remove_durably(
    directory: &Path,
    files: impl IntoIterator<Item = PathBuf>,
) -> Result<(), String> {
    let mut removed = false;
    for file in files {
        match fs::remove_file(file) {
            Ok(()) => removed = true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("journal_pre_upgrade_copy_not_removed".into()),
        }
    }
    if removed {
        #[cfg(test)]
        let directory = &tests::rekey::sync_target(directory);
        File::open(directory)
            .and_then(|d| d.sync_all())
            .map_err(|_| "journal_pre_upgrade_copy_not_removed")?;
    }
    Ok(())
}

/// A 0600 file, durable with its directory entry before any upgrade step.
fn create_durably(to: &Path, from: Option<&Path>) -> std::io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(to)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    if let Some(from) = from {
        std::io::copy(&mut File::open(from)?, &mut file)?;
    }
    file.sync_all()?;
    File::open(to.parent().unwrap_or(to))?.sync_all()
}

/// Rebuilding `sources` needs foreign keys off; it is a no-op inside a transaction.
fn migrate_3(db: &Connection) -> Result<(), String> {
    migrate_step(db, MIGRATE_3)
}

/// Format 3 -> 4. Same transaction boundary as `migrate_3`: a failure rolls back to format 3.
fn migrate_4(db: &Connection) -> Result<(), String> {
    migrate_step(db, MIGRATE_4)
}

/// Format 4 -> 5. Same transaction boundary: a failure rolls back to format 4.
fn migrate_5(db: &Connection) -> Result<(), String> {
    migrate_step(db, MIGRATE_5)
}

/// One schema step. `foreign_keys` OFF/ON sits outside the transaction because
/// SQLite ignores that pragma inside a txn (it is a no-op until commit/rollback).
/// That is not a durability window: the setting is per-connection, every open
/// sets `foreign_keys=ON`, and a SIGKILL ends the process so no later work runs
/// on this handle with FKs off (BRA-190).
fn migrate_step(db: &Connection, sql: &str) -> Result<(), String> {
    migrate_with(db, || {
        #[cfg(test)]
        if let Ok(after) = std::env::var("FATFISH_MIGRATE_AFTER") {
            let n: usize = after
                .parse()
                .map_err(|_| "journal_migration_failed".to_owned())?;
            return migrate_script_killable(db, sql, n);
        }
        execute_script(db, sql).map_err(|_| "journal_migration_failed".to_owned())
    })
}

/// Format 5 -> 6: compacted envelopes, denormalized `feeder`/`expires_at_utc`,
/// `image/webp` + `dhash` on `payloads`, expanded `coverage_gaps.feeder`, `WITHOUT ROWID`
/// symmetric `int8` embeddings, and `sessions`/`session_links`. Same transaction boundary
/// (failures roll back to format 5), followed by `PRAGMA incremental_vacuum` + checkpoint
/// so freed pages from the rebuild are reclaimed immediately.
fn migrate_6(db: &Connection) -> Result<(), String> {
    migrate_with(db, || {
        execute_script(db, MIGRATE_6).map_err(|_| "journal_migration_failed".to_owned())?;
        compact::copy_compacted(db).map_err(|_| "journal_migration_failed".to_owned())?;
        #[cfg(test)]
        tests::rekey::crash_point("mid_copy");
        hybrid::migrate_embeddings_to_i8(db).map_err(|_| "journal_migration_failed".to_owned())?;
        #[cfg(test)]
        tests::rekey::crash_point("mid_embed");
        execute_script(db, MIGRATE_6_SWAP).map_err(|_| "journal_migration_failed".to_owned())
    })
}

fn reclaim_freelist(db: &Connection) -> Result<(), String> {
    if db.scalar("PRAGMA freelist_count", &[])? != Cell::Integer(0) {
        db.execute("PRAGMA incremental_vacuum", &[])?;
        let _ = checkpoint(db)?;
    }
    Ok(())
}

fn migrate_with(db: &Connection, body: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    db.execute("PRAGMA foreign_keys=OFF", &[])?;
    #[cfg(test)]
    tests::rekey::crash_point("fk_off");
    let migrated = transaction(db, || {
        #[cfg(test)]
        tests::rekey::crash_point("before_script");
        body()?;
        if db.query("PRAGMA foreign_key_check", &[])?.is_empty() {
            Ok(())
        } else {
            Err("journal_migration_failed".into())
        }
    });
    #[cfg(test)]
    tests::rekey::crash_point("after_commit");
    db.execute("PRAGMA foreign_keys=ON", &[])?;
    if db.scalar("PRAGMA foreign_keys", &[])? != Cell::Integer(1) {
        return Err("journal_migration_failed".into());
    }
    migrated
}

/// Test-only: run the step statement-by-statement and SIGKILL after statement `n`
/// (1-based) when `FATFISH_REKEY_CRASH=mid_rebuild`. Release builds never compile this.
#[cfg(test)]
fn migrate_script_killable(db: &Connection, sql: &str, n: usize) -> Result<(), String> {
    let sql = sql
        .lines()
        .filter(|line| !line.trim_start().starts_with("--"))
        .collect::<Vec<_>>()
        .join("\n");
    let stmts: Vec<_> = sql
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    for (i, statement) in stmts.iter().enumerate() {
        db.execute(statement, &[])?;
        if i + 1 == n {
            tests::rekey::crash_point("mid_rebuild");
        }
    }
    if db.query("PRAGMA foreign_key_check", &[])?.is_empty() {
        Ok(())
    } else {
        Err("journal_migration_failed".into())
    }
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
fn directory_bytes(directory: &Path) -> Result<u64, String> {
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
