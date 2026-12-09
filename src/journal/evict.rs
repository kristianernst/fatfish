//! Image ring eviction, retention expiry, orphan cleanup, materialized view unlinking,
//! and WAL checkpointing.

use super::*;

const QUERY_PAGE: usize = 1000;
/// Maximum due observations (or payload refs) purged per bounded automatic expiry step so
/// opens and reads never stall behind an unbounded FTS5 secure-delete backlog.
pub(super) const EXPIRE_CHUNK_LIMIT: usize = 100;
/// Maximum observations deleted per committed transaction during scoped bulk `forget`.
pub(super) const FORGET_CHUNK_LIMIT: usize = 250;
/// Minimum interval between automatic physical expiry sweeps on open/write.
/// Reads always filter `expires_at_utc > now` immediately with zero visibility lag.
const EXPIRY_CADENCE_SECS: i64 = 3600;
pub(super) const LAST_EXPIRY_KEY: &str = "last_expiry_at";
pub(super) const FEED_EPOCH_KEY: &str = "feed_epoch";
pub(super) const TOMBSTONE_PREFIX: &str = "tombstone:";

/// Unpinned live image payload total driven from the refs covering index, excluding any
/// payload with a live pinned reference (matching `select_evictions` so pinned images
/// never cause repeated no-op ring scans), reading `length(data)` from the record header.
pub(super) const RING_SIZE_SQL: &str = "SELECT COALESCE(SUM(length(p.data)),0) \
     FROM (\
       SELECT r.payload_id AS pid \
       FROM observation_payloads r \
       LEFT JOIN appshot_meta m ON m.observation_id=r.observation_id \
       WHERE r.modality='image' AND r.expires_at_utc>?1 \
       GROUP BY r.payload_id \
       HAVING MAX(COALESCE(m.pinned, 0))=0\
     ) d \
     CROSS JOIN payloads p ON p.payload_id=d.pid";

/// Keyset-paged live image refs ordered by `(wall_start_utc, device_sequence, observation_id)`.
pub(super) const RING_ROWS_SQL: &str = "SELECT r.observation_id, r.payload_id, length(p.data), o.wall_start_utc, o.device_sequence, COALESCE(m.pinned, 0), m.tiled_dhash \
     FROM observation_payloads r \
     CROSS JOIN payloads p ON p.payload_id=r.payload_id AND p.workspace_id=r.workspace_id AND p.modality='image' \
     CROSS JOIN observations o ON o.observation_id=r.observation_id AND o.workspace_id=r.workspace_id \
     LEFT JOIN appshot_meta m ON m.observation_id=r.observation_id \
     WHERE r.modality='image' AND r.expires_at_utc>?1 \
     AND (o.wall_start_utc, o.device_sequence, r.observation_id) > (?2, ?3, ?4) \
     ORDER BY o.wall_start_utc ASC, o.device_sequence ASC, r.observation_id ASC \
     LIMIT 1000";

/// Bounded batch of expired observations driven directly from `observations_by_expiry`.
pub(super) const EXPIRED_OBS_BATCH_SQL: &str = "SELECT observation_id FROM observations \
     INDEXED BY observations_by_expiry WHERE expires_at_utc<=?1 LIMIT ?2";

/// Bounded batch of expired payload refs (e.g. 7-day images on 30-day observations)
/// driven directly from `payload_refs_by_expiry`.
pub(super) const EXPIRED_REFS_BATCH_SQL: &str = "SELECT rowid, observation_id, modality \
     FROM observation_payloads INDEXED BY payload_refs_by_expiry WHERE expires_at_utc<=?1 LIMIT ?2";

/// Index-backed existence probe for 7-day cold `session_frames` expiry (`session_frames_by_created`).
pub(super) const EXPIRED_SESSION_FRAMES_SQL: &str =
    "SELECT EXISTS(SELECT 1 FROM session_frames WHERE created_at<=?1)";

/// Primary-key range probe for expired 30-day forget tombstones in `schema_meta`.
/// `';'` is ASCII `':' + 1`, so `key >= 'tombstone:' AND key < 'tombstone;'` seeks the PK index.
pub(super) const EXPIRED_TOMBSTONES_SQL: &str = "SELECT EXISTS(SELECT 1 FROM schema_meta WHERE key>='tombstone:' AND key<'tombstone;' AND value<=?1)";

