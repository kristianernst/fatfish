use super::*;

impl Journal {
    pub fn inspect(&self, workspace: &WorkspaceId) -> Result<Inspection, String> {
        let now = canonical(&self.now())?;
        let params = [Param::Text(workspace.as_str()), Param::Text(&now)];
        let oldest = self.db.scalar("SELECT min(o.wall_start_utc) FROM observations o JOIN observation_expiry e USING(observation_id) WHERE o.workspace_id=?1 AND e.expires_at_utc>?2 AND EXISTS(SELECT 1 FROM observation_payloads p WHERE p.observation_id=o.observation_id AND p.expires_at_utc>?2)", &params)?;
        let mut report=Inspection {
            observations: integer(self.db.scalar("SELECT count(*) FROM observations o JOIN observation_expiry e USING(observation_id) WHERE o.workspace_id=?1 AND e.expires_at_utc>?2",&params)?)? as u64,
            text_payloads: 0,
            image_payloads: 0,
            text_bytes: 0,
            image_bytes: 0,
            oldest_evidence_utc: match oldest {
                Cell::Text(s) => Some(s),
                _ => None,
            },
            directory_bytes: directory_bytes(&self.directory)?,
            cleanup_pending: self.maintenance_failed || self.db.scalar(
                "SELECT cleanup_pending FROM journal_maintenance WHERE singleton=1",
                &[],
            )? != Cell::Integer(0),
            paused: self.paused,
            upgrade_marker_stuck: upgrading(&self.directory),
        };
        let rows=self.db.query("SELECT modality,count(*),sum(encoded_bytes) FROM payloads p WHERE workspace_id=?1 AND EXISTS(SELECT 1 FROM observation_payloads r JOIN observation_expiry e USING(observation_id) WHERE r.payload_id=p.payload_id AND r.expires_at_utc>?2 AND e.expires_at_utc>?2) GROUP BY modality",&params)?;
        for row in rows {
            let count = integer(row[1].clone())? as u64;
            let bytes = integer(row[2].clone())? as u64;
            match text(&row[0])? {
                "text" => {
                    report.text_payloads = count;
                    report.text_bytes = bytes;
                }
                "image" => {
                    report.image_payloads = count;
                    report.image_bytes = bytes;
                }
                _ => return Err("journal_modality_invalid".into()),
            }
        }
        if self.db.scalar(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='session_frames'",
            &[],
        )? == Cell::Integer(1)
        {
            let images_after = expiry(&now, -7)?;
            let sf_rows = self.db.query(
                "SELECT count(*), coalesce(sum(length(sf.png_bytes)), 0) \
                 FROM session_frames sf JOIN sessions s USING(session_id) \
                 WHERE s.workspace_id=?1 AND sf.created_at>?2",
                &[Param::Text(workspace.as_str()), Param::Text(&images_after)],
            )?;
            if let Some(row) = sf_rows.first() {
                report.image_payloads = report
                    .image_payloads
                    .saturating_add(integer(row[0].clone())? as u64);
                report.image_bytes = report
                    .image_bytes
                    .saturating_add(integer(row[1].clone())? as u64);
            }
        }
        Ok(report)
    }

    /// Every workspace this store holds.
    pub fn workspaces(&self) -> Result<Vec<String>, String> {
        let rows = self.db.query("SELECT workspace_id FROM workspaces", &[])?;
        rows.iter()
            .map(|row| text(&row[0]).map(str::to_owned))
            .collect()
    }

    pub fn timeline(&self, workspace: &WorkspaceId, limit: usize) -> Result<Vec<Record>, String> {
        self.recent(workspace, &Filter::default(), limit)
    }

