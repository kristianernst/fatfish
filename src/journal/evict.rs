//! Image ring eviction, retention expiry, orphan cleanup, materialized view unlinking,
//! and WAL checkpointing.

use super::*;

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
        let quick_sql = "SELECT COALESCE(SUM(p.encoded_bytes), 0) FROM payloads p \
             WHERE p.modality='image' \
             AND EXISTS(SELECT 1 FROM observation_payloads r WHERE r.payload_id=p.payload_id AND r.modality='image' AND r.expires_at_utc>?1)";
        let total = integer(self.db.scalar(quick_sql, &[Param::Text(&now)])?)? as u64;
        if total <= cap_bytes {
            return Ok(Vec::new());
        }
        let rows_sql = "SELECT r.observation_id, r.payload_id, p.encoded_bytes, o.wall_start_utc, COALESCE(m.pinned, 0), m.tiled_dhash \
             FROM observation_payloads r \
             JOIN payloads p ON p.payload_id=r.payload_id AND p.workspace_id=r.workspace_id AND p.modality='image' \
             JOIN observations o ON o.observation_id=r.observation_id AND o.workspace_id=r.workspace_id \
             LEFT JOIN appshot_meta m ON m.observation_id=r.observation_id \
             WHERE r.modality='image' AND r.expires_at_utc>?1 \
             ORDER BY o.wall_start_utc ASC, o.device_sequence ASC";
        let rows = self.db.query(rows_sql, &[Param::Text(&now)])?;
        let mut entries = Vec::with_capacity(rows.len());
        for row in rows {
            let obs_id = text(&row[0])?.to_owned();
            let payload_id = text(&row[1])?.to_owned();
            let encoded_bytes = integer(row[2].clone())? as u64;
            let wall = text(&row[3])?;
            let captured_secs = OffsetDateTime::parse(wall, &Rfc3339)
                .map(|t| t.unix_timestamp_nanos() as f64 / 1e9)
                .unwrap_or(0.0);
            let pinned = integer(row[4].clone())? != 0;
            let dhash = match &row[5] {
                Cell::Blob(blob) if blob.len() == 128 => {
                    let arr: [u8; 128] = blob.as_slice().try_into().expect("128 bytes");
                    Some(crate::appshot::TiledDhash::from_bytes(&arr))
                }
                _ => None,
            };
            entries.push(crate::appshot::RingEntry {
                observation_id: obs_id,
                payload_id,
                encoded_bytes,
                captured_secs,
                pinned,
                dhash,
            });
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

    pub fn expire(&mut self, now: &str) -> Result<(), String> {
        let result = self.expire_inner(now);
        self.maintenance_failed = result.is_err();
        result
    }

    fn expire_inner(&mut self, now: &str) -> Result<(), String> {
        let now = canonical(now)?;
        let (records, gaps) = expired(&self.db, &now)?;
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
        expire_due(&self.db, self.views_dir.as_deref(), &now)?;
        self.invalidate_vectors();
        let _ = self.checkpoint();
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

    fn truncate_wal(&self) -> Result<bool, String> {
        let rows = self.db.query("PRAGMA wal_checkpoint(TRUNCATE)", &[])?;
        Ok(rows.first().and_then(|r| r.first()) == Some(&Cell::Integer(0)))
    }

    fn reclaim_free_pages(&self) -> Result<(), String> {
        self.db.execute("PRAGMA incremental_vacuum", &[])?;
        let _ = self.truncate_wal()?;
        Ok(())
    }
}

/// What expiry deletes at `now` (canonical): (records, coverage gaps).
pub(super) fn expired(db: &Connection, now: &str) -> Result<(bool, bool), String> {
    let mut records = db.scalar(
        "SELECT EXISTS(SELECT 1 FROM observation_payloads WHERE expires_at_utc<=?1) OR EXISTS(SELECT 1 FROM observations WHERE expires_at_utc<=?1)",
        &[Param::Text(now)],
    )? != Cell::Integer(0);
    let seven_days_ago = expiry(now, -7)?;
    if !records {
        records = db.scalar(
            "SELECT EXISTS(SELECT 1 FROM session_frames WHERE created_at<=?1)",
            &[Param::Text(&seven_days_ago)],
        )? != Cell::Integer(0);
    }
    let gaps = db.scalar(
        "SELECT EXISTS(SELECT 1 FROM coverage_gaps WHERE wall_end_utc<=?1)",
        &[Param::Text(&seven_days_ago)],
    )? != Cell::Integer(0);
    Ok((records, gaps))
}

/// What expiry does once rows are due: the DELETE, then view unlinks.
pub(super) fn expire_due(
    db: &Connection,
    views_dir: Option<&Path>,
    now: &str,
) -> Result<(), String> {
    let expired_ids: Vec<String> = if views_dir.is_some() {
        db.query(
            "SELECT DISTINCT observation_id FROM observation_payloads WHERE modality='image' AND expires_at_utc<=?1 \
             UNION SELECT observation_id FROM observations WHERE expires_at_utc<=?1",
            &[Param::Text(now)],
        )?
        .iter()
        .filter_map(|row| text(&row[0]).ok().map(str::to_owned))
        .collect()
    } else {
        Vec::new()
    };
    delete_expired(db, now)?;
    if let Some(dir) = views_dir {
        unlink_views(dir, &expired_ids, false);
    }
    Ok(())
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
        for id in ids {
            if id.is_empty() || id.contains(['/', '\\']) || id == "." || id == ".." {
                continue;
            }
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
    }
    if removed {
        let _ = File::open(views_dir).and_then(|d| d.sync_all());
    }
}

/// The expiry DELETE, in its own transaction; secure_delete scrubs the freed pages.
pub(super) fn delete_expired(db: &Connection, now: &str) -> Result<(), String> {
    let gaps_before = expiry(now, -7)?;
    transaction(db, || {
        db.execute(
            "DELETE FROM observation_payloads WHERE expires_at_utc<=?1",
            &[Param::Text(now)],
        )?;
        db.execute(
            "DELETE FROM observations WHERE expires_at_utc<=?1",
            &[Param::Text(now)],
        )?;
        db.execute(
            "DELETE FROM coverage_gaps WHERE wall_end_utc<=?1",
            &[Param::Text(&gaps_before)],
        )?;
        // Enforce fatfish's 7-day image retention rule on cold session_frames PNGs.
        db.execute(
            "DELETE FROM session_frames WHERE created_at<=?1",
            &[Param::Text(&gaps_before)],
        )?;
        collect_orphans(db)
    })
}

pub(super) fn collect_orphans(db: &Connection) -> Result<(), String> {
    db.execute("DELETE FROM embedding WHERE NOT EXISTS(SELECT 1 FROM observation_payloads r WHERE r.payload_id=embedding.payload_id)", &[])?;
    db.execute("DELETE FROM text_search WHERE payload_id IN (SELECT p.payload_id FROM payloads p WHERE NOT EXISTS(SELECT 1 FROM observation_payloads r WHERE r.payload_id=p.payload_id))", &[])?;
    db.execute("DELETE FROM payloads WHERE NOT EXISTS(SELECT 1 FROM observation_payloads r WHERE r.payload_id=payloads.payload_id)", &[])?;
    db.execute(
        "DELETE FROM sessions WHERE brief_item_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM observations o WHERE o.observation_id=sessions.brief_item_id)",
        &[],
    )?;
    db.execute(
        "UPDATE journal_maintenance SET cleanup_pending=1 WHERE singleton=1",
        &[],
    )
}
