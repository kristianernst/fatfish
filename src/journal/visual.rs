//! Visual similarity index scan and Hamming distance engine over `appshot_meta.tiled_dhash`.
//!
//! `appshot_meta.tiled_dhash` (128 bytes = 16 little-endian `u64` tile hashes) outlives
//! the 7-day image payload ring eviction and remains live for the full 30-day text retention
//! window. Scans keyset-page across `> 1,000` rows (`Connection::query`'s page ceiling) and
//! evaluate exact 16-tile popcount distance without requiring a retained image blob.

use std::collections::{BTreeSet, HashMap};

use crate::appshot::TiledDhash;
use crate::ids::WorkspaceId;
use crate::storage::{Cell, Param};

use super::hybrid::partial_top_k;
use super::read::{QUERY_PAGE, encode_id_array, has_expired_observations};
use super::{Journal, Record, canonical, integer, text, wall_utc};

/// Chunk size for batched `dhash_by_observation_ids` and `wall_start_utc` lookups.
/// 250 rows x (36 B id + 128 B dHash) ~= 41 KiB << `Connection::query`'s 16 MiB cap.
const DHASH_BATCH_CHUNK: usize = 250;

/// Single-row `tiled_dhash` lookup preserving distinction between missing/expired observation
/// (0 rows) and existing observation without a 128-byte `tiled_dhash` (`NULL`).
const ITEM_DHASH_SQL: &str = "SELECT m.tiled_dhash \
    FROM observations o \
    LEFT JOIN appshot_meta m ON m.observation_id=o.observation_id \
    WHERE o.observation_id=?1 AND o.workspace_id=?2 AND o.expires_at_utc>?3";

/// Fast sequential `appshot_meta` scan used when there are no expired observations, no other
/// workspaces, and no `--since` bound: avoids touching the larger `observations` table pages
/// until only the winning candidates need `wall_start_utc`.
const SCAN_FAST_SQL: &str = "SELECT rowid, observation_id, tiled_dhash \
    FROM appshot_meta \
    WHERE rowid>?1 AND length(tiled_dhash)=128 \
    ORDER BY rowid ASC \
    LIMIT 1000";

/// General keyset-paged scan joining `appshot_meta` with live non-expired `observations`.
/// ?1 workspace, ?2 now, ?3 canonical since ('' for none), ?4 after_rowid.
const SCAN_JOINED_SQL: &str = "SELECT m.rowid, m.observation_id, m.tiled_dhash, o.wall_start_utc \
    FROM appshot_meta m \
    CROSS JOIN observations o ON o.observation_id=m.observation_id AND o.workspace_id=?1 \
    WHERE m.rowid>?4 \
      AND length(m.tiled_dhash)=128 \
      AND o.expires_at_utc>?2 \
      AND o.wall_start_utc>=?3 \
    ORDER BY m.rowid ASC \
    LIMIT 1000";

/// Batched `tiled_dhash` lookup for a set of live observation IDs.
/// ?1 workspace, ?2 now, ?3 JSON array of observation ids.
const DHASH_BY_IDS_SQL: &str = "SELECT m.observation_id, m.tiled_dhash \
    FROM json_each(?3) j \
    CROSS JOIN appshot_meta m ON m.observation_id=j.value \
    CROSS JOIN observations o ON o.observation_id=m.observation_id AND o.workspace_id=?1 \
    WHERE o.expires_at_utc>?2 AND length(m.tiled_dhash)=128";

/// Batched `wall_start_utc` hydration for winning candidate IDs after the fast `appshot_meta` scan.
/// ?1 workspace, ?2 now, ?3 JSON array of observation ids.
const WALL_BY_IDS_SQL: &str = "SELECT o.observation_id, o.wall_start_utc \
    FROM json_each(?3) j \
    CROSS JOIN observations o ON o.observation_id=j.value AND o.workspace_id=?1 \
    WHERE o.expires_at_utc>?2";

