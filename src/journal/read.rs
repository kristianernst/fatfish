use super::compact::{self, stored};
use super::*;

impl Journal {
    pub(super) fn format_version(&self) -> Result<u32, String> {
        format_version_of(&self.db)
    }

    pub fn inspect(&self, workspace: &WorkspaceId) -> Result<Inspection, String> {
        let now = canonical(&self.now())?;
        let params = [Param::Text(workspace.as_str()), Param::Text(&now)];
        let v6 = self.format_version()? >= 6;
        let (oldest_sql, count_sql, payloads_sql) = if v6 {
            (
                "SELECT min(o.wall_start_utc) FROM observations o WHERE o.workspace_id=?1 AND o.expires_at_utc>?2 AND EXISTS(SELECT 1 FROM observation_payloads p WHERE p.observation_id=o.observation_id AND p.expires_at_utc>?2)",
                "SELECT count(*) FROM observations o WHERE o.workspace_id=?1 AND o.expires_at_utc>?2",
                "SELECT modality,count(*),sum(encoded_bytes) FROM payloads p WHERE workspace_id=?1 AND EXISTS(SELECT 1 FROM observation_payloads r JOIN observations o ON o.observation_id=r.observation_id WHERE r.payload_id=p.payload_id AND r.expires_at_utc>?2 AND o.expires_at_utc>?2) GROUP BY modality",
            )
        } else {
            (
                "SELECT min(o.wall_start_utc) FROM observations o JOIN observation_expiry e USING(observation_id) WHERE o.workspace_id=?1 AND e.expires_at_utc>?2 AND EXISTS(SELECT 1 FROM observation_payloads p WHERE p.observation_id=o.observation_id AND p.expires_at_utc>?2)",
                "SELECT count(*) FROM observations o JOIN observation_expiry e USING(observation_id) WHERE o.workspace_id=?1 AND e.expires_at_utc>?2",
                "SELECT modality,count(*),sum(encoded_bytes) FROM payloads p WHERE workspace_id=?1 AND EXISTS(SELECT 1 FROM observation_payloads r JOIN observation_expiry e USING(observation_id) WHERE r.payload_id=p.payload_id AND r.expires_at_utc>?2 AND e.expires_at_utc>?2) GROUP BY modality",
            )
        };
        let oldest = self.db.scalar(oldest_sql, &params)?;
        let mut report = Inspection {
            observations: integer(self.db.scalar(count_sql, &params)?)? as u64,
            text_payloads: 0,
            image_payloads: 0,
            text_bytes: 0,
            image_bytes: 0,
            oldest_evidence_utc: match oldest {
                Cell::Text(s) => Some(s),
                _ => None,
            },
            directory_bytes: directory_bytes(&self.directory)?,
            cleanup_pending: self.maintenance_failed
                || self.db.scalar(
                    "SELECT cleanup_pending FROM journal_maintenance WHERE singleton=1",
                    &[],
                )? != Cell::Integer(0),
            paused: self.paused,
            upgrade_marker_stuck: upgrading(&self.directory),
        };
        let rows = self.db.query(payloads_sql, &params)?;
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

    /// Format 4–6 walk captured time (`wall_start_utc`), newest first (BRA-241).
    /// Format 6 reads denormalized `feeder` and `expires_at_utc` without joining `observation_expiry`.
    /// Formats 2 and 3 have no wall index; reads do not migrate.
    pub(super) fn recent_sql(&self, since: Option<&str>) -> Result<&'static str, String> {
        let version = self.format_version()?;
        Ok(if version >= 6 && since.is_none() {
            RECENT_SQL
        } else if version >= 6 {
            RECENT_SINCE_SQL
        } else if version >= 4 {
            RECENT_V4_SQL
        } else {
            RECENT_LEGACY_SQL
        })
    }