    /// Format 4 and 5 walk captured time (`wall_start_utc`), newest first (BRA-241).
    /// Formats 2 and 3 have no wall index; reads do not migrate.
    pub(super) fn recent_sql(&self, since: Option<&str>) -> Result<&'static str, String> {
        let indexed = indexed_store(&self.db.scalar(
            "SELECT value FROM schema_meta WHERE key='schema_version'",
            &[],
        )?)?;
        Ok(if indexed && since.is_none() {
            RECENT_SQL
        } else if indexed {
            RECENT_SINCE_SQL
        } else {
            RECENT_LEGACY_SQL
        })
    }

    pub fn recent(
        &self,
        workspace: &WorkspaceId,
        filter: &Filter,
        limit: usize,
    ) -> Result<Vec<Record>, String> {
        let (since, feeders) = filter_params(filter)?;
        let rows = Zeroizing::new(self.db.query(
            self.recent_sql((!since.is_empty()).then_some(since.as_str()))?,
            &[
                Param::Text(workspace.as_str()),
                Param::Integer(read_limit(limit)?),
                Param::Text(&canonical(&self.now())?),
                Param::Text(&since),
                Param::Text(&feeders),
            ],
        )?);
        rows.iter()
            .map(|row| self.read_record(workspace, text(&row[0])?))
            .collect()
    }

    pub fn search(
        &self,
        workspace: &WorkspaceId,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Record>, String> {
        self.search_filtered(workspace, query, &Filter::default(), limit)
    }

    pub fn search_filtered(
        &self,
        workspace: &WorkspaceId,
        query: &str,
        filter: &Filter,
        limit: usize,
    ) -> Result<Vec<Record>, String> {
        self.drain_embeddings();
        let limit = read_limit(limit)?;
        let now = canonical(&self.now())?;
        // Quoted prefix form. RRF's bm25 side uses this, not the raw text.
        let Some(fts) = keyword_query(query, " AND ")? else {
            return Ok(Vec::new());
        };
        if let Some(ids) = self.try_fuse(workspace, &fts, query, filter, &now, limit as usize)? {
            return self.records_for(workspace, &ids);
        }
        let (since, feeders) = filter_params(filter)?;
        let rows = Zeroizing::new(self.db.query(
            SEARCH_SQL,
            &[
                Param::Text(&fts),
                Param::Text(workspace.as_str()),
                Param::Text(&now),
                Param::Text(&since),
                Param::Text(&feeders),
                Param::Integer(limit),
            ],
        )?);
        rows.iter()
            .map(|row| self.read_record(workspace, text(&row[0])?))
            .collect()
    }

    /// One item by its observation id (the primary key), unless it is due to expire.
    pub fn item(&self, workspace: &WorkspaceId, id: &str) -> Result<Option<Record>, String> {
        let rows = Zeroizing::new(self.db.query(
            "SELECT o.envelope_json FROM observations o CROSS JOIN observation_expiry e USING(observation_id) WHERE o.observation_id=?1 AND o.workspace_id=?2 AND e.expires_at_utc>?3",
            &[
                Param::Text(id),
                Param::Text(workspace.as_str()),
                Param::Text(&canonical(&self.now())?),
            ],
        )?);
        rows.first()
            .map(|row| self.read_record(workspace, text(&row[0])?))
            .transpose()
    }

    /// `fatfish context` candidates: up to 100 records matching any term, best bm25 first,
    /// then newest, then id; with no terms, the newest. `true` when there are more.
    pub fn context(
        &self,
        workspace: &WorkspaceId,
        terms: Option<&str>,
        filter: &Filter,
    ) -> Result<(Vec<Record>, bool), String> {
        self.drain_embeddings();
        let (since, feeders) = filter_params(filter)?;
        let now = canonical(&self.now())?;
        if let Some(terms) = terms {
            let Some(fts) = keyword_query(terms, " OR ")? else {
                return Ok((Vec::new(), false));
            };
            if let Some(ids) = self.try_fuse(
                workspace,
                &fts,
                terms,
                filter,
                &now,
                (CONTEXT_ROWS + 1) as usize,
            )? {
                let more = ids.len() > CONTEXT_ROWS as usize;
                let ids = &ids[..ids.len().min(CONTEXT_ROWS as usize)];
                return Ok((self.records_for(workspace, ids)?, more));
            }
        }
        let rows = Zeroizing::new(match terms {
            Some(terms) => {
                let Some(expr) = keyword_query(terms, " OR ")? else {
                    return Ok((Vec::new(), false));
                };
                self.db.query(
                    CONTEXT_SQL,
                    &[
                        Param::Text(&expr),
                        Param::Text(workspace.as_str()),
                        Param::Text(&now),
                        Param::Text(&since),
                        Param::Text(&feeders),
                    ],
                )?
            }
            None => self.db.query(
                self.recent_sql((!since.is_empty()).then_some(since.as_str()))?,
                &[
                    Param::Text(workspace.as_str()),
                    Param::Integer(CONTEXT_ROWS + 1),
                    Param::Text(&now),
                    Param::Text(&since),
                    Param::Text(&feeders),
                ],
            )?,
        });
        let more = rows.len() as i64 > CONTEXT_ROWS;
        let records = rows.iter().take(CONTEXT_ROWS as usize);
        let records = records.map(|row| self.read_record(workspace, text(&row[0])?));
        Ok((records.collect::<Result<_, _>>()?, more))
    }

    /// A source's newest retained item (wall start, canonical) and how many distinct
    /// locators its retained items carry.
    pub fn activity(
        &self,
        workspace: &WorkspaceId,
        source: &SourceId,
    ) -> Result<(Option<String>, u64), String> {
        let now = canonical(&self.now())?;
        let params = [
            Param::Text(source.as_str()),
            Param::Text(workspace.as_str()),
            Param::Text(&now),
        ];
        // Format 2 and 3 have no locator column. Reads do not migrate, so they
        // still count from the envelope; a writer open runs the schema steps first.
        let sql = if indexed_store(&self.db.scalar(
            "SELECT value FROM schema_meta WHERE key='schema_version'",
            &[],
        )?)? {
            ACTIVITY_SQL
        } else {
            ACTIVITY_LEGACY_SQL
        };
        let rows = self.db.query(sql, &params)?;
        let row = rows.first().ok_or("journal_read_failed")?;
        let last = match &row[0] {
            Cell::Text(at) => Some(at.clone()),
            _ => None,
        };
        Ok((last, integer(row[1].clone())? as u64))
    }

    /// The marker behind `upgrade_marker_stuck` in `inspect`, if one is left.
    pub fn upgrade_marker(&self) -> Option<PathBuf> {
        upgrade_marker(&self.directory)
    }

    /// Every stored coverage gap not yet due to expire, oldest first.
    pub fn gaps(&self) -> Result<Vec<Gap>, String> {
        let kept_after = expiry(&canonical(&self.now())?, -7)?;
        let version = "SELECT value FROM schema_meta WHERE key='schema_version'";
        // Read at its stored format (BRA-187): only format 2's gaps name no feeder.
        let sql = match self.db.scalar(version, &[])? {
            Cell::Text(version) if version == "2" => GAPS_FORMAT_2_SQL,
            _ => GAPS_SQL,
        };
        let rows = self.db.query(sql, &[Param::Text(&kept_after)])?;
        rows.iter()
            .map(|row| {
                Ok(Gap {
                    gap_id: text(&row[0])?.to_owned(),
                    wall_start_utc: text(&row[1])?.to_owned(),
                    wall_end_utc: text(&row[2])?.to_owned(),
                    reason: text(&row[3])?.to_owned(),
                    feeder: text(&row[4]).ok().map(str::to_owned),
                })
            })
            .collect()
    }

    fn read_record(&self, workspace: &WorkspaceId, encoded: &str) -> Result<Record, String> {
        let mut envelope = model::SensitiveJson(
            serde_json::from_str(encoded).map_err(|_| "journal_envelope_invalid")?,
        );
        let id = envelope.0["observation_id"]
            .as_str()
            .ok_or("journal_envelope_invalid")?;
        let mut rows = Zeroizing::new(self.db.query(
            READ_RECORD_SQL,
            &[
                Param::Text(id),
                Param::Text(workspace.as_str()),
                Param::Text(&canonical(&self.now())?),
            ],
        )?);
        let historical = |kind: &str| {
            if envelope.0["representations"]
                .as_array()
                .is_some_and(|rs| rs.iter().any(|r| r["kind"] == kind))
            {
                "expired"
            } else {
                "unavailable"
            }
        };
        let mut record = Record {
            text_availability: historical("text"),
            image_availability: historical("image"),
            envelope: envelope.0.take(),
            text: None,
        };
        for row in rows.iter_mut() {
            match text(&row[0])? {
                "text" => {
                    let Cell::Blob(bytes) = &mut row[1] else {
                        return Err("journal_payload_type".into());
                    };
                    let bytes = Zeroizing::new(std::mem::take(bytes));
                    record.text =
                        Some(schema::text_body(&bytes).map_err(|_| "journal_payload_invalid")?);
                    record.text_availability = "retained";
                }
                "image" => {
                    record.image_availability = "retained";
                    if let Cell::Blob(bytes) = &mut row[1] {
                        bytes.zeroize();
                    }
                }
                _ => return Err("journal_payload_type".into()),
            }
        }
        Ok(record)
    }

    pub fn preview_forget(&self, scope: &Forget) -> Result<u64, String> {
        let (predicate, values) = forget_predicate(scope)?;
        let params: Vec<_> = values.iter().map(|v| Param::Text(v)).collect();
        let has_sessions = self.db.scalar(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('sessions','session_links')",
            &[],
        )? == Cell::Integer(2);
        let sql = if has_sessions && matches!(scope, Forget::Item { .. }) {
            format!(
                "SELECT count(*) FROM observations WHERE ({predicate}) OR (workspace_id=?1 AND observation_id IN (SELECT l.item_id FROM session_links l JOIN sessions s USING(session_id) WHERE s.workspace_id=?1 AND s.brief_item_id=?2 AND l.item_id IS NOT NULL))"
            )
        } else {
            format!("SELECT count(*) FROM observations WHERE {predicate}")
        };
        Ok(integer(self.db.scalar(&sql, &params)?)? as u64)
    }

    /// How many coverage gaps `forget` would delete: every one for `--all`, none otherwise.
    pub fn preview_forget_gaps(&self, scope: &Forget) -> Result<u64, String> {
        forget_gaps(&self.db, scope, None)
    }

    /// The control owner revokes live leases before this removes any history.
    /// Cancelled work is reported once through `take_outcomes` or completion,
    /// including when deletion fails after authority was revoked.
    pub fn forget(
        &mut self,
        scope: &Forget,
        invalidate: impl FnOnce() -> Result<(), GapReason>,
    ) -> Result<u64, String> {
        self.forget_counted(scope, invalidate)
            .map(|(items, _)| items)
    }

    /// `forget`, also returning how many coverage gaps it deleted (counted once, under the
    /// writer lock, before the delete).
    pub fn forget_counted(
        &mut self,
        scope: &Forget,
        invalidate: impl FnOnce() -> Result<(), GapReason>,
    ) -> Result<(u64, u64), String> {
        let count = self.preview_forget(scope)?;
        let gaps = self.preview_forget_gaps(scope)?;
        let (predicate, values) = forget_predicate(scope)?;
        let mut selected = Vec::new();
        for submission in self.pending.values() {
            if forget_matches_submission(scope, &values, submission)? {
                selected.push(submission.id.clone());
            }
        }
        invalidate().map_err(|_| "forget_authority_not_revoked")?;
        let cancelled = self.revoke_pending(GapReason::SourceChanged, |submission| {
            selected.contains(&submission.id)
        });
        self.outcomes.extend(cancelled);
        self.check_fault("delete")?;
        // The pre-upgrade copy holds what is about to go; none outlives a forget. A forget that
        // matches nothing has nothing to purge from it, so the copy keeps its own expiry.
        let matched = forget_matches(count, gaps, !selected.is_empty());
        let now = canonical(&self.now())?;
        drop_pre_upgrade_copy(&self.directory, (!matched).then_some(now.as_str()))?;
        let params: Vec<_> = values.iter().map(|v| Param::Text(v)).collect();
        transaction(&self.db, || {
            let has_sessions = self.db.scalar(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('sessions','session_links')",
                &[],
            )? == Cell::Integer(2);
            if has_sessions && matches!(scope, Forget::Item { .. }) {
                // Deleting an onboard Task Brief must also forget all linked child scene/frame observations.
                self.db.execute(
                    "DELETE FROM observations WHERE workspace_id=?1 AND observation_id IN (SELECT l.item_id FROM session_links l JOIN sessions s USING(session_id) WHERE s.workspace_id=?1 AND s.brief_item_id=?2 AND l.item_id IS NOT NULL)",
                    &params,
                )?;
            }
            self.db.execute(
                &format!("DELETE FROM observations WHERE {predicate}"),
                &params,
            )?;
            if matches!(scope, Forget::All) {
                self.db.execute("DELETE FROM coverage_gaps", &[])?;
                if self.db.scalar(
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='sessions'",
                    &[],
                )? == Cell::Integer(1)
                {
                    self.db.execute("DELETE FROM sessions", &[])?;
                }
            }
            collect_orphans(&self.db)
        })?;
        self.invalidate_vectors();
        if matches!(scope, Forget::All) {
            self.pending_gaps.clear();
        }
        // Logical deletion has committed even if an external reader pins the WAL.
        let _ = self.checkpoint();
        Ok((count, gaps))
    }

    /// Whether this handle deleted the pre-upgrade copy since it took the writer lock (its open's
    /// expiry, or a forget), or since the last call: the copy was there then and is gone now.
    /// Only a writer holding the lock deletes it, so this is never another writer's delete
    /// (BRA-187, George's #149 gate: "Also deleted the pre-upgrade copy." is always true).
    pub fn pre_upgrade_copy_dropped(&mut self) -> bool {
        let present = fs::symlink_metadata(self.directory.join("journal.pre-upgrade.db")).is_ok();
        let dropped = self.copy_seen && !present;
        self.copy_seen = present;
        dropped
    }

    pub fn expire(&mut self, now: &str) -> Result<(), String> {
        let result = self
            .expire_inner(now)
            .and(drop_pre_upgrade_copy(&self.directory, Some(now)));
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
        expire_due(&self.db, &self.directory, &now)?;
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

impl Snapshot {
    pub fn workspaces(&self) -> Result<Vec<String>, String> {
        let rows = self.db.query("SELECT workspace_id FROM workspaces", &[])?;
        rows.iter()
            .map(|row| text(&row[0]).map(str::to_owned))
            .collect()
    }

    /// How many items and coverage gaps `forget` would delete, with the items' first and last
    /// capture times (wall start, canonical). Rows already due to expire are left out: the real
    /// forget's open deletes them first.
    pub fn preview_forget(
        &self,
        scope: &Forget,
    ) -> Result<(u64, u64, Option<String>, Option<String>), String> {
        let now = self.now()?;
        let (predicate, values) = forget_predicate(scope)?;
        let mut params: Vec<_> = values.iter().map(|v| Param::Text(v)).collect();
        params.push(Param::Text(&now));
        let has_sessions = self.db.scalar(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('sessions','session_links')",
            &[],
        )? == Cell::Integer(2);
        let where_clause = if has_sessions && matches!(scope, Forget::Item { .. }) {
            format!(
                "(({predicate}) OR (workspace_id=?1 AND observation_id IN (SELECT l.item_id FROM session_links l JOIN sessions s USING(session_id) WHERE s.workspace_id=?1 AND s.brief_item_id=?2 AND l.item_id IS NOT NULL)))"
            )
        } else {
            format!("({predicate})")
        };
        let sql = format!(
            "SELECT count(*),min(wall_start_utc),max(wall_start_utc) FROM observations WHERE {where_clause} AND NOT EXISTS(SELECT 1 FROM observation_expiry e WHERE e.observation_id=observations.observation_id AND e.expires_at_utc<=?{})",
            params.len()
        );
        let rows = self.db.query(&sql, &params)?;
        let at = |cell: &Cell| match cell {
            Cell::Text(at) => Some(at.clone()),
            _ => None,
        };
        let row = rows.first().ok_or("journal_read_failed")?;
        let gaps = forget_gaps(&self.db, scope, Some(&now))?;
        Ok((
            integer(row[0].clone())? as u64,
            gaps,
            at(&row[1]),
            at(&row[2]),
        ))
    }

    /// Whether the forget of `items` and `gaps` (as previewed) leaves no pre-upgrade copy where
    /// one exists now. A forget that matches anything drops it. The snapshot holds the writer
    /// lock, so no submission is in flight to match. An open that upgrades the store always
    /// leaves a copy, fresh or kept and restamped. Otherwise the open expires as
    /// `Journal::expire` does: rows (records or gaps) due take the copy with them, and so does
    /// the copy's own expiry unless an upgrade marker restamps it.
    pub fn forget_drops_copy(&self, items: u64, gaps: u64) -> Result<bool, String> {
        let copy = self.directory.join("journal.pre-upgrade.db");
        if fs::symlink_metadata(&copy).is_err() {
            return Ok(false);
        }
        let matched = forget_matches(items, gaps, false);
        let version = self.db.scalar(
            "SELECT value FROM schema_meta WHERE key='schema_version'",
            &[],
        )?;
        if self.db.legacy_key() || !indexed_store(&version)? {
            return Ok(matched);
        }
        let now = self.now()?;
        let (records, due_gaps) = expired(&self.db, &now)?;
        Ok(matched
            || records
            || due_gaps
            || !upgrading(&self.directory) && copy_expired(&copy, &now)?)
    }

    fn now(&self) -> Result<String, String> {
        canonical(&wall_utc(self.clock.wall_ns()))
    }
}

/// Whether a forget matches anything, and so deletes the pre-upgrade copy first: a stored item,
/// a stored coverage gap, or an in-flight submission. The forget and its dry run both decide
/// with this.
fn forget_matches(items: u64, gaps: u64, pending: bool) -> bool {
    items > 0 || gaps > 0 || pending
}

/// How many coverage gaps a forget of `scope` deletes: every one for `--all`, none otherwise.
/// With `due`, the gaps expiry at `due` deletes first are left out.
fn forget_gaps(db: &Connection, scope: &Forget, due: Option<&str>) -> Result<u64, String> {
    if !matches!(scope, Forget::All) {
        return Ok(0);
    }
    let before = due.map(|now| expiry(now, -7)).transpose()?;
    let gaps = match &before {
        Some(before) => db.scalar(
            "SELECT count(*) FROM coverage_gaps WHERE wall_end_utc>?1",
            &[Param::Text(before)],
        )?,
        None => db.scalar("SELECT count(*) FROM coverage_gaps", &[])?,
    };
    Ok(integer(gaps)? as u64)
}

/// What expiry deletes at `now` (canonical): (records, coverage gaps). Every format this build
/// opens has these tables and columns (format 2 differs only in `sources` and
/// `coverage_gaps.feeder`), so it also runs on the old store before an upgrade copies it.
pub(super) fn expired(db: &Connection, now: &str) -> Result<(bool, bool), String> {
    let mut records = db.scalar(
        "SELECT EXISTS(SELECT 1 FROM observation_payloads WHERE expires_at_utc<=?1) OR EXISTS(SELECT 1 FROM observation_expiry WHERE expires_at_utc<=?1)",
        &[Param::Text(now)],
    )? != Cell::Integer(0);
    let seven_days_ago = expiry(now, -7)?;
    if !records
        && db.scalar(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='session_frames'",
            &[],
        )? == Cell::Integer(1)
    {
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

/// What expiry does once rows are due: the copy first, then the DELETE. Shared by every
/// open and by the read commands (BRA-187).
pub(super) fn expire_due(db: &Connection, directory: &Path, now: &str) -> Result<(), String> {
    // Expired rows (records or gaps) must not live on in the pre-upgrade copy: it goes first,
    // as in forget, so a copy that cannot be removed deletes nothing and the next expire
    // retries both. The journal is open, so its store is at the current format and no
    // upgrade is genuinely mid-flight; a leftover upgrade marker does not keep the copy here.
    // An open that ran an upgrade step never gets here with rows due: upgrade_store expired
    // them first and dropped any older copy that held them. Every other copy predates this
    // expiry, so it goes, even on a later open that only removes a stuck marker.
    drop_pre_upgrade_copy(directory, None)?;
    delete_expired(db, now)
}

/// The expiry DELETE, in its own transaction; secure_delete scrubs the freed pages.
pub(super) fn delete_expired(db: &Connection, now: &str) -> Result<(), String> {
    let gaps_before = expiry(now, -7)?;
    transaction(db, || {
        db.execute(
            "DELETE FROM observation_payloads WHERE expires_at_utc<=?1",
            &[Param::Text(now)],
        )?;
        #[cfg(test)]
        tests::rekey::expire_fault()?;
        db.execute("DELETE FROM observations WHERE observation_id IN (SELECT observation_id FROM observation_expiry WHERE expires_at_utc<=?1)", &[Param::Text(now)])?;
        db.execute(
            "DELETE FROM coverage_gaps WHERE wall_end_utc<=?1",
            &[Param::Text(&gaps_before)],
        )?;
        if db.scalar(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='session_frames'",
            &[],
        )? == Cell::Integer(1)
        {
            // Enforce fatfish's 7-day image retention rule on cold session_frames PNGs.
            db.execute(
                "DELETE FROM session_frames WHERE created_at<=?1",
                &[Param::Text(&gaps_before)],
            )?;
        }
        collect_orphans(db)
    })
}

fn indexed_store(version: &Cell) -> Result<bool, String> {
    match version {
        Cell::Text(stored) => Ok(stored != "2" && stored != "3"),
        _ => Err("journal_column_type".into()),
    }
}

fn collect_orphans(db: &Connection) -> Result<(), String> {
    // Formats 2, 3 and 4 have no embedding table. Expiry runs before the
    // format-5 step, so the DELETE is only there once the table exists.
    if db.scalar(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='embedding'",
        &[],
    )? == Cell::Integer(1)
    {
        db.execute("DELETE FROM embedding WHERE NOT EXISTS(SELECT 1 FROM observation_payloads r WHERE r.payload_id=embedding.payload_id)", &[])?;
    }
    db.execute("DELETE FROM text_search WHERE payload_id IN (SELECT p.payload_id FROM payloads p WHERE NOT EXISTS(SELECT 1 FROM observation_payloads r WHERE r.payload_id=p.payload_id))", &[])?;
    db.execute("DELETE FROM payloads WHERE NOT EXISTS(SELECT 1 FROM observation_payloads r WHERE r.payload_id=payloads.payload_id)", &[])?;
    if db.scalar(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='sessions'",
        &[],
    )? == Cell::Integer(1)
    {
        db.execute(
            "DELETE FROM sessions WHERE brief_item_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM observations o WHERE o.observation_id=sessions.brief_item_id)",
            &[],
        )?;
    }
    db.execute(
        "UPDATE journal_maintenance SET cleanup_pending=1 WHERE singleton=1",
        &[],
    )
}

/// `?4` is the canonical `since` ('' for none), `?5` a JSON array of feeders ('[]' for all).
macro_rules! filter {
    () => {
        "o.wall_start_utc>=?4 AND (?5='[]' OR json_extract(o.envelope_json,'$.source.agent.feeder') IN (SELECT value FROM json_each(?5)))"
    };
}

// Format 4/5: observations_by_scope_time is (workspace, wall_start, device_sequence), so
// ORDER BY wall time does not sort. INDEXED BY keeps that walk whether `since` is set
// (range) or empty (whole workspace, still wall order). CROSS JOIN keeps o ahead of
// expiry. Plan pinned by journal::tests::plans.
// ?1 workspace, ?2 limit, ?3 now, ?4 since, ?5 feeders.
pub(super) const RECENT_SQL: &str = concat!(
    "SELECT envelope_json FROM observations o INDEXED BY observations_by_scope_time CROSS JOIN observation_expiry e USING(observation_id) WHERE o.workspace_id=?1 AND e.expires_at_utc>?3 AND ",
    filter!(),
    " ORDER BY o.wall_start_utc DESC, o.device_sequence DESC LIMIT ?2"
);
// Same statement; kept so recent_sql can name the since path.
pub(super) const RECENT_SINCE_SQL: &str = RECENT_SQL;
const RECENT_LEGACY_SQL: &str = concat!(
    "SELECT envelope_json FROM observations o CROSS JOIN observation_expiry e USING(observation_id) WHERE o.workspace_id=?1 AND e.expires_at_utc>?3 AND ",
    filter!(),
    " ORDER BY o.wall_start_utc DESC, o.device_sequence DESC LIMIT ?2"
);

// CROSS JOIN fixes the join order (SQLite never reorders it): FTS matches drive, every other
// table is a keyed lookup, and the feeder filter's json_each is the only other scan. The
// planner's own order scanned the workspace first. Plans pinned by journal::tests::plans.
// One text payload per observation, so the join does not repeat a row.
// Rank: best bm25 (SQLite's score is lower for a closer match), then newest captured,
// then device_sequence, then id (BRA-241).
// ?1 query, ?2 workspace, ?3 now, ?4 since, ?5 feeders. Search passes the limit as ?6.
macro_rules! ranked_match {
    ($limit:literal) => {
        concat!(
            "SELECT o.envelope_json FROM text_search f CROSS JOIN observation_payloads r ON r.payload_id=f.payload_id AND r.workspace_id=f.workspace_id AND r.modality='text' CROSS JOIN observations o ON o.observation_id=r.observation_id AND o.workspace_id=r.workspace_id CROSS JOIN observation_expiry e ON e.observation_id=o.observation_id WHERE text_search MATCH ?1 AND o.workspace_id=?2 AND f.workspace_id=?2 AND r.expires_at_utc>?3 AND e.expires_at_utc>?3 AND ",
            filter!(),
            " ORDER BY bm25(text_search),o.wall_start_utc DESC,o.device_sequence DESC,o.observation_id LIMIT ",
            $limit
        )
    };
}
// Search ANDs its terms.
pub(super) const SEARCH_SQL: &str = ranked_match!("?6");
// Context ORs its terms (BRA-193: the planner's own order was quadratic).
pub(super) const CONTEXT_SQL: &str = ranked_match!("101");
/// What `context` uses of the 101 rows it reads; the 101st only says there are more.
const CONTEXT_ROWS: i64 = 100;
// observations_by_source_locator covers locator, wall_start_utc and observation_id.
// The primary key is TEXT, not the rowid, so omitting observation_id reads every
// envelope. Expiry is a keyed lookup. Plan pinned by journal::tests::plans.
// ?1 source, ?2 workspace, ?3 now.
pub(super) const ACTIVITY_SQL: &str = "SELECT max(o.wall_start_utc),count(DISTINCT o.locator) FROM observations o INDEXED BY observations_by_source_locator CROSS JOIN observation_expiry e USING(observation_id) WHERE o.source_id=?1 AND o.workspace_id=?2 AND e.expires_at_utc>?3";
/// Format 2 and 3: the locator still lives only in the envelope.
const ACTIVITY_LEGACY_SQL: &str = "SELECT max(o.wall_start_utc),count(DISTINCT json_extract(o.envelope_json,'$.item.locator')) FROM observations o CROSS JOIN observation_expiry e USING(observation_id) WHERE o.source_id=?1 AND o.workspace_id=?2 AND e.expires_at_utc>?3";
// Rate-limited points kept 7 days: a scan of a handful of rows. Plan pinned.
// ?1 the oldest wall end expiry keeps.
pub(super) const GAPS_SQL: &str = "SELECT gap_id,wall_start_utc,wall_end_utc,reason,feeder FROM coverage_gaps WHERE wall_end_utc>?1 ORDER BY wall_start_utc,gap_id";
const GAPS_FORMAT_2_SQL: &str = "SELECT gap_id,wall_start_utc,wall_end_utc,reason,NULL FROM coverage_gaps WHERE wall_end_utc>?1 ORDER BY wall_start_utc,gap_id";
// This observation's refs drive and payloads are looked up by key, never scanned by workspace.
// ?1 observation id, ?2 workspace, ?3 now.
pub(super) const READ_RECORD_SQL: &str = "SELECT p.modality,p.data FROM observation_payloads r CROSS JOIN payloads p ON p.payload_id=r.payload_id AND p.workspace_id=r.workspace_id AND p.modality=r.modality WHERE r.observation_id=?1 AND r.workspace_id=?2 AND r.expires_at_utc>?3";

pub(super) fn filter_params(filter: &Filter) -> Result<(String, String), String> {
    let since = filter.since.as_deref().map(canonical).transpose()?;
    let feeders = serde_json::to_string(&filter.feeders).map_err(|_| "read_filter_invalid")?;
    Ok((since.unwrap_or_default(), feeders))
}

/// At most `max` bytes: longer text is cut on a UTF-8 boundary and ends in ASCII "...".
/// Under 3 bytes there is room for dots only.
pub fn snippet(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    if max < 3 {
        return ".".repeat(max);
    }
    let mut end = max.saturating_sub(3);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &text[..end])
}

fn read_limit(limit: usize) -> Result<i64, String> {
    if (1..=100).contains(&limit) {
        Ok(limit as i64)
    } else {
        Err("inspector_limit_invalid".into())
    }
}

/// `join` is `" AND "` for search and `" OR "` for context.
/// `None` when every token is punctuation: there is nothing to match.
fn keyword_query(query: &str, join: &str) -> Result<Option<Zeroizing<String>>, String> {
    let terms: Vec<_> = query.split_whitespace().collect();
    if query.len() > 512
        || terms.is_empty()
        || terms.len() > 8
        || query.chars().any(char::is_control)
    {
        return Err("inspector_query_invalid".into());
    }
    // Quoted phrase plus a prefix star. Doubled quotes keep operators inert.
    let mut expression = Zeroizing::new(String::new());
    for term in terms {
        if !term.chars().any(char::is_alphanumeric) {
            continue;
        }
        if !expression.is_empty() {
            expression.push_str(join);
        }
        expression.push('"');
        for ch in term.chars() {
            expression.push(ch);
            if ch == '"' {
                expression.push(ch);
            }
        }
        expression.push('"');
        expression.push('*');
    }
    Ok((!expression.is_empty()).then_some(expression))
}

fn forget_predicate(scope: &Forget) -> Result<(&'static str, Vec<String>), String> {
    Ok(match scope {
        Forget::Period {
            workspace,
            start_utc,
            end_utc,
        } => {
            let start = canonical(start_utc)?;
            let end = canonical(end_utc)?;
            if start >= end {
                return Err("forget_time_range_invalid".into());
            }
            (
                "workspace_id=?1 AND min(wall_start_utc,wall_end_utc)<?3 AND max(wall_start_utc,wall_end_utc)>=?2",
                vec![workspace.as_str().into(), start, end],
            )
        }
        Forget::Source { workspace, source } => (
            "workspace_id=?1 AND source_id=?2",
            vec![workspace.as_str().into(), source.as_str().into()],
        ),
        Forget::Workspace(workspace) => ("workspace_id=?1", vec![workspace.as_str().into()]),
        Forget::Item {
            workspace,
            observation_id,
        } => (
            "workspace_id=?1 AND observation_id=?2",
            vec![workspace.as_str().into(), observation_id.clone()],
        ),
        Forget::Ref {
            workspace,
            reference,
        } => (
            "workspace_id=?1 AND (json_extract(envelope_json,'$.item.ref')=?2 OR (substr(?2,1,8)='onboard:' AND substr(json_extract(envelope_json,'$.item.ref'),1,length(?2)+1)=?2||':'))",
            vec![workspace.as_str().into(), reference.clone()],
        ),
        Forget::All => ("1", vec![]),
    })
}

fn forget_matches_submission(
    scope: &Forget,
    values: &[String],
    submission: &JournalSubmission,
) -> Result<bool, String> {
    Ok(match scope {
        Forget::Period { workspace, .. } => {
            if submission.workspace != *workspace {
                return Ok(false);
            }
            let start = canonical(&submission.wall_start_utc)?;
            let end = canonical(&submission.wall_end_utc)?;
            std::cmp::min(&start, &end) < &values[2] && std::cmp::max(&start, &end) >= &values[1]
        }
        Forget::Source { workspace, source } => {
            submission.workspace == *workspace && submission.source == *source
        }
        Forget::Workspace(workspace) => submission.workspace == *workspace,
        // A pending submission has no observation id yet.
        Forget::Item { .. } => false,
        Forget::Ref {
            workspace,
            reference,
        } => {
            submission.workspace == *workspace
                && submission.metadata["item"]["ref"]
                    .as_str()
                    .is_some_and(|r| {
                        r == reference
                            || (reference.starts_with("onboard:")
                                && r.starts_with(&format!("{reference}:")))
                    })
        }
        Forget::All => true,
    })
}