/// Visual perceptual distance between two 4x4 tiled dHashes (16 x 64 = 1024 bits).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VisualDistance {
    /// Total Hamming bit difference across all 16 tiles (`0..=1024`).
    pub total_bits: u32,
    /// Normalized visual distance in `[0.0, 1.0]` (`total_bits / 1024.0`).
    pub distance: f64,
    /// Number of tiles (`0..=16`) whose per-tile Hamming distance strictly exceeds
    /// the tile noise floor.
    pub changed_tiles: u8,
}

impl VisualDistance {
    /// Computes exact 16-tile Hamming distance and changed-tile count using 16 `u64::count_ones`.
    #[inline]
    pub fn between(a: &TiledDhash, b: &TiledDhash, tile_bit_threshold: u32) -> Self {
        let mut total_bits = 0u32;
        let mut changed_tiles = 0u8;
        for (&ta, &tb) in a.0.iter().zip(b.0.iter()) {
            let bits = (ta ^ tb).count_ones();
            total_bits += bits;
            if bits > tile_bit_threshold {
                changed_tiles += 1;
            }
        }
        Self {
            total_bits,
            distance: f64::from(total_bits) / 1024.0,
            changed_tiles,
        }
    }

    /// Computes exact 16-tile Hamming distance directly from a 128-byte LE `tiled_dhash` blob.
    #[inline]
    pub fn from_bytes(query: &TiledDhash, blob: &[u8; 128], tile_bit_threshold: u32) -> Self {
        let mut total_bits = 0u32;
        let mut changed_tiles = 0u8;
        for (i, &qa) in query.0.iter().enumerate() {
            let off = i * 8;
            let qb = u64::from_le_bytes([
                blob[off],
                blob[off + 1],
                blob[off + 2],
                blob[off + 3],
                blob[off + 4],
                blob[off + 5],
                blob[off + 6],
                blob[off + 7],
            ]);
            let bits = (qa ^ qb).count_ones();
            total_bits += bits;
            if bits > tile_bit_threshold {
                changed_tiles += 1;
            }
        }
        Self {
            total_bits,
            distance: f64::from(total_bits) / 1024.0,
            changed_tiles,
        }
    }

    /// Per-tile Hamming distances (`0..=64` for each of the 16 tiles).
    pub fn per_tile_bits(a: &TiledDhash, b: &TiledDhash) -> [u32; 16] {
        let mut out = [0u32; 16];
        for (slot, (&ta, &tb)) in out.iter_mut().zip(a.0.iter().zip(b.0.iter())) {
            *slot = (ta ^ tb).count_ones();
        }
        out
    }
}

/// One ranked match from [`Journal::similar_by_dhash`].
#[derive(Clone, Debug, PartialEq)]
pub struct SimilarRow {
    pub observation_id: String,
    pub wall_start_utc: String,
    pub metrics: VisualDistance,
}

impl Journal {
    /// Looks up `id`'s 128-byte `tiled_dhash` if the observation is live (non-expired).
    ///
    /// - `Ok(None)` when the observation does not exist or has expired (`not_found`).
    /// - `Ok(Some(None))` when the observation exists but has no `tiled_dhash` (`image_not_found`).
    /// - `Ok(Some(Some(hash)))` when a 128-byte `tiled_dhash` is present (even if its image
    ///   payload was already evicted or expired after 7 days).
    pub fn item_dhash(
        &self,
        workspace: &WorkspaceId,
        id: &str,
    ) -> Result<Option<Option<TiledDhash>>, String> {
        let now = canonical(&self.now())?;
        let rows = self.db.query(
            ITEM_DHASH_SQL,
            &[
                Param::Text(id),
                Param::Text(workspace.as_str()),
                Param::Text(&now),
            ],
        )?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let dhash = match &row[0] {
            Cell::Blob(bytes) => {
                let arr: Option<&[u8; 128]> = bytes.as_slice().try_into().ok();
                arr.map(TiledDhash::from_bytes)
            }
            Cell::Null => None,
            _ => return Err("journal_column_type".into()),
        };
        Ok(Some(dhash))
    }