/// Bounded deletion of expired 30-day forget tombstones via `schema_meta` PK range seek.
pub(super) const DELETE_EXPIRED_TOMBSTONES_SQL: &str = "DELETE FROM schema_meta WHERE key IN (\
     SELECT key FROM schema_meta WHERE key>='tombstone:' AND key<'tombstone;' AND value<=?1 LIMIT ?2)";

/// Index-only sweep for orphaned payloads (`SCAN p USING COVERING INDEX` + `SEARCH r USING COVERING INDEX`).
pub(super) const ORPHAN_PAYLOADS_SQL: &str = "SELECT p.payload_id, p.workspace_id, p.modality \
     FROM payloads p \
     WHERE NOT EXISTS(SELECT 1 FROM observation_payloads r WHERE r.payload_id=p.payload_id) \
     LIMIT 1000";

pub(super) const DELETE_ORPHAN_EMBEDDINGS_SQL: &str = "DELETE FROM embedding WHERE workspace_id=?1 AND payload_id IN (SELECT value FROM json_each(?2))";

pub(super) const DELETE_ORPHAN_FTS_SQL: &str =
    "DELETE FROM text_search WHERE payload_id IN (SELECT value FROM json_each(?1))";

pub(super) const DELETE_ORPHAN_PAYLOADS_SQL: &str =
    "DELETE FROM payloads WHERE payload_id IN (SELECT value FROM json_each(?1))";

impl Journal {
    /// Pins or unpins an observation's image so ring eviction never drops pinned frames.
    pub fn set_image_pinned(&mut self, observation_id: &str, pinned: bool) -> Result<(), String> {
        let flag = i64::from(pinned);
        transaction(&self.db, || {
            self.db.execute(
                "INSERT INTO appshot_meta(observation_id, tiled_dhash, pinned) VALUES(?1, NULL, ?2) \
                 ON CONFLICT(observation_id) DO UPDATE SET pinned=excluded.pinned",
                &[Param::Text(observation_id), Param::Integer(flag)],
            )
        })?;
        if !pinned {
            let _ = self.evict_image_ring(self.image_ring_cap);
        }
        Ok(())
    }

    /// Enforces the rolling image ring cap (`512 MiB` default) over unpinned live image
    /// payloads. Drops ONLY the `image` payload link (and orphaned blob) plus any materialized
    /// `<views_dir>/<id>.*` file, keeping the observation and its text intact (`image_availability = "expired"`).
    pub fn evict_image_ring(&mut self, cap_bytes: u64) -> Result<Vec<String>, String> {
        let now = canonical(&self.now())?;
        let total = integer(self.db.scalar(RING_SIZE_SQL, &[Param::Text(&now)])?)? as u64;
        if total <= cap_bytes {
            return Ok(Vec::new());
        }
        let mut entries = Vec::new();
        let mut after_wall = String::new();
        let mut after_seq = 0i64;
        let mut after_obs = String::new();
        loop {
            let rows = self.db.query(
                RING_ROWS_SQL,
                &[
                    Param::Text(&now),
                    Param::Text(&after_wall),
                    Param::Integer(after_seq),
                    Param::Text(&after_obs),
                ],
            )?;
            let count = rows.len();
            entries.reserve(count);
            for row in rows {
                let obs_id = text(&row[0])?.to_owned();
                let payload_id = text(&row[1])?.to_owned();
                let encoded_bytes = integer(row[2].clone())? as u64;
                let wall = text(&row[3])?.to_owned();
                let seq = integer(row[4].clone())?;
                let captured_secs = OffsetDateTime::parse(&wall, &Rfc3339)
                    .map(|t| t.unix_timestamp_nanos() as f64 / 1e9)
                    .unwrap_or(0.0);
                let pinned = integer(row[5].clone())? != 0;
                let dhash = match &row[6] {
                    Cell::Blob(blob) if blob.len() == 128 => {
                        let arr: [u8; 128] = blob.as_slice().try_into().expect("128 bytes");
                        Some(crate::appshot::TiledDhash::from_bytes(&arr))
                    }
                    _ => None,
                };
                after_wall = wall;
                after_seq = seq;
                after_obs.clone_from(&obs_id);
                entries.push(crate::appshot::RingEntry {
                    observation_id: obs_id,
                    payload_id,
                    encoded_bytes,
                    captured_secs,
                    pinned,
                    dhash,
                });
            }
            if count < QUERY_PAGE {
                break;
            }
        }
        // Match RING_SIZE_SQL (`HAVING MAX(COALESCE(m.pinned, 0)) = 0`): any unpinned
        // observation sharing a deduplicated payload with a live pinned observation cannot
        // reclaim disk bytes if evicted, so keep its image link protected while pinned.
        if entries.iter().any(|e| e.pinned) {
            let pinned_payloads: std::collections::HashSet<String> = entries
                .iter()
                .filter(|e| e.pinned)
                .map(|e| e.payload_id.clone())
                .collect();
            for entry in &mut entries {
                if pinned_payloads.contains(&entry.payload_id) {
                    entry.pinned = true;
                }
            }
        }
        let now_secs = OffsetDateTime::parse(&now, &Rfc3339)
            .map(|t| t.unix_timestamp_nanos() as f64 / 1e9)
            .unwrap_or(0.0);
        let evicted = crate::appshot::select_evictions(&entries, now_secs, cap_bytes);
        if evicted.is_empty() {
            return Ok(Vec::new());
        }
        transaction(&self.db, || {
            for id in &evicted {
                self.db.execute(
                    "DELETE FROM observation_payloads WHERE observation_id=?1 AND modality='image'",
                    &[Param::Text(id)],
                )?;
            }
            collect_orphans(&self.db)
        })?;
        if let Some(views_dir) = &self.views_dir {
            unlink_views(views_dir, &evicted, false);
        }
        let _ = self.checkpoint();
        Ok(evicted)
    }