    pub(super) fn search_sql(&self) -> Result<&'static str, String> {
        Ok(if self.format_version()? >= 6 {
            SEARCH_SQL
        } else {
            SEARCH_LEGACY_SQL
        })
    }

    pub(super) fn context_sql(&self) -> Result<&'static str, String> {
        Ok(if self.format_version()? >= 6 {
            CONTEXT_SQL
        } else {
            CONTEXT_LEGACY_SQL
        })
    }

    pub fn recent(
        &self,
        workspace: &WorkspaceId,
        filter: &Filter,
        limit: usize,
    ) -> Result<Vec<Record>, String> {
        self.recent_with_limit(workspace, filter, read_limit(limit)?)
    }

    pub(crate) fn recent_for_moments(
        &self,
        workspace: &WorkspaceId,
        filter: &Filter,
        limit: usize,
    ) -> Result<Vec<Record>, String> {
        if !(1..=400).contains(&limit) {
            return Err("inspector_limit_invalid".into());
        }
        self.recent_with_limit(workspace, filter, limit as i64)
    }

    fn recent_with_limit(
        &self,
        workspace: &WorkspaceId,
        filter: &Filter,
        limit: i64,
    ) -> Result<Vec<Record>, String> {
        let (since, feeders) = filter_params(filter)?;
        let now = canonical(&self.now())?;
        let rows = Zeroizing::new(self.db.query(
            self.recent_sql((!since.is_empty()).then_some(since.as_str()))?,
            &[
                Param::Text(workspace.as_str()),
                Param::Integer(limit),
                Param::Text(&now),
                Param::Text(&since),
                Param::Text(&feeders),
            ],
        )?);
        self.read_records(workspace, &rows, &now)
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
        let rows = self.ranked(
            self.search_sql()?,
            &[
                Param::Text(&fts),
                Param::Text(workspace.as_str()),
                Param::Text(&now),
                Param::Text(&since),
                Param::Text(&feeders),
                Param::Integer(limit),
            ],
            limit,
        )?;
        self.read_records(workspace, &rows, &now)
    }

    /// A `ranked_match!` query for `limit` rows: its params, then the cut. Joins only the
    /// matches scoring at or better than the `CUT_PER_ROW * limit`-th best (ties included).
    /// If filters leave fewer than `limit` of those, it runs uncut. Any cut gives the same
    /// rows: everything it leaves out ranks below everything it keeps.
    pub(super) fn ranked(
        &self,
        sql: &str,
        params: &[Param<'_>],
        limit: i64,
    ) -> Result<Zeroizing<Vec<Vec<Cell>>>, String> {
        let run = |cut: &str| {
            let mut all = params.to_vec();
            all.push(Param::Text(cut));
            self.db.query(sql, &all).map(Zeroizing::new)
        };
        let nth = limit.saturating_mul(CUT_PER_ROW) - 1;
        // 17 significant digits round-trip a double exactly.
        let score = self.db.query(
            "SELECT printf('%!.17g',bm25(text_search)) FROM text_search WHERE text_search MATCH ?1 AND workspace_id=?2 ORDER BY bm25(text_search) LIMIT 1 OFFSET ?3",
            &[params[0], params[1], Param::Integer(nth)],
        )?;
        if let Some(Cell::Text(score)) = score.first().and_then(|row| row.first()) {
            let rows = run(score)?;
            if rows.len() as i64 >= limit {
                return Ok(rows);
            }
        }
        run(UNCUT)
    }

    /// One item by its observation id (the primary key), unless it is due to expire.
    pub fn item(&self, workspace: &WorkspaceId, id: &str) -> Result<Option<Record>, String> {
        let sql = if self.format_version()? >= 6 {
            ITEM_SQL
        } else {
            ITEM_LEGACY_SQL
        };
        let now = canonical(&self.now())?;
        let rows = Zeroizing::new(self.db.query(
            sql,
            &[
                Param::Text(id),
                Param::Text(workspace.as_str()),
                Param::Text(&now),
            ],
        )?);
        rows.first()
            .map(|row| self.read_record(workspace, row, &now))
            .transpose()
    }

    /// One live retained image payload for `id`, if the observation exists and its image
    /// has not expired or been evicted.
    pub fn item_image(
        &self,
        workspace: &WorkspaceId,
        id: &str,
    ) -> Result<Option<StoredImage>, String> {
        let now = canonical(&self.now())?;
        let mut rows = Zeroizing::new(self.db.query(
            "SELECT p.encoding, p.data, o.envelope_json \
             FROM observations o \
             CROSS JOIN observation_expiry e USING(observation_id) \
             CROSS JOIN observation_payloads r ON r.observation_id=o.observation_id AND r.workspace_id=o.workspace_id AND r.modality='image' \
             CROSS JOIN payloads p ON p.payload_id=r.payload_id AND p.workspace_id=r.workspace_id AND p.modality='image' \
             WHERE o.observation_id=?1 AND o.workspace_id=?2 AND e.expires_at_utc>?3 AND r.expires_at_utc>?3",
            &[
                Param::Text(id),
                Param::Text(workspace.as_str()),
                Param::Text(&now),
            ],
        )?);
        let Some(row) = rows.first_mut() else {
            return Ok(None);
        };
        let encoding = text(&row[0])?.to_owned();
        let Cell::Blob(raw) = &mut row[1] else {
            return Err("journal_payload_type".into());
        };
        let bytes = Zeroizing::new(std::mem::take(raw));
        let envelope = model::SensitiveJson(
            serde_json::from_str(text(&row[2])?).map_err(|_| "journal_envelope_invalid")?,
        );
        let rep = envelope.0["representations"]
            .as_array()
            .and_then(|rs| rs.iter().find(|r| r["kind"] == "image"))
            .ok_or("journal_envelope_invalid")?;
        let width = rep["stored_width"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or("journal_envelope_invalid")?;
        let height = rep["stored_height"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or("journal_envelope_invalid")?;
        Ok(Some(StoredImage {
            observation_id: id.to_owned(),
            encoding,
            width,
            height,
            bytes,
        }))
    }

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

    /// Enforces Carbon's rolling image ring cap (`512 MiB` default) over unpinned live image
    /// payloads. Drops ONLY the `image` payload link (and orphaned blob) plus any materialized
    /// `<views_dir>/<id>.*` file, keeping the observation and its text intact (`image_availability = "expired"`).
    pub fn evict_image_ring(&mut self, cap_bytes: u64) -> Result<Vec<String>, String> {
        let now = canonical(&self.now())?;
        let has_meta = self.db.scalar(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='appshot_meta'",
            &[],
        )? == Cell::Integer(1);
        let quick_sql = "SELECT COALESCE(SUM(p.encoded_bytes), 0) FROM payloads p \
             WHERE p.modality='image' \
             AND EXISTS(SELECT 1 FROM observation_payloads r WHERE r.payload_id=p.payload_id AND r.modality='image' AND r.expires_at_utc>?1)";
        let total = integer(self.db.scalar(quick_sql, &[Param::Text(&now)])?)? as u64;
        if total <= cap_bytes {
            return Ok(Vec::new());
        }
        let rows_sql = if has_meta {
            "SELECT r.observation_id, r.payload_id, p.encoded_bytes, o.wall_start_utc, COALESCE(m.pinned, 0), m.tiled_dhash \
             FROM observation_payloads r \
             JOIN payloads p ON p.payload_id=r.payload_id AND p.workspace_id=r.workspace_id AND p.modality='image' \
             JOIN observations o ON o.observation_id=r.observation_id AND o.workspace_id=r.workspace_id \
             LEFT JOIN appshot_meta m ON m.observation_id=r.observation_id \
             WHERE r.modality='image' AND r.expires_at_utc>?1 \
             ORDER BY o.wall_start_utc ASC, o.device_sequence ASC"
        } else {
            "SELECT r.observation_id, r.payload_id, p.encoded_bytes, o.wall_start_utc, 0, NULL \
             FROM observation_payloads r \
             JOIN payloads p ON p.payload_id=r.payload_id AND p.workspace_id=r.workspace_id AND p.modality='image' \
             JOIN observations o ON o.observation_id=r.observation_id AND o.workspace_id=r.workspace_id \
             WHERE r.modality='image' AND r.expires_at_utc>?1 \
             ORDER BY o.wall_start_utc ASC, o.device_sequence ASC"
        };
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

    /// Retained items matching `ids`, in caller order (duplicates deduplicated, missing ids omitted).
    pub fn items(&self, workspace: &WorkspaceId, ids: &[&str]) -> Result<Vec<Record>, String> {
        let mut unique = Vec::with_capacity(ids.len());
        let mut seen = std::collections::BTreeSet::new();
        for &id in ids {
            if seen.insert(id) {
                unique.push(id);
            }
        }
        if unique.is_empty() {
            return Ok(Vec::new());
        }
        if unique.len() == 1 {
            return Ok(self.item(workspace, unique[0])?.into_iter().collect());
        }
        let now = canonical(&self.now())?;
        let mut by_id: BTreeMap<String, Vec<Cell>> = BTreeMap::new();
        for chunk in unique.chunks(READ_BATCH_CHUNK) {
            let encoded = serde_json::to_string(chunk).map_err(|_| "journal_read_failed")?;
            let rows = Zeroizing::new(self.db.query(
                ITEMS_SQL,
                &[
                    Param::Text(workspace.as_str()),
                    Param::Text(&now),
                    Param::Text(&encoded),
                ],
            )?);
            for row in rows.iter() {
                if row.len() < 2 {
                    return Err("journal_read_failed".into());
                }
                by_id.insert(text(&row[1])?.to_owned(), row.clone());
            }
        }
        let ordered: Zeroizing<Vec<Vec<Cell>>> =
            Zeroizing::new(unique.iter().filter_map(|id| by_id.remove(*id)).collect());
        self.read_records(workspace, &ordered, &now)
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
                std::mem::take(&mut *self.ranked(
                    self.context_sql()?,
                    &[
                        Param::Text(&expr),
                        Param::Text(workspace.as_str()),
                        Param::Text(&now),
                        Param::Text(&since),
                        Param::Text(&feeders),
                    ],
                    CONTEXT_ROWS + 1,
                )?)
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
        let kept = &rows[..rows.len().min(CONTEXT_ROWS as usize)];
        Ok((self.read_records(workspace, kept, &now)?, more))
    }

    /// Oldest retained observation with at least one retained payload (wall start, canonical).
    pub fn oldest_evidence(&self, workspace: &WorkspaceId) -> Result<Option<String>, String> {
        let now = canonical(&self.now())?;
        let cell = self.db.scalar(
            OLDEST_EVIDENCE_SQL,
            &[Param::Text(workspace.as_str()), Param::Text(&now)],
        )?;
        Ok(match cell {
            Cell::Text(at) => Some(at),
            _ => None,
        })
    }

    /// Newest retained observation for one source, or any source in the workspace.
    pub fn latest_event(
        &self,
        workspace: &WorkspaceId,
        source: Option<&SourceId>,
    ) -> Result<Option<String>, String> {
        let now = canonical(&self.now())?;
        let cell = match source {
            Some(source) => self.db.scalar(
                LATEST_SOURCE_EVENT_SQL,
                &[
                    Param::Text(source.as_str()),
                    Param::Text(workspace.as_str()),
                    Param::Text(&now),
                ],
            )?,
            None => self.db.scalar(
                LATEST_WORKSPACE_EVENT_SQL,
                &[Param::Text(workspace.as_str()), Param::Text(&now)],
            )?,
        };
        Ok(match cell {
            Cell::Text(at) => Some(at),
            _ => None,
        })
    }

    /// A source's newest retained item (wall start, canonical) and how many distinct
    /// locators its retained items carry.
    pub fn activity(
        &self,
        workspace: &WorkspaceId,
        source: &SourceId,
    ) -> Result<(Option<String>, u64), String> {
        let now = canonical(&self.now())?;
        let (indexed, fast) = self.activity_mode(&now)?;
        self.activity_with(workspace, source, &now, indexed, fast)
    }

    /// Batched `activity()` across multiple sources: checks `schema_version` and
    /// `observation_expiry` once for the whole set instead of once per source.
    pub fn activities(
        &self,
        workspace: &WorkspaceId,
        sources: &[SourceId],
    ) -> Result<Vec<(Option<String>, u64)>, String> {
        let now = canonical(&self.now())?;
        let (indexed, fast) = self.activity_mode(&now)?;
        sources
            .iter()
            .map(|source| self.activity_with(workspace, source, &now, indexed, fast))
            .collect()
    }

    fn activity_mode(&self, now: &str) -> Result<(bool, bool), String> {
        // Format 2 and 3 have no locator column. Reads do not migrate, so they
        // still count from the envelope; a writer open runs the schema steps first.
        let indexed = self.format_version()? >= 4;
        // Only observation expiry affects `observations`: gap-only expiry does not disable
        // the covering-index skip-scan.
        let fast = indexed && !has_expired_observations(&self.db, now)?;
        Ok((indexed, fast))
    }

    fn activity_with(
        &self,
        workspace: &WorkspaceId,
        source: &SourceId,
        now: &str,
        indexed: bool,
        fast: bool,
    ) -> Result<(Option<String>, u64), String> {
        // When no observation is due to expire, skip-scan the covering indexes: 1 seek for
        // max(wall_start_utc) and D+1 seeks for count(DISTINCT locator) instead of scanning
        // every row. Fall back to ACTIVITY_SQL when expired observations remain so expiry
        // filtering stays exact.
        if fast {
            let params = [
                Param::Text(source.as_str()),
                Param::Text(workspace.as_str()),
            ];
            let last = match self.db.scalar(ACTIVITY_LAST_SQL, &params)? {
                Cell::Text(at) => Some(at),
                _ => None,
            };
            if last.is_none() {
                return Ok((None, 0));
            }
            let locators = integer(self.db.scalar(ACTIVITY_LOCATORS_SQL, &params)?)? as u64;
            return Ok((last, locators));
        }
        let params = [
            Param::Text(source.as_str()),
            Param::Text(workspace.as_str()),
            Param::Text(now),
        ];
        // Format 6 covers locator, wall_start_utc and expires_at_utc in one index scan.
        // Formats 4–5 join observation_expiry; formats 2–3 extract locator from the envelope.
        let sql = if indexed {
            match self.format_version()? {
                6.. => ACTIVITY_SQL,
                _ => ACTIVITY_V4_SQL,
            }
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

    /// From a `stored!()` row (formats 2–6).
    fn read_record(
        &self,
        workspace: &WorkspaceId,
        row: &[Cell],
        now: &str,
    ) -> Result<Record, String> {
        let (id, mut record) = parse_row(row)?;
        let mut rows = Zeroizing::new(self.db.query(
            READ_RECORD_SQL,
            &[
                Param::Text(&id),
                Param::Text(workspace.as_str()),
                Param::Text(now),
            ],
        )?);
        for row in rows.iter_mut() {
            let [modality, data] = row.as_mut_slice() else {
                return Err("journal_read_failed".into());
            };
            apply_payload(&mut record, modality, data)?;
        }
        Ok(record)
    }

    fn read_records(
        &self,
        workspace: &WorkspaceId,
        stored_rows: &[Vec<Cell>],
        now: &str,
    ) -> Result<Vec<Record>, String> {
        if stored_rows.is_empty() {
            return Ok(Vec::new());
        }
        if stored_rows.len() == 1 {
            return Ok(vec![self.read_record(workspace, &stored_rows[0], now)?]);
        }
        let mut records = Vec::with_capacity(stored_rows.len());
        let mut ids = Vec::with_capacity(stored_rows.len());
        let mut by_id = BTreeMap::new();
        for row in stored_rows {
            let (id, record) = parse_row(row)?;
            let idx = records.len();
            by_id.insert(id.clone(), idx);
            ids.push(id);
            records.push(record);
        }
        for chunk in ids.chunks(READ_BATCH_CHUNK) {
            let ids_json = serde_json::to_string(chunk).map_err(|_| "journal_read_failed")?;
            let mut rows = Zeroizing::new(self.db.query(
                READ_RECORDS_SQL,
                &[
                    Param::Text(workspace.as_str()),
                    Param::Text(now),
                    Param::Text(&ids_json),
                ],
            )?);
            for row in rows.iter_mut() {
                let [obs_id, modality, data] = row.as_mut_slice() else {
                    return Err("journal_read_failed".into());
                };
                if let Some(&idx) = by_id.get(text(obs_id)?) {
                    apply_payload(&mut records[idx], modality, data)?;
                }
            }
        }
        Ok(records)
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
        let forgotten_ids: Vec<String> =
            if self.views_dir.is_some() && !matches!(scope, Forget::All) {
                self.db
                    .query(
                        &format!("SELECT observation_id FROM observations WHERE {predicate}"),
                        &params,
                    )?
                    .iter()
                    .filter_map(|row| text(&row[0]).ok().map(str::to_owned))
                    .collect()
            } else {
                Vec::new()
            };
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
        if let Some(views_dir) = &self.views_dir {
            unlink_views(views_dir, &forgotten_ids, matches!(scope, Forget::All));
        }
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
        expire_due(&self.db, &self.directory, self.views_dir.as_deref(), &now)?;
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
        let sql = if format_version_of(&self.db)? >= 6 {
            format!(
                "SELECT count(*),min(wall_start_utc),max(wall_start_utc) FROM observations WHERE {where_clause} AND expires_at_utc>?{}",
                params.len()
            )
        } else {
            format!(
                "SELECT count(*),min(wall_start_utc),max(wall_start_utc) FROM observations WHERE {where_clause} AND NOT EXISTS(SELECT 1 FROM observation_expiry e WHERE e.observation_id=observations.observation_id AND e.expires_at_utc<=?{})",
                params.len()
            )
        };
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
        if self.db.legacy_key() || version != Cell::Text(CURRENT_FORMAT.into()) {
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

fn has_expired_observations(db: &Connection, now: &str) -> Result<bool, String> {
    Ok(db.scalar(
        "SELECT EXISTS(SELECT 1 FROM observation_expiry WHERE expires_at_utc<=?1)",
        &[Param::Text(now)],
    )? != Cell::Integer(0))
}

/// What expiry deletes at `now` (canonical): (records, coverage gaps). Every format this build
/// opens has these tables and columns (format 2 differs only in `sources` and
/// `coverage_gaps.feeder`), so it also runs on the old store before an upgrade copies it.
pub(super) fn expired(db: &Connection, now: &str) -> Result<(bool, bool), String> {
    let v6 = format_version_of(db).unwrap_or(0) >= 6;
    let records_sql = if v6 {
        "SELECT EXISTS(SELECT 1 FROM observation_payloads WHERE expires_at_utc<=?1) OR EXISTS(SELECT 1 FROM observations WHERE expires_at_utc<=?1) OR EXISTS(SELECT 1 FROM observation_expiry WHERE expires_at_utc<=?1)"
    } else {
        "SELECT EXISTS(SELECT 1 FROM observation_payloads WHERE expires_at_utc<=?1) OR EXISTS(SELECT 1 FROM observation_expiry WHERE expires_at_utc<=?1)"
    };
    let mut records = db.scalar(records_sql, &[Param::Text(now)])? != Cell::Integer(0);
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

/// What expiry does once rows are due: the copy first, then the DELETE, then view unlinks.
/// Shared by every open and by the read commands (BRA-187).
pub(super) fn expire_due(
    db: &Connection,
    directory: &Path,
    views_dir: Option<&Path>,
    now: &str,
) -> Result<(), String> {
    // Expired rows (records or gaps) must not live on in the pre-upgrade copy: it goes first,
    // as in forget, so a copy that cannot be removed deletes nothing and the next expire
    // retries both. The journal is open, so its store is at the current format and no
    // upgrade is genuinely mid-flight; a leftover upgrade marker does not keep the copy here.
    // An open that ran an upgrade step never gets here with rows due: upgrade_store expired
    // them first and dropped any older copy that held them. Every other copy predates this
    // expiry, so it goes, even on a later open that only removes a stuck marker.
    drop_pre_upgrade_copy(directory, None)?;
    let expired_ids: Vec<String> = if views_dir.is_some() {
        db.query(
            "SELECT DISTINCT observation_id FROM observation_payloads WHERE modality='image' AND expires_at_utc<=?1 \
             UNION SELECT observation_id FROM observation_expiry WHERE expires_at_utc<=?1",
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
    let v6 = format_version_of(db).unwrap_or(0) >= 6;
    transaction(db, || {
        db.execute(
            "DELETE FROM observation_payloads WHERE expires_at_utc<=?1",
            &[Param::Text(now)],
        )?;
        #[cfg(test)]
        tests::rekey::expire_fault()?;
        if v6 {
            db.execute(
                "DELETE FROM observations WHERE expires_at_utc<=?1 OR observation_id IN (SELECT observation_id FROM observation_expiry WHERE expires_at_utc<=?1)",
                &[Param::Text(now)],
            )?;
        } else {
            db.execute(
                "DELETE FROM observations WHERE observation_id IN (SELECT observation_id FROM observation_expiry WHERE expires_at_utc<=?1)",
                &[Param::Text(now)],
            )?;
        }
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

pub(super) fn format_version_of(db: &Connection) -> Result<u32, String> {
    match db.scalar(
        "SELECT value FROM schema_meta WHERE key='schema_version'",
        &[],
    )? {
        Cell::Text(stored) => stored
            .parse::<u32>()
            .map_err(|_| "journal_schema_version_blocked".into()),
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
/// Format 6 reads denormalized `o.feeder` directly without `json_extract`.
macro_rules! filter {
    () => {
        "o.wall_start_utc>=?4 AND (?5='[]' OR o.feeder IN (SELECT value FROM json_each(?5)))"
    };
}
macro_rules! filter_legacy {
    () => {
        "o.wall_start_utc>=?4 AND (?5='[]' OR json_extract(o.envelope_json,'$.source.agent.feeder') IN (SELECT value FROM json_each(?5)))"
    };
}

// Format 6: observations_by_scope_time is (workspace_id, wall_start_utc, device_sequence,
// expires_at_utc, feeder), so ORDER BY wall time does not sort and expiry/feeder filter
// without joining observation_expiry or calling json_extract. Plan pinned by journal::tests::plans.
// ?1 workspace, ?2 limit, ?3 now, ?4 since, ?5 feeders.
pub(super) const RECENT_SQL: &str = concat!(
    "SELECT ",
    stored!(),
    " FROM observations o INDEXED BY observations_by_scope_time WHERE o.workspace_id=?1 AND o.expires_at_utc>?3 AND ",
    filter!(),
    " ORDER BY o.wall_start_utc DESC, o.device_sequence DESC LIMIT ?2"
);
// Same statement; kept so recent_sql can name the since path.
pub(super) const RECENT_SINCE_SQL: &str = RECENT_SQL;
const RECENT_V4_SQL: &str = concat!(
    "SELECT ",
    stored!(),
    " FROM observations o INDEXED BY observations_by_scope_time CROSS JOIN observation_expiry e USING(observation_id) WHERE o.workspace_id=?1 AND e.expires_at_utc>?3 AND ",
    filter_legacy!(),
    " ORDER BY o.wall_start_utc DESC, o.device_sequence DESC LIMIT ?2"
);
const RECENT_LEGACY_SQL: &str = concat!(
    "SELECT ",
    stored!(),
    " FROM observations o CROSS JOIN observation_expiry e USING(observation_id) WHERE o.workspace_id=?1 AND e.expires_at_utc>?3 AND ",
    filter_legacy!(),
    " ORDER BY o.wall_start_utc DESC, o.device_sequence DESC LIMIT ?2"
);

const ITEM_SQL: &str = concat!(
    "SELECT ",
    stored!(),
    " FROM observations o WHERE o.observation_id=?1 AND o.workspace_id=?2 AND o.expires_at_utc>?3"
);
const ITEM_LEGACY_SQL: &str = concat!(
    "SELECT ",
    stored!(),
    " FROM observations o CROSS JOIN observation_expiry e USING(observation_id) WHERE o.observation_id=?1 AND o.workspace_id=?2 AND e.expires_at_utc>?3"
);

// CROSS JOIN fixes the join order (SQLite never reorders it): FTS matches drive,
// payload_refs_by_payload covers r, and o is a PK lookup carrying denormalized feeder
// and expires_at_utc (no observation_expiry join, no json_extract). Plans pinned by
// journal::tests::plans.
// Rank: best bm25 (SQLite's score is lower for a closer match), then newest captured,
// then device_sequence, then id (BRA-241).
// `$cut` is a bm25 score: only matches at or better than it are joined, so a common term
// joins a few dozen rows, not every match (`Journal::ranked`). A plain bound value, not a
// subquery, so SQLite tests it in the FTS loop rather than after the joins.
// ?1 query, ?2 workspace, ?3 now, ?4 since, ?5 feeders. Search passes the limit as ?6.
macro_rules! ranked_match {
    ($limit:literal, $cut:literal) => {
        concat!(
            "SELECT ",
            stored!(),
            " FROM text_search f CROSS JOIN observation_payloads r ON r.payload_id=f.payload_id AND r.workspace_id=f.workspace_id AND r.modality='text' CROSS JOIN observations o ON o.observation_id=r.observation_id AND o.workspace_id=r.workspace_id WHERE text_search MATCH ?1 AND o.workspace_id=?2 AND f.workspace_id=?2 AND r.expires_at_utc>?3 AND o.expires_at_utc>?3 AND ",
            filter!(),
            " AND bm25(text_search)<=CAST(",
            $cut,
            " AS REAL) ORDER BY bm25(text_search),o.wall_start_utc DESC,o.device_sequence DESC,o.observation_id LIMIT ",
            $limit
        )
    };
}
macro_rules! ranked_match_legacy {
    ($limit:literal, $cut:literal) => {
        concat!(
            "SELECT ",
            stored!(),
            " FROM text_search f CROSS JOIN observation_payloads r ON r.payload_id=f.payload_id AND r.workspace_id=f.workspace_id AND r.modality='text' CROSS JOIN observations o ON o.observation_id=r.observation_id AND o.workspace_id=r.workspace_id CROSS JOIN observation_expiry e ON e.observation_id=o.observation_id WHERE text_search MATCH ?1 AND o.workspace_id=?2 AND f.workspace_id=?2 AND r.expires_at_utc>?3 AND e.expires_at_utc>?3 AND ",
            filter_legacy!(),
            " AND bm25(text_search)<=CAST(",
            $cut,
            " AS REAL) ORDER BY bm25(text_search),o.wall_start_utc DESC,o.device_sequence DESC,o.observation_id LIMIT ",
            $limit
        )
    };
}
// Search ANDs its terms.
pub(super) const SEARCH_SQL: &str = ranked_match!("?6", "?7");
pub(super) const SEARCH_LEGACY_SQL: &str = ranked_match_legacy!("?6", "?7");
// Context ORs its terms (BRA-193: the planner's own order was quadratic).
pub(super) const CONTEXT_SQL: &str = ranked_match!("101", "?6");
const CONTEXT_LEGACY_SQL: &str = ranked_match_legacy!("101", "?6");
/// What `context` uses of the 101 rows it reads; the 101st only says there are more.
const CONTEXT_ROWS: i64 = 100;
/// `ranked` joins this many matches per row asked for before it falls back to all.
pub(super) const CUT_PER_ROW: i64 = 4;
/// A cut no bm25 score exceeds.
pub(super) const UNCUT: &str = "1e308";
// Format 6: observations_by_source_locator covers locator, wall_start_utc and expires_at_utc,
// so activity needs no table lookup and no observation_expiry join. Plan pinned by journal::tests::plans.
// ?1 source, ?2 workspace, ?3 now.
pub(super) const ACTIVITY_SQL: &str = "SELECT max(o.wall_start_utc),count(DISTINCT o.locator) FROM observations o INDEXED BY observations_by_source_locator WHERE o.source_id=?1 AND o.workspace_id=?2 AND o.expires_at_utc>?3";
const ACTIVITY_V4_SQL: &str = "SELECT max(o.wall_start_utc),count(DISTINCT o.locator) FROM observations o INDEXED BY observations_by_source_locator CROSS JOIN observation_expiry e USING(observation_id) WHERE o.source_id=?1 AND o.workspace_id=?2 AND e.expires_at_utc>?3";
/// Fast non-expired activity: 1 index seek for latest wall time.
pub(super) const ACTIVITY_LAST_SQL: &str = "SELECT o.wall_start_utc FROM observations o INDEXED BY observations_by_source_time WHERE o.source_id=?1 AND o.workspace_id=?2 ORDER BY o.wall_start_utc DESC LIMIT 1";
/// Fast non-expired distinct locators: recursive CTE loose index skip-scan (D+1 seeks).
pub(super) const ACTIVITY_LOCATORS_SQL: &str = "WITH RECURSIVE loc(v) AS (SELECT (SELECT o.locator FROM observations o INDEXED BY observations_by_source_locator WHERE o.source_id=?1 AND o.workspace_id=?2 AND o.locator IS NOT NULL ORDER BY o.locator ASC LIMIT 1) UNION ALL SELECT (SELECT o.locator FROM observations o INDEXED BY observations_by_source_locator WHERE o.source_id=?1 AND o.workspace_id=?2 AND o.locator > loc.v ORDER BY o.locator ASC LIMIT 1) FROM loc WHERE loc.v IS NOT NULL) SELECT count(v) FROM loc";
/// Fast oldest retained evidence: 1 index seek over observations_by_scope_time.
pub(super) const OLDEST_EVIDENCE_SQL: &str = "SELECT o.wall_start_utc FROM observations o INDEXED BY observations_by_scope_time CROSS JOIN observation_expiry e USING(observation_id) WHERE o.workspace_id=?1 AND e.expires_at_utc>?2 AND EXISTS(SELECT 1 FROM observation_payloads p WHERE p.observation_id=o.observation_id AND p.expires_at_utc>?2) ORDER BY o.wall_start_utc ASC LIMIT 1";
/// Fast latest retained event for one source (?1 source, ?2 workspace, ?3 now).
pub(super) const LATEST_SOURCE_EVENT_SQL: &str = "SELECT o.wall_start_utc FROM observations o INDEXED BY observations_by_source_time CROSS JOIN observation_expiry e USING(observation_id) WHERE o.source_id=?1 AND o.workspace_id=?2 AND e.expires_at_utc>?3 ORDER BY o.wall_start_utc DESC LIMIT 1";
/// Fast latest retained event across the workspace (?1 workspace, ?2 now).
pub(super) const LATEST_WORKSPACE_EVENT_SQL: &str = "SELECT o.wall_start_utc FROM observations o INDEXED BY observations_by_scope_time CROSS JOIN observation_expiry e USING(observation_id) WHERE o.workspace_id=?1 AND e.expires_at_utc>?2 ORDER BY o.wall_start_utc DESC LIMIT 1";
/// Format 2 and 3: the locator still lives only in the envelope.
const ACTIVITY_LEGACY_SQL: &str = "SELECT max(o.wall_start_utc),count(DISTINCT json_extract(o.envelope_json,'$.item.locator')) FROM observations o CROSS JOIN observation_expiry e USING(observation_id) WHERE o.source_id=?1 AND o.workspace_id=?2 AND e.expires_at_utc>?3";
// Rate-limited points kept 7 days: a scan of a handful of rows. Plan pinned.
// ?1 the oldest wall end expiry keeps.
pub(super) const GAPS_SQL: &str = "SELECT gap_id,wall_start_utc,wall_end_utc,reason,feeder FROM coverage_gaps WHERE wall_end_utc>?1 ORDER BY wall_start_utc,gap_id";
const GAPS_FORMAT_2_SQL: &str = "SELECT gap_id,wall_start_utc,wall_end_utc,reason,NULL FROM coverage_gaps WHERE wall_end_utc>?1 ORDER BY wall_start_utc,gap_id";
/// Batch size for `ITEMS_SQL` and `READ_RECORDS_SQL`: 25 max-sized (512 KiB) text payloads stay
/// well below `Connection::query`'s 16 MiB `MAX_RESULT_BYTES` cap while keeping round-trips low.
const READ_BATCH_CHUNK: usize = 25;
// This observation's refs drive and payloads are looked up by key, never scanned by workspace.
// Image bytes are omitted here (only presence is needed for `image_availability`), keeping large
// image blobs out of `Connection::query`'s 16 MiB result cap.
// ?1 observation id, ?2 workspace, ?3 now.
pub(super) const READ_RECORD_SQL: &str = "SELECT p.modality,CASE WHEN p.modality='text' THEN p.data END FROM observation_payloads r CROSS JOIN payloads p ON p.payload_id=r.payload_id AND p.workspace_id=r.workspace_id AND p.modality=r.modality WHERE r.observation_id=?1 AND r.workspace_id=?2 AND r.expires_at_utc>?3";
// Batched payload fetch for kept observation ids (eliminates N+1 READ_RECORD_SQL).
// ?1 workspace, ?2 now, ?3 JSON array of observation ids.
pub(super) const READ_RECORDS_SQL: &str = "SELECT r.observation_id,p.modality,CASE WHEN p.modality='text' THEN p.data END FROM json_each(?3) j CROSS JOIN observation_payloads r ON r.observation_id=j.value AND r.workspace_id=?1 AND r.expires_at_utc>?2 CROSS JOIN payloads p ON p.payload_id=r.payload_id AND p.workspace_id=r.workspace_id AND p.modality=r.modality";
// Batched envelope fetch by observation ids (formats 2–6 via stored!()).
// ?1 workspace, ?2 now, ?3 JSON array of observation ids.
pub(super) const ITEMS_SQL: &str = concat!(
    "SELECT ",
    stored!(),
    " FROM json_each(?3) j CROSS JOIN observations o ON o.observation_id=j.value AND o.workspace_id=?1 CROSS JOIN observation_expiry e ON e.observation_id=o.observation_id WHERE e.expires_at_utc>?2"
);

fn parse_row(row: &[Cell]) -> Result<(String, Record), String> {
    let mut envelope = compact::parse_envelope(row)?;
    let id = envelope.0["observation_id"]
        .as_str()
        .ok_or("journal_envelope_invalid")?
        .to_owned();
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
    let record = Record {
        text_availability: historical("text"),
        image_availability: historical("image"),
        envelope: envelope.0.take(),
        text: None,
    };
    Ok((id, record))
}

fn apply_payload(record: &mut Record, modality: &Cell, data: &mut Cell) -> Result<(), String> {
    match text(modality)? {
        "text" => {
            let Cell::Blob(bytes) = data else {
                return Err("journal_payload_type".into());
            };
            let bytes = Zeroizing::new(std::mem::take(bytes));
            record.text =
                Some(schema::text_body_trusted(&bytes).map_err(|_| "journal_payload_invalid")?);
            record.text_availability = "retained";
        }
        "image" => {
            record.image_availability = "retained";
            if let Cell::Blob(bytes) = data {
                bytes.zeroize();
            }
        }
        _ => return Err("journal_payload_type".into()),
    }
    Ok(())
}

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
pub(super) fn keyword_query(query: &str, join: &str) -> Result<Option<Zeroizing<String>>, String> {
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