    /// Batch-fetches 128-byte `tiled_dhash` values for live non-expired observations in `ids`.
    /// Omits missing, expired, or hash-less IDs; does not require a retained image payload.
    pub fn dhash_by_observation_ids(
        &self,
        workspace: &WorkspaceId,
        ids: &[&str],
    ) -> Result<HashMap<String, TiledDhash>, String> {
        let mut unique = Vec::with_capacity(ids.len());
        let mut seen = BTreeSet::new();
        for &id in ids {
            if seen.insert(id) {
                unique.push(id);
            }
        }
        if unique.is_empty() {
            return Ok(HashMap::new());
        }
        let now = canonical(&self.now())?;
        let mut out = HashMap::with_capacity(unique.len());
        for chunk in unique.chunks(DHASH_BATCH_CHUNK) {
            let encoded = encode_id_array(chunk)?;
            let rows = self.db.query(
                DHASH_BY_IDS_SQL,
                &[
                    Param::Text(workspace.as_str()),
                    Param::Text(&now),
                    Param::Text(&encoded),
                ],
            )?;
            for row in rows {
                let obs_id = text(&row[0])?.to_owned();
                if let Cell::Blob(bytes) = &row[1]
                    && let Ok(arr) = <&[u8; 128]>::try_from(bytes.as_slice())
                {
                    out.insert(obs_id, TiledDhash::from_bytes(arr));
                }
            }
        }
        Ok(out)
    }

    /// Scans all live `appshot_meta` rows carrying a 128-byte `tiled_dhash` and returns up to
    /// `limit` nearest matches with `distance <= max_distance`, ordered nearest first
    /// (tie-break by newest `wall_start_utc`, then `observation_id` ascending).
    ///
    /// Never returns `exclude_id` and does not require the image payload to still be retained.
    #[allow(clippy::too_many_arguments)]
    pub fn similar_by_dhash(
        &self,
        workspace: &WorkspaceId,
        query_dhash: &TiledDhash,
        exclude_id: Option<&str>,
        max_distance: f64,
        since: Option<&str>,
        limit: usize,
        tile_bit_threshold: u32,
    ) -> Result<Vec<SimilarRow>, String> {
        if !max_distance.is_finite() || !(0.0..=1.0).contains(&max_distance) {
            return Err("inspector_query_invalid".into());
        }
        if limit == 0 {
            return Ok(Vec::new());
        }
        let now = canonical(&self.now())?;
        let since_canon = since.map(canonical).transpose()?;
        let max_bits = ((max_distance * 1024.0) + 1e-12).floor() as u32;

        let single_live_ws = since_canon.is_none()
            && !has_expired_observations(&self.db, &now)?
            && self.is_only_workspace(workspace)?;

        if single_live_ws {
            return self.scan_similar_fast(
                workspace,
                &now,
                query_dhash,
                exclude_id,
                max_bits,
                max_distance,
                limit,
                tile_bit_threshold,
            );
        }

        let since_str = since_canon.as_deref().unwrap_or("");
        let mut after_rowid = 0i64;
        let mut matches: Vec<SimilarRow> = Vec::new();
        loop {
            let rows = self.db.query(
                SCAN_JOINED_SQL,
                &[
                    Param::Text(workspace.as_str()),
                    Param::Text(&now),
                    Param::Text(since_str),
                    Param::Integer(after_rowid),
                ],
            )?;
            let count = rows.len();
            for row in rows {
                let rowid = integer(row[0].clone())?;
                after_rowid = rowid;
                let obs_id = text(&row[1])?;
                if exclude_id == Some(obs_id) {
                    continue;
                }
                let Cell::Blob(blob) = &row[2] else {
                    continue;
                };
                let Ok(arr) = <&[u8; 128]>::try_from(blob.as_slice()) else {
                    continue;
                };
                let metrics = VisualDistance::from_bytes(query_dhash, arr, tile_bit_threshold);
                if metrics.total_bits <= max_bits && metrics.distance <= max_distance {
                    matches.push(SimilarRow {
                        observation_id: obs_id.to_owned(),
                        wall_start_utc: text(&row[3])?.to_owned(),
                        metrics,
                    });
                }
            }
            if count < QUERY_PAGE {
                break;
            }
        }

        partial_top_k(&mut matches, limit, compare_similar_rows);
        Ok(matches)
    }