    /// Automatic maintenance on open/write: runs physical expiry at most once per hour
    /// while still finishing any previously committed `cleanup_pending` checkpoint.
    pub(super) fn expire_if_due(&mut self, now: &str) -> Result<(), String> {
        let result = self.expire_inner(now, true);
        self.maintenance_failed = result.is_err();
        result
    }

    /// Forced physical expiry sweep (unthrottled): used by explicit `forget`, storage
    /// quota reclamation, and forced retention maintenance.
    pub fn expire(&mut self, now: &str) -> Result<(), String> {
        let result = self.expire_inner(now, false);
        self.maintenance_failed = result.is_err();
        result
    }

    fn expire_inner(&mut self, now: &str, throttled: bool) -> Result<(), String> {
        let now = canonical(now)?;
        let run_sweep = !throttled || expiry_sweep_due(&self.db, &now)?;
        let (records, gaps) = if run_sweep {
            expired(&self.db, &now)?
        } else {
            (false, false)
        };
        if !records && !gaps {
            if self.db.scalar(
                "SELECT cleanup_pending FROM journal_maintenance WHERE singleton=1",
                &[],
            )? != Cell::Integer(0)
            {
                self.checkpoint()?;
            }
            return Ok(());
        }
        if throttled {
            let more = expire_due_chunk(
                &self.db,
                self.views_dir.as_deref(),
                &now,
                EXPIRE_CHUNK_LIMIT,
            )?;
            self.invalidate_vectors();
            if more {
                // Keep `cleanup_pending=1` so later opens continue draining, while keeping
                // the WAL bounded below `WAL_CEILING`.
                if self.wal_len() >= wal_ceiling() / 2 {
                    let _ = self.truncate_wal();
                }
            } else {
                let _ = self.checkpoint();
            }
        } else {
            loop {
                let more = expire_due_chunk(
                    &self.db,
                    self.views_dir.as_deref(),
                    &now,
                    EXPIRE_CHUNK_LIMIT,
                )?;
                if !more {
                    break;
                }
                if self.wal_len() >= wal_ceiling() / 2 {
                    let _ = self.truncate_wal();
                }
            }
            self.invalidate_vectors();
            let _ = self.checkpoint();
        }
        Ok(())
    }

    pub fn checkpoint(&mut self) -> Result<bool, String> {
        // Read APIs finalize their statements before returning; the application
        // cannot hold an open reader across this control-priority checkpoint.
        let complete = self.truncate_wal()?;
        if complete {
            self.db.execute(
                "UPDATE journal_maintenance SET cleanup_pending=0 WHERE singleton=1",
                &[],
            )?;
            let _ = self.reclaim_free_pages();
        }
        Ok(complete)
    }

