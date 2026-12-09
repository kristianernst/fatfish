#[path = "typo.rs"]
pub(super) mod typo;

use std::collections::HashMap;

use super::compact::{self, stored};
use super::evict::{collect_orphans, unlink_views};
use super::*;

impl Journal {
    /// Every workspace this store holds.
    pub fn workspaces(&self) -> Result<Vec<String>, String> {
        let rows = self.db.query("SELECT workspace_id FROM workspaces", &[])?;
        rows.iter()
            .map(|row| text(&row[0]).map(str::to_owned))
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn timeline(
        &self,
        workspace: &WorkspaceId,
        limit: usize,
    ) -> Result<Vec<Record>, String> {
        self.recent(workspace, &Filter::default(), limit)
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
        let sql = if filter.images_only {
            RECENT_IMAGES_SQL
        } else {
            RECENT_SQL
        };
        let mut rows = Zeroizing::new(self.db.query(
            sql,
            &[
                Param::Text(workspace.as_str()),
                Param::Integer(limit),
                Param::Text(&now),
                Param::Text(&since),
                Param::Text(&feeders),
            ],
        )?);
        self.read_records(workspace, &mut rows, &now)
    }

    pub fn search_filtered(
        &self,
        workspace: &WorkspaceId,
        query: &str,
        filter: &Filter,
        limit: usize,
    ) -> Result<Vec<Record>, String> {
        let limit = read_limit(limit)?;
        let now = canonical(&self.now())?;
        // Quoted prefix form. RRF's bm25 side uses this, not the raw text.
        let Some(fts) = keyword_query(query, " AND ")? else {
            return Ok(Vec::new());
        };
        if !should_skip_semantic_query(query)
            && let Some(ids) = self.try_fuse(
                workspace,
                &fts,
                query,
                " AND ",
                filter,
                &now,
                limit as usize,
            )?
        {
            return self.records_for(workspace, &ids);
        }
        let (since, feeders) = filter_params(filter)?;
        let search_sql = if filter.images_only {
            SEARCH_IMAGES_SQL
        } else {
            SEARCH_SQL
        };
        let mut rows = self.ranked(
            search_sql,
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
        if !rows.is_empty() {
            return self.read_records(workspace, &mut rows, &now);
        }
        if let Some(expanded) =
            typo::expand_fts_query(&self.db, workspace.as_str(), query, " AND ")?
        {
            let mut rows = self.ranked(
                search_sql,
                &[
                    Param::Text(&expanded),
                    Param::Text(workspace.as_str()),
                    Param::Text(&now),
                    Param::Text(&since),
                    Param::Text(&feeders),
                    Param::Integer(limit),
                ],
                limit,
            )?;
            return self.read_records(workspace, &mut rows, &now);
        }
        Ok(Vec::new())
    }

    /// A `ranked_match!` query for `limit` rows: scores matching FTS rows once into a
    /// `MATERIALIZED` CTE, takes the `CUT_PER_ROW * limit`-th best bm25 score from that CTE
    /// (ties included), and joins only rows at or better than the cut. When `m` has at most
    /// `CUT_PER_ROW * limit` rows (sparse or 0-hit queries), no cut sentinel is emitted and
    /// `ranked` finishes in a single SQL execution. When `m` exceeded the cut and filters or
    /// expiry leave fewer than `limit` rows, the trailing NULL sentinel triggers one uncut
    /// retry (`?nth = -1`).
    pub(super) fn ranked(
        &self,
        sql: &str,
        params: &[Param<'_>],
        limit: i64,
    ) -> Result<Zeroizing<Vec<Vec<Cell>>>, String> {
        let run = |nth: i64| {
            #[cfg(test)]
            RANKED_SQL_RUNS.with(|c| c.set(c.get() + 1));
            let mut all = params.to_vec();
            all.push(Param::Integer(nth));
            self.db.query(sql, &all).map(Zeroizing::new)
        };
        let nth = limit.saturating_mul(CUT_PER_ROW) - 1;
        let mut rows = run(nth)?;
        if rows
            .last()
            .is_some_and(|row| matches!(row.first(), Some(Cell::Null)))
        {
            rows.pop();
            if (rows.len() as i64) < limit {
                return run(UNCUT);
            }
        }
        Ok(rows)
    }

    /// One item by its observation id (the primary key), unless it is due to expire.
    pub fn item(&self, workspace: &WorkspaceId, id: &str) -> Result<Option<Record>, String> {
        let now = canonical(&self.now())?;
        let mut rows = Zeroizing::new(self.db.query(
            ITEM_SQL,
            &[
                Param::Text(id),
                Param::Text(workspace.as_str()),
                Param::Text(&now),
            ],
        )?);
        rows.first_mut()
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
             CROSS JOIN observation_payloads r ON r.observation_id=o.observation_id AND r.workspace_id=o.workspace_id AND r.modality='image' \
             CROSS JOIN payloads p ON p.payload_id=r.payload_id AND p.workspace_id=r.workspace_id AND p.modality='image' \
             WHERE o.observation_id=?1 AND o.workspace_id=?2 AND o.expires_at_utc>?3 AND r.expires_at_utc>?3",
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
        let mut by_id: HashMap<String, Vec<Cell>> = HashMap::with_capacity(unique.len());
        for chunk in unique.chunks(READ_BATCH_CHUNK) {
            let encoded = encode_id_array(chunk)?;
            let mut rows = Zeroizing::new(self.db.query(
                ITEMS_SQL,
                &[
                    Param::Text(workspace.as_str()),
                    Param::Text(&now),
                    Param::Text(&encoded),
                ],
            )?);
            for row in std::mem::take(&mut *rows) {
                if row.len() < 2 {
                    return Err("journal_read_failed".into());
                }
                let id = text(&row[1])?.to_owned();
                by_id.insert(id, row);
            }
        }
        let mut ordered: Zeroizing<Vec<Vec<Cell>>> =
            Zeroizing::new(unique.iter().filter_map(|id| by_id.remove(*id)).collect());
        self.read_records(workspace, &mut ordered, &now)
    }

    /// `fatfish context` candidates: up to 100 records matching any term, best bm25 first,
    /// then newest, then id; with no terms, the newest. `true` when there are more.
    pub fn context(
        &self,
        workspace: &WorkspaceId,
        terms: Option<&str>,
        filter: &Filter,
    ) -> Result<(Vec<Record>, bool), String> {
        let (since, feeders) = filter_params(filter)?;
        let now = canonical(&self.now())?;
        let mut rows = Zeroizing::new(match terms {
            Some(terms) => {
                let Some(fts) = keyword_query(terms, " OR ")? else {
                    return Ok((Vec::new(), false));
                };
                if !should_skip_semantic_query(terms)
                    && let Some(ids) = self.try_fuse(
                        workspace,
                        &fts,
                        terms,
                        " OR ",
                        filter,
                        &now,
                        (CONTEXT_ROWS + 1) as usize,
                    )?
                {
                    let more = ids.len() > CONTEXT_ROWS as usize;
                    let ids = &ids[..ids.len().min(CONTEXT_ROWS as usize)];
                    return Ok((self.records_for(workspace, ids)?, more));
                }
                let context_sql = if filter.images_only {
                    CONTEXT_IMAGES_SQL
                } else {
                    CONTEXT_SQL
                };
                let mut rows = std::mem::take(&mut *self.ranked(
                    context_sql,
                    &[
                        Param::Text(&fts),
                        Param::Text(workspace.as_str()),
                        Param::Text(&now),
                        Param::Text(&since),
                        Param::Text(&feeders),
                    ],
                    CONTEXT_ROWS + 1,
                )?);
                if rows.is_empty()
                    && let Some(expanded) =
                        typo::expand_fts_query(&self.db, workspace.as_str(), terms, " OR ")?
                {
                    rows = std::mem::take(&mut *self.ranked(
                        context_sql,
                        &[
                            Param::Text(&expanded),
                            Param::Text(workspace.as_str()),
                            Param::Text(&now),
                            Param::Text(&since),
                            Param::Text(&feeders),
                        ],
                        CONTEXT_ROWS + 1,
                    )?);
                }
                rows
            }
            None => self.db.query(
                if filter.images_only {
                    RECENT_IMAGES_SQL
                } else {
                    RECENT_SQL
                },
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
        let kept_len = rows.len().min(CONTEXT_ROWS as usize);
        Ok((
            self.read_records(workspace, &mut rows[..kept_len], &now)?,
            more,
        ))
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

    /// Batched `activity()` across multiple sources: checks for expired observations
    /// once for the whole set instead of once per source.
    pub fn activities(
        &self,
        workspace: &WorkspaceId,
        sources: &[SourceId],
    ) -> Result<Vec<(Option<String>, u64)>, String> {
        let now = canonical(&self.now())?;
        let fast = !has_expired_observations(&self.db, &now)?;
        sources
            .iter()
            .map(|source| self.activity_with(workspace, source, &now, fast))
            .collect()
    }

    fn activity_with(
        &self,
        workspace: &WorkspaceId,
        source: &SourceId,
        now: &str,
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
        let rows = self.db.query(ACTIVITY_SQL, &params)?;
        let row = rows.first().ok_or("journal_read_failed")?;
        let last = match &row[0] {
            Cell::Text(at) => Some(at.clone()),
            _ => None,
        };
        Ok((last, integer(row[1].clone())? as u64))
    }

    /// Every stored coverage gap not yet due to expire, oldest first.
    pub fn gaps(&self) -> Result<Vec<Gap>, String> {
        let kept_after = expiry(&canonical(&self.now())?, -7)?;
        let mut gaps = Vec::new();
        let mut after_wall = String::new();
        let mut after_id = String::new();
        loop {
            let rows = self.db.query(
                GAPS_SQL,
                &[
                    Param::Text(&kept_after),
                    Param::Text(&after_wall),
                    Param::Text(&after_id),
                ],
            )?;
            let count = rows.len();
            gaps.reserve(count);
            for row in rows {
                let gap_id = text(&row[0])?.to_owned();
                let wall_start_utc = text(&row[1])?.to_owned();
                let wall_end_utc = text(&row[2])?.to_owned();
                let reason = text(&row[3])?.to_owned();
                let feeder = text(&row[4]).ok().map(str::to_owned);
                after_wall.clone_from(&wall_start_utc);
                after_id.clone_from(&gap_id);
                gaps.push(Gap {
                    gap_id,
                    wall_start_utc,
                    wall_end_utc,
                    reason,
                    feeder,
                });
            }
            if count < QUERY_PAGE {
                break;
            }
        }
        Ok(gaps)
    }

    /// From a `stored!()` row.
    fn read_record(
        &self,
        workspace: &WorkspaceId,
        row: &mut [Cell],
        now: &str,
    ) -> Result<Record, String> {
        let (id, mut record) = parse_row_owned(row)?;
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
        stored_rows: &mut [Vec<Cell>],
        now: &str,
    ) -> Result<Vec<Record>, String> {
        if stored_rows.is_empty() {
            return Ok(Vec::new());
        }
        if stored_rows.len() == 1 {
            return Ok(vec![self.read_record(
                workspace,
                &mut stored_rows[0],
                now,
            )?]);
        }
        let mut records = Vec::with_capacity(stored_rows.len());
        let mut ids = Vec::with_capacity(stored_rows.len());
        for row in stored_rows.iter_mut() {
            let (id, record) = parse_row_owned(row)?;
            ids.push(id);
            records.push(record);
        }
        let by_id: HashMap<&str, usize> = ids
            .iter()
            .enumerate()
            .map(|(idx, id)| (id.as_str(), idx))
            .collect();
        for chunk in ids.chunks(READ_BATCH_CHUNK) {
            let ids_json = encode_id_array(chunk)?;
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
        if let Forget::Item {
            workspace,
            observation_id,
        } = scope
        {
            return Ok(integer(self.db.scalar(
                PREVIEW_FORGET_ITEM_SQL,
                &[Param::Text(workspace.as_str()), Param::Text(observation_id)],
            )?)? as u64);
        }
        let (predicate, values) = forget_predicate(scope)?;
        let params: Vec<_> = values.iter().map(|v| Param::Text(v)).collect();
        let sql = format!("SELECT count(*) FROM observations WHERE {predicate}");
        Ok(integer(self.db.scalar(&sql, &params)?)? as u64)
    }

    /// How many coverage gaps `forget` would delete: every one for `--all`, none otherwise.
    pub fn preview_forget_gaps(&self, scope: &Forget) -> Result<u64, String> {
        forget_gaps(&self.db, scope, None)
    }

    /// Deletes stored history matching `scope` and scrubs orphaned payloads/FTS/vectors.
    pub fn forget(&mut self, scope: &Forget) -> Result<u64, String> {
        self.forget_counted(scope).map(|(items, _)| items)
    }

    /// `forget`, also returning how many coverage gaps it deleted (counted once, under the
    /// writer lock, before the delete). Always forces an immediate physical expiry sweep
    /// first unless maintenance is already degraded, so due rows are physically purged and
    /// counts match `forget --dry-run`.
    pub fn forget_counted(&mut self, scope: &Forget) -> Result<(u64, u64), String> {
        if matches!(scope, Forget::All) {
            let now = canonical(&self.now())?;
            let tombstone_expires = expiry(&now, TEXT_RETENTION_DAYS)?;
            let (count, gaps) = if self.maintenance_failed {
                (
                    self.preview_forget(scope)?,
                    self.preview_forget_gaps(scope)?,
                )
            } else {
                let items = integer(self.db.scalar(
                    "SELECT count(*) FROM observations WHERE expires_at_utc>?1",
                    &[Param::Text(&now)],
                )?)? as u64;
                let gaps = forget_gaps(&self.db, scope, Some(&now))?;
                (items, gaps)
            };
            self.check_fault("delete")?;
            transaction(&self.db, || {
                // Record keyed tombstones for live feeder items before wiping observations.
                // Untimed sources (`note` from feed-markdown and `shell` from untimed bash/zsh)
                // never age out of their source files, so their tombstones do not expire.
                self.db.execute(
                    "INSERT INTO schema_meta(key, value) \
                     SELECT 'tombstone:' || source_id || ':' || adapter_submission_id, \
                            CASE WHEN feeder IN ('note','shell') THEN '9999-12-31T23:59:59.000000000Z' ELSE ?1 END \
                     FROM observations \
                     WHERE feeder IN ('shell','transcript','codex','cursor','git','note') \
                       AND expires_at_utc>?2 \
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    &[Param::Text(&tombstone_expires), Param::Text(&now)],
                )?;
                self.record_md_body_tombstones_all_in_tx(&now)?;
                self.db.execute("DELETE FROM observations", &[])?;
                self.db.execute("DELETE FROM coverage_gaps", &[])?;
                self.db.execute("DELETE FROM sessions", &[])?;
                self.db.execute("DELETE FROM embedding", &[])?;
                evict::rebuild_fts_table(&self.db)?;
                self.db.execute("DELETE FROM payloads", &[])?;
                if !self.maintenance_failed {
                    self.db.execute(
                        "INSERT INTO schema_meta VALUES(?1, ?2) \
                         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                        &[Param::Text(evict::LAST_EXPIRY_KEY), Param::Text(&now)],
                    )?;
                }
                evict::bump_feed_epoch(&self.db)?;
                self.db.execute(
                    "UPDATE journal_maintenance SET cleanup_pending=1 WHERE singleton=1",
                    &[],
                )
            })?;
            if let Some(views_dir) = &self.views_dir {
                unlink_views(views_dir, &[], true);
            }
            self.invalidate_vectors();
            self.pending_gaps.clear();
            // Logical deletion has committed even if an external reader pins the WAL.
            let _ = self.checkpoint();
            return Ok((count, gaps));
        }

        if !self.maintenance_failed {
            self.expire(&self.now())?;
        }
        let now = canonical(&self.now())?;
        let tombstone_expires = expiry(&now, TEXT_RETENTION_DAYS)?;
        let count = self.preview_forget(scope)?;
        let gaps = self.preview_forget_gaps(scope)?;
        let (predicate, values) = forget_predicate(scope)?;
        self.check_fault("delete")?;
        let params: Vec<_> = values.iter().map(|v| Param::Text(v)).collect();

        if matches!(scope, Forget::Item { .. }) {
            let mut forgotten_ids = Vec::new();
            transaction(&self.db, || {
                // Collect the target item AND all linked child observations before DELETE cascades
                // `sessions` / `session_links` / `session_frames`, so decrypted child view files
                // on disk are unlinked alongside the brief.
                if self.views_dir.is_some() {
                    let sql = "SELECT id FROM (\
                        SELECT observation_id AS id FROM observations WHERE workspace_id=?1 AND observation_id=?2 \
                        UNION \
                        SELECT l.item_id AS id FROM session_links l JOIN sessions s USING(session_id) \
                         WHERE s.workspace_id=?1 AND s.brief_item_id=?2 AND s.brief_item_id IS NOT NULL AND l.item_id IS NOT NULL \
                        UNION \
                        SELECT f.item_id AS id FROM session_frames f JOIN sessions s USING(session_id) \
                         WHERE s.workspace_id=?1 AND s.brief_item_id=?2 AND s.brief_item_id IS NOT NULL AND f.item_id IS NOT NULL\
                    ) WHERE id>?3 ORDER BY id LIMIT 1000";
                    let mut last = String::new();
                    loop {
                        let page_params = [params[0], params[1], Param::Text(&last)];
                        let rows = self.db.query(sql, &page_params)?;
                        let page_len = rows.len();
                        forgotten_ids.reserve(page_len);
                        for row in rows {
                            let id = text(&row[0])?.to_owned();
                            last.clone_from(&id);
                            forgotten_ids.push(id);
                        }
                        if page_len < QUERY_PAGE {
                            break;
                        }
                    }
                }
                // Record keyed tombstones for any forgotten feeder observation before DELETE.
                // Untimed sources (`note` and `shell`) keep non-expiring tombstones.
                self.db.execute(
                    "INSERT INTO schema_meta(key, value) \
                     SELECT 'tombstone:' || o.source_id || ':' || o.adapter_submission_id, \
                            CASE WHEN o.feeder IN ('note','shell') THEN '9999-12-31T23:59:59.000000000Z' ELSE ?3 END \
                     FROM (\
                       SELECT o.source_id, o.adapter_submission_id, o.feeder \
                       FROM observations o \
                       WHERE o.workspace_id=?1 AND o.observation_id=?2 \
                       UNION \
                       SELECT o.source_id, o.adapter_submission_id, o.feeder \
                       FROM sessions s \
                       CROSS JOIN session_links l ON l.session_id=s.session_id \
                       CROSS JOIN observations o ON o.observation_id=l.item_id AND o.workspace_id=?1 \
                       WHERE s.brief_item_id=?2 AND s.brief_item_id IS NOT NULL AND s.workspace_id=?1 AND l.item_id IS NOT NULL\
                     ) o \
                     WHERE o.feeder IN ('shell','transcript','codex','cursor','git','note') \
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    &[params[0], params[1], Param::Text(&tombstone_expires)],
                )?;
                self.record_md_body_tombstones_for_item_in_tx(params[0], params[1])?;
                // Deleting an onboard Task Brief must also forget all linked child scene/frame observations.
                self.db.execute(
                    "DELETE FROM observations WHERE workspace_id=?1 AND observation_id IN (SELECT l.item_id FROM session_links l JOIN sessions s USING(session_id) WHERE s.workspace_id=?1 AND s.brief_item_id=?2 AND s.brief_item_id IS NOT NULL AND l.item_id IS NOT NULL)",
                    &params,
                )?;
                self.db.execute(
                    &format!("DELETE FROM observations WHERE {predicate}"),
                    &params,
                )?;
                evict::bump_feed_epoch(&self.db)?;
                collect_orphans(&self.db)
            })?;
            if let Some(views_dir) = &self.views_dir {
                unlink_views(views_dir, &forgotten_ids, false);
            }
        } else {
            // Chunk scoped bulk deletes (`Source`, `Workspace`, `Period`, `Ref`) in committed
            // transactions so an interruption keeps progress and the WAL stays under `WAL_CEILING`.
            let select_sql = format!(
                "SELECT observation_id FROM observations WHERE ({predicate}) LIMIT {}",
                evict::FORGET_CHUNK_LIMIT
            );
            let mut bumped = false;
            loop {
                let rows = self.db.query(&select_sql, &params)?;
                if rows.is_empty() {
                    break;
                }
                let mut chunk_ids = Vec::with_capacity(rows.len());
                for row in rows {
                    chunk_ids.push(text(&row[0])?.to_owned());
                }
                let chunk_len = chunk_ids.len();
                let ids_json = encode_id_array(&chunk_ids)?;
                transaction(&self.db, || {
                    self.db.execute(
                        "INSERT INTO schema_meta(key, value) \
                         SELECT 'tombstone:' || source_id || ':' || adapter_submission_id, \
                                CASE WHEN feeder IN ('note','shell') THEN '9999-12-31T23:59:59.000000000Z' ELSE ?2 END \
                         FROM observations \
                         WHERE observation_id IN (SELECT value FROM json_each(?1)) \
                           AND feeder IN ('shell','transcript','codex','cursor','git','note') \
                         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                        &[Param::Text(&ids_json), Param::Text(&tombstone_expires)],
                    )?;
                    self.record_md_body_tombstones_for_ids_in_tx(&ids_json)?;
                    self.db.execute(
                        "DELETE FROM observations WHERE observation_id IN (SELECT value FROM json_each(?1))",
                        &[Param::Text(&ids_json)],
                    )?;
                    evict::bump_feed_epoch(&self.db)?;
                    collect_orphans(&self.db)
                })?;
                bumped = true;
                if let Some(views_dir) = &self.views_dir {
                    unlink_views(views_dir, &chunk_ids, false);
                }
                self.check_fault("delete_after_chunk")?;
                if self.wal_len() >= wal_ceiling() / 2 {
                    let _ = self.truncate_wal();
                }
                if chunk_len < evict::FORGET_CHUNK_LIMIT {
                    break;
                }
            }
            if !bumped {
                transaction(&self.db, || {
                    evict::bump_feed_epoch(&self.db)?;
                    Ok(())
                })?;
            }
        }

        self.invalidate_vectors();
        // Logical deletion has committed even if an external reader pins the WAL.
        let _ = self.checkpoint();
        Ok((count, gaps))
    }

    fn insert_md_body_tombstones_in_tx(&self, rows: &[Vec<Cell>]) -> Result<(), String> {
        const PERMANENT_TOMBSTONE: &str = "9999-12-31T23:59:59.000000000Z";
        for row in rows {
            let source_id = text(&row[0])?;
            let Cell::Blob(data) = &row[1] else {
                return Err("journal_column_type".into());
            };
            let body = Zeroizing::new(schema::text_body_trusted(data)?);
            if let Some(key) = self.md_body_tombstone_key(source_id, &body) {
                self.db.execute(
                    "INSERT INTO schema_meta(key, value) VALUES(?1, ?2) \
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    &[Param::Text(&key), Param::Text(PERMANENT_TOMBSTONE)],
                )?;
            }
        }
        Ok(())
    }

    fn record_md_body_tombstones_all_in_tx(&self, now: &str) -> Result<(), String> {
        let mut last = String::new();
        loop {
            let rows = Zeroizing::new(self.db.query(
                "SELECT o.source_id, p.data, o.observation_id \
                 FROM observations o \
                 CROSS JOIN observation_payloads r \
                   ON r.observation_id=o.observation_id AND r.workspace_id=o.workspace_id AND r.modality='text' \
                 CROSS JOIN payloads p \
                   ON p.payload_id=r.payload_id AND p.workspace_id=r.workspace_id AND p.modality='text' \
                 WHERE o.feeder='note' \
                   AND o.expires_at_utc>?1 \
                   AND json_extract(o.envelope_json, '$.item.ref') LIKE 'md:%' \
                   AND o.observation_id>?2 \
                 ORDER BY o.observation_id LIMIT 1000",
                &[Param::Text(now), Param::Text(&last)],
            )?);
            let page_len = rows.len();
            if page_len == 0 {
                break;
            }
            self.insert_md_body_tombstones_in_tx(&rows)?;
            last = text(&rows[page_len - 1][2])?.to_owned();
            if page_len < QUERY_PAGE {
                break;
            }
        }
        Ok(())
    }

    fn record_md_body_tombstones_for_item_in_tx(
        &self,
        workspace: Param<'_>,
        observation_id: Param<'_>,
    ) -> Result<(), String> {
        let rows = Zeroizing::new(self.db.query(
            "SELECT o.source_id, p.data \
             FROM (\
               SELECT o.observation_id, o.workspace_id, o.source_id \
               FROM observations o \
               WHERE o.workspace_id=?1 AND o.observation_id=?2 \
                 AND o.feeder='note' \
                 AND json_extract(o.envelope_json, '$.item.ref') LIKE 'md:%' \
               UNION \
               SELECT o.observation_id, o.workspace_id, o.source_id \
               FROM sessions s \
               CROSS JOIN session_links l ON l.session_id=s.session_id \
               CROSS JOIN observations o ON o.observation_id=l.item_id AND o.workspace_id=?1 \
               WHERE s.brief_item_id=?2 AND s.brief_item_id IS NOT NULL AND s.workspace_id=?1 \
                 AND l.item_id IS NOT NULL AND o.feeder='note' \
                 AND json_extract(o.envelope_json, '$.item.ref') LIKE 'md:%'\
             ) o \
             CROSS JOIN observation_payloads r \
               ON r.observation_id=o.observation_id AND r.workspace_id=o.workspace_id AND r.modality='text' \
             CROSS JOIN payloads p \
               ON p.payload_id=r.payload_id AND p.workspace_id=r.workspace_id AND p.modality='text'",
            &[workspace, observation_id],
        )?);
        self.insert_md_body_tombstones_in_tx(&rows)
    }

    fn record_md_body_tombstones_for_ids_in_tx(&self, ids_json: &str) -> Result<(), String> {
        let rows = Zeroizing::new(self.db.query(
            "SELECT o.source_id, p.data \
             FROM observations o \
             CROSS JOIN observation_payloads r \
               ON r.observation_id=o.observation_id AND r.workspace_id=o.workspace_id AND r.modality='text' \
             CROSS JOIN payloads p \
               ON p.payload_id=r.payload_id AND p.workspace_id=r.workspace_id AND p.modality='text' \
             WHERE o.observation_id IN (SELECT value FROM json_each(?1)) \
               AND o.feeder='note' \
               AND json_extract(o.envelope_json, '$.item.ref') LIKE 'md:%'",
            &[Param::Text(ids_json)],
        )?);
        self.insert_md_body_tombstones_in_tx(&rows)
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
        let rows = if let Forget::Item {
            workspace,
            observation_id,
        } = scope
        {
            self.db.query(
                SNAPSHOT_PREVIEW_FORGET_ITEM_SQL,
                &[
                    Param::Text(workspace.as_str()),
                    Param::Text(observation_id),
                    Param::Text(&now),
                ],
            )?
        } else {
            let (predicate, values) = forget_predicate(scope)?;
            let mut params: Vec<_> = values.iter().map(|v| Param::Text(v)).collect();
            params.push(Param::Text(&now));
            let sql = format!(
                "SELECT count(*),min(wall_start_utc),max(wall_start_utc) FROM observations WHERE ({predicate}) AND expires_at_utc>?{}",
                params.len()
            );
            self.db.query(&sql, &params)?
        };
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

    fn now(&self) -> Result<String, String> {
        canonical(&wall_utc(self.clock.wall_ns()))
    }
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

pub(super) fn has_expired_observations(db: &Connection, now: &str) -> Result<bool, String> {
    Ok(db.scalar(
        "SELECT EXISTS(SELECT 1 FROM observations WHERE expires_at_utc<=?1)",
        &[Param::Text(now)],
    )? != Cell::Integer(0))
}

/// `?4` is the canonical `since` ('' for none), `?5` a JSON array of feeders ('[]' for all).
macro_rules! filter {
    () => {
        "o.wall_start_utc>=?4 AND (?5='[]' OR o.feeder IN (SELECT value FROM json_each(?5)))"
    };
}

/// Live retained image predicate (`?3` is canonical `now`), using `observation_payloads` unique index.
macro_rules! live_image_filter {
    () => {
        " AND EXISTS (SELECT 1 FROM observation_payloads img WHERE img.observation_id=o.observation_id AND img.workspace_id=o.workspace_id AND img.modality='image' AND img.expires_at_utc>?3)"
    };
}

// observations_by_scope_time is (workspace_id, wall_start_utc, device_sequence,
// expires_at_utc, feeder), so ORDER BY wall time does not sort and expiry/feeder filter
// without calling json_extract. Plan pinned by journal::tests::plans.
// ?1 workspace, ?2 limit, ?3 now, ?4 since, ?5 feeders.
pub(super) const RECENT_SQL: &str = concat!(
    "SELECT ",
    stored!(),
    " FROM observations o INDEXED BY observations_by_scope_time WHERE o.workspace_id=?1 AND o.expires_at_utc>?3 AND ",
    filter!(),
    " ORDER BY o.wall_start_utc DESC, o.device_sequence DESC LIMIT ?2"
);

pub(super) const RECENT_IMAGES_SQL: &str = concat!(
    "SELECT ",
    stored!(),
    " FROM observations o INDEXED BY observations_by_scope_time WHERE o.workspace_id=?1 AND o.expires_at_utc>?3 AND ",
    filter!(),
    live_image_filter!(),
    " ORDER BY o.wall_start_utc DESC, o.device_sequence DESC LIMIT ?2"
);

const ITEM_SQL: &str = concat!(
    "SELECT ",
    stored!(),
    " FROM observations o WHERE o.observation_id=?1 AND o.workspace_id=?2 AND o.expires_at_utc>?3"
);

// Scores matching FTS rows once into a MATERIALIZED CTE, finds the `$nth`-th best bm25
// score from that CTE (ties included), and joins only rows at or better than the cut:
// payload_refs_by_payload covers r, and o is a PK lookup carrying denormalized feeder and
// expires_at_utc (no json_extract). When `m` has more than `$nth + 1` rows and `$nth >= 0`,
// a trailing NULL sentinel row (`f.payload_id IS NULL`) sorts strictly after all real rows:
// if `limit` real rows survive, `LIMIT` drops the sentinel; if fewer than `limit` survive
// (including 0), the sentinel signals `Journal::ranked` to retry uncut (`$nth = -1`). When
// `m` has `<= $nth + 1` rows, no sentinel is emitted and `Journal::ranked` finishes in one pass.
// Rank: best bm25 (SQLite's score is lower for a closer match), then newest captured,
// then device_sequence, then id.
// ?1 query, ?2 workspace, ?3 now, ?4 since, ?5 feeders. Search passes the limit as ?6.
macro_rules! ranked_match {
    ($limit:literal, $nth:literal) => {
        ranked_match!(@inner $limit, $nth, "")
    };
    ($limit:literal, $nth:literal, images) => {
        ranked_match!(@inner $limit, $nth, live_image_filter!())
    };
    (@inner $limit:literal, $nth:literal, $extra:expr) => {
        concat!(
            "WITH m AS MATERIALIZED (SELECT payload_id,bm25(text_search) AS s FROM text_search WHERE text_search MATCH ?1 AND workspace_id=?2) SELECT ",
            stored!(),
            " FROM (SELECT payload_id,s FROM m WHERE ",
            $nth,
            "<0 OR s<=COALESCE((SELECT s FROM m ORDER BY s LIMIT 1 OFFSET ",
            $nth,
            "),1e308) UNION ALL SELECT NULL,1e308 WHERE ",
            $nth,
            ">=0 AND EXISTS(SELECT 1 FROM m LIMIT 1 OFFSET (",
            $nth,
            "+1))) f LEFT JOIN observation_payloads r ON r.payload_id=f.payload_id AND r.workspace_id=?2 AND r.modality='text' AND r.expires_at_utc>?3 LEFT JOIN observations o ON o.observation_id=r.observation_id AND o.workspace_id=r.workspace_id AND o.workspace_id=?2 AND o.expires_at_utc>?3 AND ",
            filter!(),
            $extra,
            " WHERE f.payload_id IS NULL OR o.observation_id IS NOT NULL ORDER BY f.payload_id IS NULL,f.s,o.wall_start_utc DESC,o.device_sequence DESC,o.observation_id LIMIT ",
            $limit
        )
    };
}

#[cfg(test)]
thread_local! {
    static RANKED_SQL_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn take_ranked_sql_runs() -> usize {
    RANKED_SQL_RUNS.with(|c| c.replace(0))
}
// Search ANDs its terms.
pub(super) const SEARCH_SQL: &str = ranked_match!("?6", "?7");
pub(super) const SEARCH_IMAGES_SQL: &str = ranked_match!("?6", "?7", images);
// Context ORs its terms.
pub(super) const CONTEXT_SQL: &str = ranked_match!("101", "?6");
pub(super) const CONTEXT_IMAGES_SQL: &str = ranked_match!("101", "?6", images);
/// What `context` uses of the 101 rows it reads; the 101st only says there are more.
const CONTEXT_ROWS: i64 = 100;
/// `ranked` joins this many matches per row asked for before it falls back to all.
pub(super) const CUT_PER_ROW: i64 = 4;
/// Offset sentinel that disables the cut (`?nth < 0`).
pub(super) const UNCUT: i64 = -1;
/// Page size for keyset-paged loops (`Connection::query` caps results at 1000 rows).
pub(super) const QUERY_PAGE: usize = 1000;
// observations_by_source_locator covers locator, wall_start_utc and expires_at_utc,
// so activity needs no table lookup. Plan pinned by journal::tests::plans.
// ?1 source, ?2 workspace, ?3 now.
pub(super) const ACTIVITY_SQL: &str = "SELECT max(o.wall_start_utc),count(DISTINCT o.locator) FROM observations o INDEXED BY observations_by_source_locator WHERE o.source_id=?1 AND o.workspace_id=?2 AND o.expires_at_utc>?3";
/// Fast non-expired activity: 1 index seek for latest wall time.
pub(super) const ACTIVITY_LAST_SQL: &str = "SELECT o.wall_start_utc FROM observations o INDEXED BY observations_by_source_time WHERE o.source_id=?1 AND o.workspace_id=?2 ORDER BY o.wall_start_utc DESC LIMIT 1";
/// Fast non-expired distinct locators: recursive CTE loose index skip-scan (D+1 seeks).
pub(super) const ACTIVITY_LOCATORS_SQL: &str = "WITH RECURSIVE loc(v) AS (SELECT (SELECT o.locator FROM observations o INDEXED BY observations_by_source_locator WHERE o.source_id=?1 AND o.workspace_id=?2 AND o.locator IS NOT NULL ORDER BY o.locator ASC LIMIT 1) UNION ALL SELECT (SELECT o.locator FROM observations o INDEXED BY observations_by_source_locator WHERE o.source_id=?1 AND o.workspace_id=?2 AND o.locator > loc.v ORDER BY o.locator ASC LIMIT 1) FROM loc WHERE loc.v IS NOT NULL) SELECT count(v) FROM loc";
/// Fast oldest retained evidence: 1 index seek over observations_by_scope_time.
pub(super) const OLDEST_EVIDENCE_SQL: &str = "SELECT o.wall_start_utc FROM observations o INDEXED BY observations_by_scope_time WHERE o.workspace_id=?1 AND o.expires_at_utc>?2 AND EXISTS(SELECT 1 FROM observation_payloads p WHERE p.observation_id=o.observation_id AND p.expires_at_utc>?2) ORDER BY o.wall_start_utc ASC LIMIT 1";
/// Fast latest retained event for one source (?1 source, ?2 workspace, ?3 now).
pub(super) const LATEST_SOURCE_EVENT_SQL: &str = "SELECT o.wall_start_utc FROM observations o INDEXED BY observations_by_source_time WHERE o.source_id=?1 AND o.workspace_id=?2 AND o.expires_at_utc>?3 ORDER BY o.wall_start_utc DESC LIMIT 1";
/// Fast latest retained event across the workspace (?1 workspace, ?2 now).
pub(super) const LATEST_WORKSPACE_EVENT_SQL: &str = "SELECT o.wall_start_utc FROM observations o INDEXED BY observations_by_scope_time WHERE o.workspace_id=?1 AND o.expires_at_utc>?2 ORDER BY o.wall_start_utc DESC LIMIT 1";
// Rate-limited points kept 7 days, keyset-paged past 1000 rows. Plan pinned.
// ?1 the oldest wall end expiry keeps, ?2 last wall_start_utc, ?3 last gap_id.
pub(super) const GAPS_SQL: &str = "SELECT gap_id,wall_start_utc,wall_end_utc,reason,feeder FROM coverage_gaps WHERE wall_end_utc>?1 AND (wall_start_utc,gap_id)>(?2,?3) ORDER BY wall_start_utc,gap_id LIMIT 1000";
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
// Batched envelope fetch by observation ids.
// ?1 workspace, ?2 now, ?3 JSON array of observation ids.
pub(super) const ITEMS_SQL: &str = concat!(
    "SELECT ",
    stored!(),
    " FROM json_each(?3) j CROSS JOIN observations o ON o.observation_id=j.value AND o.workspace_id=?1 WHERE o.expires_at_utc>?2"
);
// Indexed `forget --id` preview (PK lookup + `sessions_by_brief` cascade, deduplicated via UNION).
// Plan pinned by journal::tests::plans. ?1 workspace, ?2 observation_id.
pub(super) const PREVIEW_FORGET_ITEM_SQL: &str = "SELECT count(*) FROM (\
    SELECT o.observation_id FROM observations o WHERE o.workspace_id=?1 AND o.observation_id=?2 \
    UNION \
    SELECT o.observation_id FROM sessions s \
    CROSS JOIN session_links l ON l.session_id=s.session_id \
    CROSS JOIN observations o ON o.observation_id=l.item_id AND o.workspace_id=?1 \
    WHERE s.brief_item_id=?2 AND s.brief_item_id IS NOT NULL AND s.workspace_id=?1 AND l.item_id IS NOT NULL\
)";
// Indexed `forget --id --dry-run` preview excluding due rows. Plan pinned by journal::tests::plans.
// ?1 workspace, ?2 observation_id, ?3 now.
pub(super) const SNAPSHOT_PREVIEW_FORGET_ITEM_SQL: &str = "SELECT count(*),min(wall_start_utc),max(wall_start_utc) FROM (\
    SELECT o.observation_id,o.wall_start_utc FROM observations o WHERE o.workspace_id=?1 AND o.observation_id=?2 AND o.expires_at_utc>?3 \
    UNION \
    SELECT o.observation_id,o.wall_start_utc FROM sessions s \
    CROSS JOIN session_links l ON l.session_id=s.session_id \
    CROSS JOIN observations o ON o.observation_id=l.item_id AND o.workspace_id=?1 AND o.expires_at_utc>?3 \
    WHERE s.brief_item_id=?2 AND s.brief_item_id IS NOT NULL AND s.workspace_id=?1 AND l.item_id IS NOT NULL\
)";

fn parse_row_owned(row: &mut [Cell]) -> Result<(String, Record), String> {
    let (id, has_text, has_image, mut envelope) = compact::parse_row_owned(row)?;
    let record = Record {
        text_availability: if has_text { "expired" } else { "unavailable" },
        image_availability: if has_image { "expired" } else { "unavailable" },
        envelope: envelope.0.take(),
        text: None,
    };
    Ok((id, record))
}

pub(super) fn encode_id_array<S: AsRef<str> + serde::Serialize>(
    ids: &[S],
) -> Result<String, String> {
    let fast = ids.iter().all(|id| {
        id.as_ref()
            .bytes()
            .all(|b| b >= 0x20 && b != b'"' && b != b'\\')
    });
    if !fast {
        return serde_json::to_string(ids).map_err(|_| "journal_read_failed".into());
    }
    let cap: usize = 2 + ids.iter().map(|id| id.as_ref().len() + 3).sum::<usize>();
    let mut out = String::with_capacity(cap);
    out.push('[');
    for (idx, id) in ids.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push('"');
        out.push_str(id.as_ref());
        out.push('"');
    }
    out.push(']');
    Ok(out)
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
    let feeders = if filter.feeders.is_empty() {
        "[]".to_owned()
    } else {
        serde_json::to_string(&filter.feeders).map_err(|_| "read_filter_invalid")?
    };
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

/// Returns `true` when `query` carries no natural-language semantic signal
/// (pure punctuation, hex SHAs / digests, or UUIDs) so semantic embedding and
/// vector fusion can be skipped in favor of exact FTS5 lookup.
pub(crate) fn should_skip_semantic_query(query: &str) -> bool {
    let mut saw_token = false;
    for token in query.split_whitespace() {
        if !token.chars().any(char::is_alphanumeric) {
            continue;
        }
        saw_token = true;
        if !(is_hex_sha_token(token) || is_uuid_token(token)) {
            return false;
        }
    }
    let _ = saw_token;
    true
}

fn is_hex_sha_token(token: &str) -> bool {
    let (has_prefix, rest) = match token
        .strip_prefix("0x")
        .or_else(|| token.strip_prefix("0X"))
    {
        Some(rest) => (true, rest),
        None => (false, token),
    };
    if rest.is_empty() || rest.len() > 128 || !rest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    if has_prefix {
        return rest.len() >= 4;
    }
    let has_digit = rest.bytes().any(|b| b.is_ascii_digit());
    (rest.len() >= 7 && has_digit) || rest.len() >= 8
}

fn is_uuid_token(token: &str) -> bool {
    let bytes = token.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (idx, &b) in bytes.iter().enumerate() {
        if matches!(idx, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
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
    let kept: Vec<&str> = terms
        .into_iter()
        .filter(|term| term.chars().any(char::is_alphanumeric))
        .collect();
    // Quoted terms with a trailing-only prefix star for `AND` queries (so completed
    // non-trailing words do exact posting-list seeks without wide prefix merges).
    // Doubled quotes keep FTS5 operators inert.
    let trailing_only = join == " AND ";
    let mut expression = Zeroizing::new(String::new());
    for (idx, term) in kept.iter().enumerate() {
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
        if !trailing_only || idx + 1 == kept.len() {
            expression.push('*');
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_skip_semantic_query_skips_hex_shas_uuids_and_punctuation_only() {
        // Pure punctuation / empty
        for q in ["", "   ", "...", "!!! ---", "() \" *"] {
            assert!(should_skip_semantic_query(q), "expected skip for {q:?}");
        }
        // Hex SHAs / digests
        for q in [
            "2d9fdf0",
            "2d9fdf0aaef4304a00195bc39869312c378afa7d",
            "8640c653acadf665cce6331646f60b5b74a4690746f2c4a2d8f688a0570a0c0c",
            "0xdeadbeef",
            "0X1a2b",
            "deadbeef",
            "2d9fdf0 94708a3",
        ] {
            assert!(should_skip_semantic_query(q), "expected skip for {q:?}");
        }
        // UUIDs
        for q in [
            "550e8400-e29b-41d4-a716-446655440000",
            "00000000-0000-4000-8000-000000000001",
            "550E8400-E29B-41D4-A716-446655440000",
        ] {
            assert!(should_skip_semantic_query(q), "expected skip for {q:?}");
        }
        // Natural-language words (including short hex-letter English words) must NOT skip
        for q in [
            "cafe",
            "feed",
            "facade",
            "defaced",
            "oauth token refresh",
            "commit 2d9fdf0 oauth",
            "sqlite index",
            "550e8400-e29b-41d4-a716-44665544000", // truncated UUID, not valid
            "550e8400-e29b-41d4-a716-44665544000g", // non-hex char
        ] {
            assert!(
                !should_skip_semantic_query(q),
                "must NOT skip semantic for {q:?}"
            );
        }
    }

    #[test]
    fn keyword_query_uses_trailing_prefix_for_and_and_per_term_for_or() {
        assert_eq!(
            keyword_query("sqlit", " AND ").unwrap().unwrap().as_str(),
            "\"sqlit\"*"
        );
        assert_eq!(
            keyword_query("hello sqlit", " AND ")
                .unwrap()
                .unwrap()
                .as_str(),
            "\"hello\" AND \"sqlit\"*"
        );
        assert_eq!(
            keyword_query("sqlite index", " AND ")
                .unwrap()
                .unwrap()
                .as_str(),
            "\"sqlite\" AND \"index\"*"
        );
        assert_eq!(
            keyword_query("alpha beta", " OR ")
                .unwrap()
                .unwrap()
                .as_str(),
            "\"alpha\"* OR \"beta\"*"
        );
    }
}