    /// Like [`Self::similar_by_dhash`], hydrating full [`Record`]s (including accurate
    /// `image_availability`) in exact ranked order.
    #[allow(clippy::too_many_arguments)]
    pub fn similar_records(
        &self,
        workspace: &WorkspaceId,
        query_dhash: &TiledDhash,
        exclude_id: Option<&str>,
        max_distance: f64,
        since: Option<&str>,
        limit: usize,
        tile_bit_threshold: u32,
    ) -> Result<Vec<(Record, VisualDistance)>, String> {
        let ranked = self.similar_by_dhash(
            workspace,
            query_dhash,
            exclude_id,
            max_distance,
            since,
            limit,
            tile_bit_threshold,
        )?;
        if ranked.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<&str> = ranked.iter().map(|r| r.observation_id.as_str()).collect();
        let mut by_id: HashMap<&str, VisualDistance> = ranked
            .iter()
            .map(|r| (r.observation_id.as_str(), r.metrics))
            .collect();
        let records = self.items(workspace, &ids)?;
        let mut out = Vec::with_capacity(records.len());
        for record in records {
            if let Some(obs_id) = record.envelope["observation_id"].as_str()
                && let Some(metrics) = by_id.remove(obs_id)
            {
                out.push((record, metrics));
            }
        }
        Ok(out)
    }

    /// Finds the nearest earlier observation within `window_secs` whose `tiled_dhash` is
    /// within `max_distance` of `query_dhash` (excluding `exclude_id`).
    pub fn find_nearest_prior_dhash(
        &self,
        workspace: &WorkspaceId,
        query_dhash: &TiledDhash,
        max_distance: f64,
        window_secs: u64,
        exclude_id: Option<&str>,
    ) -> Result<Option<String>, String> {
        let since_ns = self
            .wall_now_ns()
            .saturating_sub(window_secs.saturating_mul(1_000_000_000));
        let since = wall_utc(since_ns);
        let rows = self.similar_by_dhash(
            workspace,
            query_dhash,
            exclude_id,
            max_distance,
            Some(&since),
            1,
            0,
        )?;
        Ok(rows.into_iter().next().map(|r| r.observation_id))
    }