    pub(super) fn truncate_wal(&self) -> Result<bool, String> {
        let rows = self.db.query("PRAGMA wal_checkpoint(TRUNCATE)", &[])?;
        Ok(rows.first().and_then(|r| r.first()) == Some(&Cell::Integer(0)))
    }

    fn reclaim_free_pages(&self) -> Result<(), String> {
        self.db.execute("PRAGMA incremental_vacuum", &[])?;
        let _ = self.truncate_wal()?;
        Ok(())
    }
}

/// True when at least one hour has elapsed since the last physical expiry sweep
/// (or no sweep has been recorded yet, or wall time moved backwards).
pub(super) fn expiry_sweep_due(db: &Connection, now: &str) -> Result<bool, String> {
    let Cell::Text(last) = db.scalar(
        "SELECT value FROM schema_meta WHERE key=?1",
        &[Param::Text(LAST_EXPIRY_KEY)],
    )?
    else {
        return Ok(true);
    };
    let Ok(last_at) = OffsetDateTime::parse(&last, &Rfc3339) else {
        return Ok(true);
    };
    let now_at = OffsetDateTime::parse(now, &Rfc3339).map_err(|_| "journal_wall_time_invalid")?;
    Ok(now_at < last_at || now_at - last_at >= Duration::seconds(EXPIRY_CADENCE_SECS))
}

/// Reads `schema_meta.feed_epoch`, defaulting to `0` on older Format 6 journals where the
/// key has not been written yet.
pub(super) fn read_feed_epoch(db: &Connection) -> Result<u64, String> {
    match db.scalar(
        "SELECT value FROM schema_meta WHERE key=?1",
        &[Param::Text(FEED_EPOCH_KEY)],
    )? {
        Cell::Text(value) => value
            .parse::<u64>()
            .map_err(|_| "journal_column_type".into()),
        Cell::Null => Ok(0),
        _ => Err("journal_column_type".into()),
    }
}

/// Atomically increments `schema_meta.feed_epoch` inside the caller's write transaction.
pub(super) fn bump_feed_epoch(db: &Connection) -> Result<u64, String> {
    let next = read_feed_epoch(db)?.saturating_add(1);
    let encoded = next.to_string();
    db.execute(
        "INSERT INTO schema_meta(key, value) VALUES(?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        &[Param::Text(FEED_EPOCH_KEY), Param::Text(&encoded)],
    )?;
    Ok(next)
}

/// Key in `schema_meta` for a 30-day keyed forget tombstone: `tombstone:<source_id>:<submission_id>`.
pub(super) fn tombstone_key(source_id: &str, submission_id: &str) -> String {
    let mut key =
        String::with_capacity(TOMBSTONE_PREFIX.len() + source_id.len() + 1 + submission_id.len());
    key.push_str(TOMBSTONE_PREFIX);
    key.push_str(source_id);
    key.push(':');
    key.push_str(submission_id);
    key
}

/// What expiry deletes at `now` (canonical): (records/tombstones, coverage gaps).
pub(super) fn expired(db: &Connection, now: &str) -> Result<(bool, bool), String> {
    let mut records = db.scalar(
        "SELECT EXISTS(SELECT 1 FROM observation_payloads WHERE expires_at_utc<=?1) OR EXISTS(SELECT 1 FROM observations WHERE expires_at_utc<=?1)",
        &[Param::Text(now)],
    )? != Cell::Integer(0);
    let seven_days_ago = expiry(now, -7)?;
    if !records {
        records = db.scalar(EXPIRED_SESSION_FRAMES_SQL, &[Param::Text(&seven_days_ago)])?
            != Cell::Integer(0);
    }
    if !records {
        records = db.scalar(EXPIRED_TOMBSTONES_SQL, &[Param::Text(now)])? != Cell::Integer(0);
    }
    let gaps = db.scalar(
        "SELECT EXISTS(SELECT 1 FROM coverage_gaps WHERE wall_end_utc<=?1)",
        &[Param::Text(&seven_days_ago)],
    )? != Cell::Integer(0);
    Ok((records, gaps))
}

