-- Journal format 5 -> 6, after compacted envelopes and int8 vectors are copied.
-- Same transaction as migrate_6.sql.
DROP TABLE embedding;
DROP TABLE observations;
DROP TABLE payloads;
DROP TABLE coverage_gaps;
ALTER TABLE payloads_v6 RENAME TO payloads;
ALTER TABLE observations_v6 RENAME TO observations;
ALTER TABLE coverage_gaps_v6 RENAME TO coverage_gaps;
ALTER TABLE embedding_v6 RENAME TO embedding;
DROP INDEX IF EXISTS payload_refs_by_payload;
CREATE INDEX payload_refs_by_payload ON observation_payloads(payload_id,workspace_id,modality,observation_id,expires_at_utc);
CREATE INDEX observations_by_scope_time ON observations(workspace_id,wall_start_utc,device_sequence,expires_at_utc,feeder);
CREATE INDEX observations_by_workspace_sequence ON observations(workspace_id,device_sequence);
CREATE INDEX observations_by_source_time ON observations(source_id,wall_start_utc);
CREATE INDEX observations_by_source_locator ON observations(source_id,workspace_id,locator,wall_start_utc,expires_at_utc,observation_id);
CREATE INDEX observations_by_expiry ON observations(expires_at_utc);
CREATE TABLE sessions (
  session_id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL DEFAULT 'agents' REFERENCES workspaces(workspace_id),
  slug TEXT NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('draft','active','paused','committed','discarded','expired')),
  mode TEXT NOT NULL DEFAULT 'walkthrough',
  brief_item_id TEXT REFERENCES observations(observation_id) ON DELETE CASCADE,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  committed_at TEXT,
  UNIQUE(workspace_id, slug)
) STRICT;
CREATE INDEX sessions_by_workspace_updated ON sessions(workspace_id,updated_at);
CREATE TABLE session_links (
  session_id TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
  item_id TEXT REFERENCES observations(observation_id) ON DELETE CASCADE,
  anchor TEXT,
  relation TEXT NOT NULL CHECK(relation IN ('anchor','evidence','pinned','cited','produced')),
  caption TEXT,
  created_at TEXT NOT NULL
) STRICT;
CREATE INDEX session_links_by_session ON session_links(session_id);
CREATE INDEX session_links_by_item ON session_links(item_id);
CREATE INDEX session_links_by_anchor ON session_links(anchor);
CREATE TABLE session_frames (
  frame_id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
  item_id TEXT REFERENCES observations(observation_id) ON DELETE CASCADE,
  seq INTEGER NOT NULL,
  scene_id INTEGER,
  width INTEGER NOT NULL,
  height INTEGER NOT NULL,
  relation TEXT NOT NULL CHECK(relation IN ('pinned','cited','evidence')),
  caption TEXT NOT NULL,
  png_bytes BLOB NOT NULL,
  created_at TEXT NOT NULL
) STRICT;
CREATE INDEX session_frames_by_session ON session_frames(session_id, seq);
CREATE TABLE appshot_meta (observation_id TEXT PRIMARY KEY REFERENCES observations(observation_id) ON DELETE CASCADE, tiled_dhash BLOB CHECK(tiled_dhash IS NULL OR length(tiled_dhash)=128), pinned INTEGER NOT NULL DEFAULT 0 CHECK(pinned IN (0,1))) STRICT;
UPDATE schema_meta SET value='6' WHERE key='schema_version';