    fn is_only_workspace(&self, workspace: &WorkspaceId) -> Result<bool, String> {
        Ok(self.db.scalar(
            "SELECT NOT EXISTS(SELECT 1 FROM workspaces WHERE workspace_id!=?1)",
            &[Param::Text(workspace.as_str())],
        )? != Cell::Integer(0))
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_similar_fast(
        &self,
        workspace: &WorkspaceId,
        now: &str,
        query_dhash: &TiledDhash,
        exclude_id: Option<&str>,
        max_bits: u32,
        max_distance: f64,
        limit: usize,
        tile_bit_threshold: u32,
    ) -> Result<Vec<SimilarRow>, String> {
        let mut after_rowid = 0i64;
        let mut candidates: Vec<(String, VisualDistance)> = Vec::new();
        loop {
            let rows = self
                .db
                .query(SCAN_FAST_SQL, &[Param::Integer(after_rowid)])?;
            let count = rows.len();
            for row in rows {
                let rowid = integer(row[0].clone())?;
                after_rowid = rowid;
                let obs_id = text(&row[1])?;
                if exclude_id == Some(obs_id) {
                    continue;
                }
                let Cell::Blob(blob) = &row[2] else {
                    continue;
                };
                let Ok(arr) = <&[u8; 128]>::try_from(blob.as_slice()) else {
                    continue;
                };
                let metrics = VisualDistance::from_bytes(query_dhash, arr, tile_bit_threshold);
                if metrics.total_bits <= max_bits && metrics.distance <= max_distance {
                    candidates.push((obs_id.to_owned(), metrics));
                }
            }
            if count < QUERY_PAGE {
                break;
            }
        }
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        // Retain all strictly better items plus all ties at the `limit`-th smallest distance so
        // `wall_start_utc` tie-breaking matches an unpruned scan exactly.
        if candidates.len() > limit {
            candidates.select_nth_unstable_by_key(limit - 1, |(_, m)| m.total_bits);
            let cut_bits = candidates[limit - 1].1.total_bits;
            candidates.retain(|(_, m)| m.total_bits <= cut_bits);
        }

        let mut walls: HashMap<String, String> = HashMap::with_capacity(candidates.len());
        for chunk in candidates.chunks(DHASH_BATCH_CHUNK) {
            let ids: Vec<&str> = chunk.iter().map(|(id, _)| id.as_str()).collect();
            let encoded = encode_id_array(&ids)?;
            let rows = self.db.query(
                WALL_BY_IDS_SQL,
                &[
                    Param::Text(workspace.as_str()),
                    Param::Text(now),
                    Param::Text(&encoded),
                ],
            )?;
            for row in rows {
                walls.insert(text(&row[0])?.to_owned(), text(&row[1])?.to_owned());
            }
        }

        let mut out: Vec<SimilarRow> = candidates
            .into_iter()
            .filter_map(|(id, metrics)| {
                let wall = walls.remove(&id)?;
                Some(SimilarRow {
                    observation_id: id,
                    wall_start_utc: wall,
                    metrics,
                })
            })
            .collect();
        partial_top_k(&mut out, limit, compare_similar_rows);
        Ok(out)
    }
}

fn compare_similar_rows(a: &SimilarRow, b: &SimilarRow) -> std::cmp::Ordering {
    a.metrics
        .total_bits
        .cmp(&b.metrics.total_bits)
        .then_with(|| b.wall_start_utc.cmp(&a.wall_start_utc))
        .then_with(|| a.observation_id.cmp(&b.observation_id))
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use crate::clock::ManualClock;
    use crate::ids::WorkspaceId;
    use crate::storage::{Param, VerifiedCipher};

    use super::*;

    fn synthetic_dhash(seed: u64) -> TiledDhash {
        let mut tiles = [0u64; 16];
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0xbf58_476d_1ce4_e5b9;
        for slot in &mut tiles {
            x ^= x >> 30;
            x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
            x ^= x >> 27;
            x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
            x ^= x >> 31;
            *slot = x;
        }
        TiledDhash(tiles)
    }

    fn flip_bits(base: &TiledDhash, flips: &[(usize, u32)]) -> TiledDhash {
        let mut tiles = base.0;
        for &(tile, bit) in flips {
            tiles[tile] ^= 1u64 << bit;
        }
        TiledDhash(tiles)
    }

    #[test]
    fn visual_distance_matches_tiled_dhash_and_counts_changed_tiles() {
        let a = synthetic_dhash(42);
        // Tile 0: 1 bit (below threshold 2), Tile 3: 3 bits (above 2), Tile 9: 5 bits (above 2)
        let b = flip_bits(
            &a,
            &[
                (0, 0),
                (3, 1),
                (3, 2),
                (3, 3),
                (9, 4),
                (9, 5),
                (9, 6),
                (9, 7),
                (9, 8),
            ],
        );
        let d_between = VisualDistance::between(&a, &b, 2);
        let d_bytes = VisualDistance::from_bytes(&a, &b.to_bytes(), 2);
        assert_eq!(d_between, d_bytes);
        assert_eq!(d_between.total_bits, 9);
        assert_eq!(d_between.distance, a.normalized_distance(&b));
        assert_eq!(d_between.changed_tiles, 2);

        let d_zero_floor = VisualDistance::between(&a, &b, 0);
        assert_eq!(d_zero_floor.changed_tiles, 3);
    }

    #[test]
    fn scan_10000_encrypted_appshot_rows_pages_cleanly_and_meets_25ms_release_budget() {
        let dir = std::env::temp_dir().join(format!(
            "fatfish-visual-10k-{}",
            crate::storage::host::random_uuid().unwrap()
        ));
        let key = crate::storage::host::random_key().unwrap();
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let now_ns = 1_791_504_000_000_000_000u64; // 2026-10-09T00:00:00Z
        let clock = Box::new(ManualClock::new(now_ns));
        let mut journal =
            Journal::open_clocked(&cipher, &dir, key.as_ref(), true, Some(clock), None).unwrap();

        let ws = WorkspaceId::parse("agents").unwrap();
        let src = crate::ids::SourceId::parse("fa7f1500-0000-4000-8000-000000000003").unwrap();
        let approved = serde_json::json!({
            "source_id": src.as_str(),
            "kind": "agent",
            "identity_method": "agent_feeder",
            "agent": {"feeder": "window"},
            "approved_label": null,
            "approved_locator": null
        });
        journal.register_source(&ws, &src, &approved).unwrap();

        let query_hash = synthetic_dhash(999_999);
        let target_near_1 = flip_bits(&query_hash, &[(0, 0), (0, 1), (0, 2), (1, 0)]); // 4 bits
        let target_near_2 = flip_bits(&query_hash, &[(2, 0), (2, 1), (2, 2), (2, 3)]); // 4 bits (newer tie)
        let target_mid = flip_bits(
            &query_hash,
            &[
                (0, 0),
                (0, 1),
                (0, 2),
                (0, 3),
                (1, 0),
                (1, 1),
                (1, 2),
                (1, 3),
                (2, 0),
                (2, 1),
            ],
        ); // 10 bits

        let env_json = r#"{"schema_version":1,"source":{"kind":"agent","identity_method":"agent_feeder","agent":{"feeder":"window"}},"authorization":{"policy_version":1,"grant_ids":["agents-window-text"]},"trigger":"source_changed","actor":"unknown","capture_group_id":"00000000-0000-4000-8000-000000000009","temporal_relation":"time_adjacent","representations":[],"modality_status":{"text":"available","image":"available"}}"#;
        let expires = "2026-11-08T00:00:00.000000000Z";

        journal.db.execute("BEGIN IMMEDIATE", &[]).unwrap();
        for i in 1..=10_000i64 {
            let obs_id = format!("00000000-0000-4000-8000-{i:012}");
            let wall = format!(
                "2026-10-08T{:02}:{:02}:{:02}.{:09}Z",
                (i / 3600) % 24,
                (i / 60) % 60,
                i % 60,
                (i % 1000) * 1_000_000
            );
            let hash = match i {
                100 => query_hash,
                2500 => target_near_1,
                8500 => target_near_2,
                9999 => target_mid,
                _ => synthetic_dhash(i as u64),
            };
            let bytes = hash.to_bytes();
            journal
                .db
                .execute(
                    "INSERT INTO observations(observation_id,workspace_id,source_id,device_id,device_sequence,boot_id,adapter_submission_id,policy_epoch,source_epoch,session_epoch,wall_start_utc,wall_end_utc,monotonic_start_ns,monotonic_end_ns,clock_domain_id,envelope_json,locator,feeder,expires_at_utc) VALUES(?1,'agents',?2,'00000000-0000-4000-8000-000000000001',?3,'00000000-0000-4000-8000-000000000003',?1,0,0,0,?4,?4,?3,?3,'00000000-0000-4000-8000-000000000003',?5,'Editor','window',?6)",
                    &[
                        Param::Text(&obs_id),
                        Param::Text(src.as_str()),
                        Param::Integer(i),
                        Param::Text(&wall),
                        Param::Text(env_json),
                        Param::Text(expires),
                    ],
                )
                .unwrap();
            journal
                .db
                .execute(
                    "INSERT INTO appshot_meta(observation_id, tiled_dhash, pinned) VALUES(?1, ?2, 0)",
                    &[Param::Text(&obs_id), Param::Blob(&bytes)],
                )
                .unwrap();
        }
        journal
            .db
            .execute(
                "UPDATE control_state SET next_device_sequence=10001 WHERE singleton=1",
                &[],
            )
            .unwrap();
        journal.db.execute("COMMIT", &[]).unwrap();

        let query_id = "00000000-0000-4000-8000-000000000100";
        // Warm up page cache once, then measure median across 5 runs (both fast and joined paths).
        let warmup = journal
            .similar_by_dhash(&ws, &query_hash, Some(query_id), 0.20, None, 10, 2)
            .unwrap();
        assert_eq!(warmup.len(), 3, "expected 3 matches, got {warmup:?}");
        // Nearest first; tie between 8500 (newer) and 2500 (older) breaks by newest wall_start_utc.
        assert_eq!(
            warmup[0].observation_id,
            "00000000-0000-4000-8000-000000008500"
        );
        assert_eq!(
            warmup[1].observation_id,
            "00000000-0000-4000-8000-000000002500"
        );
        assert_eq!(
            warmup[2].observation_id,
            "00000000-0000-4000-8000-000000009999"
        );

        // Joined path (`since` set) must agree on every matching row >= since.
        let joined = journal
            .similar_by_dhash(
                &ws,
                &query_hash,
                Some(query_id),
                0.20,
                Some("2026-10-08T00:00:00Z"),
                10,
                2,
            )
            .unwrap();
        assert_eq!(joined, warmup);

        let mut fast_samples_ms = Vec::with_capacity(5);
        for _ in 0..5 {
            let t0 = Instant::now();
            let res = journal
                .similar_by_dhash(&ws, &query_hash, Some(query_id), 0.20, None, 10, 2)
                .unwrap();
            fast_samples_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(res.len(), 3);
        }
        fast_samples_ms.sort_by(f64::total_cmp);
        let median_fast_ms = fast_samples_ms[2];

        let mut joined_samples_ms = Vec::with_capacity(5);
        for _ in 0..5 {
            let t0 = Instant::now();
            let res = journal
                .similar_by_dhash(
                    &ws,
                    &query_hash,
                    Some(query_id),
                    0.20,
                    Some("2026-10-08T00:00:00Z"),
                    10,
                    2,
                )
                .unwrap();
            joined_samples_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(res.len(), 3);
        }
        joined_samples_ms.sort_by(f64::total_cmp);
        let median_joined_ms = joined_samples_ms[2];

        println!(
            "[visual 10k scan] fast median = {median_fast_ms:.2} ms, joined median = {median_joined_ms:.2} ms"
        );
        #[cfg(not(debug_assertions))]
        {
            assert!(
                median_fast_ms <= 25.0,
                "10k fast visual scan took {median_fast_ms:.2} ms (budget <= 25 ms)"
            );
            assert!(
                median_joined_ms <= 25.0,
                "10k joined visual scan took {median_joined_ms:.2} ms (budget <= 25 ms)"
            );
        }
        #[cfg(debug_assertions)]
        {
            assert!(
                median_fast_ms <= 250.0,
                "debug 10k fast visual scan unexpectedly slow: {median_fast_ms:.2} ms"
            );
        }

        drop(journal);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn visual_queries_respect_expiry_and_workspace_boundaries() {
        let dir = std::env::temp_dir().join(format!(
            "fatfish-visual-scope-{}",
            crate::storage::host::random_uuid().unwrap()
        ));
        let key = crate::storage::host::random_key().unwrap();
        let cipher = VerifiedCipher::test_fixture().unwrap();
        let now_ns = 1_791_504_000_000_000_000u64; // 2026-10-09T00:00:00Z
        let clock = Box::new(ManualClock::new(now_ns));
        let mut journal =
            Journal::open_clocked(&cipher, &dir, key.as_ref(), true, Some(clock), None).unwrap();

        let ws_a = WorkspaceId::parse("agents").unwrap();
        let ws_b = WorkspaceId::parse("other").unwrap();
        let src_a = crate::ids::SourceId::parse("fa7f1500-0000-4000-8000-000000000003").unwrap();
        let src_b = crate::ids::SourceId::parse("fa7f1500-0000-4000-8000-000000000099").unwrap();
        for (ws, src) in [(&ws_a, &src_a), (&ws_b, &src_b)] {
            let approved = serde_json::json!({
                "source_id": src.as_str(),
                "kind": "agent",
                "identity_method": "agent_feeder",
                "agent": {"feeder": "window"},
                "approved_label": null,
                "approved_locator": null
            });
            journal.register_source(ws, src, &approved).unwrap();
        }

        let hash = synthetic_dhash(777);
        let bytes = hash.to_bytes();
        let env_json = r#"{"schema_version":1,"source":{"kind":"agent","identity_method":"agent_feeder","agent":{"feeder":"window"}},"authorization":{"policy_version":1,"grant_ids":["agents-window-text"]},"trigger":"source_changed","actor":"unknown","capture_group_id":"00000000-0000-4000-8000-000000000009","temporal_relation":"time_adjacent","representations":[],"modality_status":{"text":"available","image":"available"}}"#;

        let rows = [
            (
                "00000000-0000-4000-8000-000000000001",
                "agents",
                src_a.as_str(),
                1i64,
                "2026-10-08T10:00:00.000000000Z",
                "2026-11-08T00:00:00.000000000Z",
                true,
            ),
            (
                "00000000-0000-4000-8000-000000000002",
                "agents",
                src_a.as_str(),
                2i64,
                "2026-10-08T10:05:00.000000000Z",
                "2026-10-08T23:59:59.000000000Z", // expired!
                true,
            ),
            (
                "00000000-0000-4000-8000-000000000003",
                "other",
                src_b.as_str(),
                3i64,
                "2026-10-08T10:10:00.000000000Z",
                "2026-11-08T00:00:00.000000000Z", // different workspace!
                true,
            ),
            (
                "00000000-0000-4000-8000-000000000004",
                "agents",
                src_a.as_str(),
                4i64,
                "2026-10-08T10:15:00.000000000Z",
                "2026-11-08T00:00:00.000000000Z", // live, NULL tiled_dhash
                false,
            ),
        ];

        journal.db.execute("BEGIN IMMEDIATE", &[]).unwrap();
        for (id, ws, src, seq, wall, exp, has_hash) in rows {
            journal
                .db
                .execute(
                    "INSERT INTO observations(observation_id,workspace_id,source_id,device_id,device_sequence,boot_id,adapter_submission_id,policy_epoch,source_epoch,session_epoch,wall_start_utc,wall_end_utc,monotonic_start_ns,monotonic_end_ns,clock_domain_id,envelope_json,locator,feeder,expires_at_utc) VALUES(?1,?2,?3,'00000000-0000-4000-8000-000000000001',?4,'00000000-0000-4000-8000-000000000003',?1,0,0,0,?5,?5,?4,?4,'00000000-0000-4000-8000-000000000003',?6,'Editor','window',?7)",
                    &[
                        Param::Text(id),
                        Param::Text(ws),
                        Param::Text(src),
                        Param::Integer(seq),
                        Param::Text(wall),
                        Param::Text(env_json),
                        Param::Text(exp),
                    ],
                )
                .unwrap();
            let dhash_param = if has_hash {
                Param::Blob(&bytes)
            } else {
                Param::Null
            };
            journal
                .db
                .execute(
                    "INSERT INTO appshot_meta(observation_id, tiled_dhash, pinned) VALUES(?1, ?2, 0)",
                    &[Param::Text(id), dhash_param],
                )
                .unwrap();
        }
        journal.db.execute("COMMIT", &[]).unwrap();

        assert_eq!(
            journal
                .item_dhash(&ws_a, "00000000-0000-4000-8000-000000000001")
                .unwrap(),
            Some(Some(hash))
        );
        assert_eq!(
            journal
                .item_dhash(&ws_a, "00000000-0000-4000-8000-000000000002")
                .unwrap(),
            None
        );
        assert_eq!(
            journal
                .item_dhash(&ws_a, "00000000-0000-4000-8000-000000000003")
                .unwrap(),
            None
        );
        assert_eq!(
            journal
                .item_dhash(&ws_a, "00000000-0000-4000-8000-000000000004")
                .unwrap(),
            Some(None)
        );

        let batch = journal
            .dhash_by_observation_ids(
                &ws_a,
                &[
                    "00000000-0000-4000-8000-000000000001",
                    "00000000-0000-4000-8000-000000000002",
                    "00000000-0000-4000-8000-000000000003",
                    "00000000-0000-4000-8000-000000000004",
                ],
            )
            .unwrap();
        assert_eq!(batch.len(), 1);
        assert_eq!(
            batch.get("00000000-0000-4000-8000-000000000001"),
            Some(&hash)
        );

        // Neither expired row 2, cross-workspace row 3, nor NULL-hash row 4 may match.
        let similar = journal
            .similar_by_dhash(
                &ws_a,
                &hash,
                Some("00000000-0000-4000-8000-000000000001"),
                1.0,
                None,
                10,
                2,
            )
            .unwrap();
        assert!(similar.is_empty(), "{similar:?}");

        drop(journal);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