/// Drops and recreates `text_search` with the exact Format 6 DDL and `'secure-delete'` config.
/// Page-level `PRAGMA secure_delete=ON` zeroes every freed FTS shadow page without paying
/// per-token `fts5FlushSecureDelete` seeks on full-journal wipes (`Forget::All`).
pub(super) fn rebuild_fts_table(db: &Connection) -> Result<(), String> {
    db.execute("DROP TABLE text_search", &[])?;
    db.execute(
        "CREATE VIRTUAL TABLE text_search USING fts5(\
         payload_id UNINDEXED, workspace_id UNINDEXED, body, tokenize='unicode61')",
        &[],
    )?;
    db.execute(
        "INSERT INTO text_search(text_search,rank) VALUES('secure-delete',1)",
        &[],
    )
}

/// Deletes at most `limit` due observations/payload refs (plus up to `limit` due coverage gaps
/// and cold `session_frames`) in one committed transaction, then unlinks their materialized
/// views. Returns `true` when additional due rows remain, leaving `cleanup_pending=1` and
/// omitting `last_expiry_at` so subsequent opens continue draining without throttling.
pub(super) fn expire_due_chunk(
    db: &Connection,
    views_dir: Option<&Path>,
    now: &str,
    limit: usize,
) -> Result<bool, String> {
    let gaps_before = expiry(now, -7)?;
    let limit_i64 = i64::try_from(limit).unwrap_or(QUERY_PAGE as i64);
    let mut expired_view_ids = Vec::new();
    let more = transaction(db, || {
        let obs_rows = db.query(
            EXPIRED_OBS_BATCH_SQL,
            &[Param::Text(now), Param::Integer(limit_i64)],
        )?;
        let mut obs_ids = Vec::with_capacity(obs_rows.len());
        for row in obs_rows {
            obs_ids.push(text(&row[0])?.to_owned());
        }
        if !obs_ids.is_empty() {
            let ids_json = serde_json::to_string(&obs_ids).map_err(|_| "journal_expiry_failed")?;
            db.execute(
                "DELETE FROM observations WHERE observation_id IN (SELECT value FROM json_each(?1))",
                &[Param::Text(&ids_json)],
            )?;
            if views_dir.is_some() {
                expired_view_ids.extend(obs_ids.iter().cloned());
            }
        }
        let rem = limit.saturating_sub(obs_ids.len());
        if rem > 0 {
            let ref_rows = db.query(
                EXPIRED_REFS_BATCH_SQL,
                &[Param::Text(now), Param::Integer(rem as i64)],
            )?;
            if !ref_rows.is_empty() {
                let mut rowids = Vec::with_capacity(ref_rows.len());
                for row in ref_rows {
                    rowids.push(integer(row[0].clone())?);
                    if views_dir.is_some() && text(&row[2])? == "image" {
                        expired_view_ids.push(text(&row[1])?.to_owned());
                    }
                }
                let rowids_json =
                    serde_json::to_string(&rowids).map_err(|_| "journal_expiry_failed")?;
                db.execute(
                    "DELETE FROM observation_payloads WHERE rowid IN (SELECT value FROM json_each(?1))",
                    &[Param::Text(&rowids_json)],
                )?;
            }
        }
        db.execute(
            "DELETE FROM coverage_gaps WHERE rowid IN (\
             SELECT rowid FROM coverage_gaps WHERE wall_end_utc<=?1 LIMIT ?2)",
            &[Param::Text(&gaps_before), Param::Integer(limit_i64)],
        )?;
        // Enforce fatfish's 7-day image retention rule on cold session_frames PNGs.
        db.execute(
            "DELETE FROM session_frames WHERE rowid IN (\
             SELECT rowid FROM session_frames WHERE created_at<=?1 LIMIT ?2)",
            &[Param::Text(&gaps_before), Param::Integer(limit_i64)],
        )?;
        // Sweep expired 30-day keyed forget tombstones stored in schema_meta.
        db.execute(
            DELETE_EXPIRED_TOMBSTONES_SQL,
            &[Param::Text(now), Param::Integer(limit_i64)],
        )?;
        collect_orphans(db)?;
        let more = expired(db, now)? != (false, false);
        if !more {
            db.execute(
                "INSERT INTO schema_meta VALUES(?1, ?2) \
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                &[Param::Text(LAST_EXPIRY_KEY), Param::Text(now)],
            )?;
        }
        Ok(more)
    })?;
    if let Some(dir) = views_dir
        && !expired_view_ids.is_empty()
    {
        unlink_views(dir, &expired_view_ids, false);
    }
    Ok(more)
}

/// Atomically unlinks materialized view files in `<cache>/views/` for expired, evicted, or
/// forgotten items. Never follows symlinks and fsyncs the directory when files are removed.
pub(crate) fn unlink_views(views_dir: &Path, ids: &[String], all: bool) {
    let Ok(meta) = fs::symlink_metadata(views_dir) else {
        return;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return;
    }
    let mut removed = false;
    if all {
        if let Ok(entries) = fs::read_dir(views_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let is_img = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| matches!(ext, "webp" | "png"));
                let is_temp = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| name.starts_with(".fatfish-view."));
                if (is_img || is_temp)
                    && fs::symlink_metadata(&path)
                        .is_ok_and(|m| m.is_file() && !m.file_type().is_symlink())
                    && fs::remove_file(&path).is_ok()
                {
                    removed = true;
                }
            }
        }
    } else {
        let mut safe_ids: Vec<&str> = Vec::with_capacity(ids.len());
        for id in ids {
            if id.is_empty() || id.contains(['/', '\\']) || id == "." || id == ".." {
                continue;
            }
            safe_ids.push(id.as_str());
            for ext in ["webp", "png"] {
                let path = views_dir.join(format!("{id}.{ext}"));
                if fs::symlink_metadata(&path)
                    .is_ok_and(|m| m.is_file() && !m.file_type().is_symlink())
                    && fs::remove_file(&path).is_ok()
                {
                    removed = true;
                }
            }
        }
        // Also unlink any per-request RPC ephemeral views (`<id>-rpc-*.{png,webp}`) for these IDs.
        if !safe_ids.is_empty()
            && let Ok(entries) = fs::read_dir(views_dir)
        {
            for entry in entries.flatten() {
                let path = entry.path();
                let is_img = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| matches!(ext, "webp" | "png"));
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if !is_img {
                    continue;
                }
                let matches_id = safe_ids.iter().any(|id| {
                    stem.strip_prefix(id)
                        .is_some_and(|rest| rest.starts_with("-rpc-"))
                });
                if matches_id
                    && fs::symlink_metadata(&path)
                        .is_ok_and(|m| m.is_file() && !m.file_type().is_symlink())
                    && fs::remove_file(&path).is_ok()
                {
                    removed = true;
                }
            }
        }
    }
    if removed {
        let _ = File::open(views_dir).and_then(|d| d.sync_all());
    }
}

pub(super) fn collect_orphans(db: &Connection) -> Result<(), String> {
    loop {
        let rows = db.query(ORPHAN_PAYLOADS_SQL, &[])?;
        let count = rows.len();
        if count == 0 {
            break;
        }
        let mut all_ids = Vec::with_capacity(count);
        let mut text_ids = Vec::new();
        let mut by_workspace: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for row in &rows {
            let pid = text(&row[0])?;
            let ws = text(&row[1])?;
            let modality = text(&row[2])?;
            all_ids.push(pid);
            by_workspace.entry(ws).or_default().push(pid);
            if modality == "text" {
                text_ids.push(pid);
            }
        }
        for (ws, ids) in &by_workspace {
            let ids_json =
                serde_json::to_string(ids).map_err(|_| "journal_orphan_cleanup_failed")?;
            db.execute(
                DELETE_ORPHAN_EMBEDDINGS_SQL,
                &[Param::Text(ws), Param::Text(&ids_json)],
            )?;
        }
        if !text_ids.is_empty() {
            let text_json =
                serde_json::to_string(&text_ids).map_err(|_| "journal_orphan_cleanup_failed")?;
            db.execute(DELETE_ORPHAN_FTS_SQL, &[Param::Text(&text_json)])?;
        }
        let all_json =
            serde_json::to_string(&all_ids).map_err(|_| "journal_orphan_cleanup_failed")?;
        db.execute(DELETE_ORPHAN_PAYLOADS_SQL, &[Param::Text(&all_json)])?;
        if count < QUERY_PAGE {
            break;
        }
    }
    db.execute(
        "DELETE FROM sessions WHERE brief_item_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM observations o WHERE o.observation_id=sessions.brief_item_id)",
        &[],
    )?;
    db.execute(
        "UPDATE journal_maintenance SET cleanup_pending=1 WHERE singleton=1",
        &[],
    )
}
