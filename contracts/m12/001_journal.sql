-- Illustrative structural migration, not encrypted connection initialization.
-- Actual app MUST first key and verify its pinned SQLCipher connection.
-- Writer MUST maintain FTS and control/epoch barriers transactionally.
PRAGMA foreign_keys = ON;
PRAGMA temp_store = MEMORY;
PRAGMA secure_delete = ON;

CREATE TABLE schema_meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
) STRICT;
INSERT INTO schema_meta VALUES ('schema_version', '2');
INSERT INTO schema_meta VALUES ('digest_scheme_version', '1');

CREATE TABLE workspaces (
  workspace_id TEXT PRIMARY KEY,
  label TEXT NOT NULL,
  -- Opaque local custodian id for this store. Not an account, Apple ID, or sync principal.
  owner_principal_id TEXT NOT NULL CHECK(length(owner_principal_id) BETWEEN 8 AND 128)
) STRICT;

CREATE TABLE sources (
  source_id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id),
  kind TEXT NOT NULL CHECK(kind IN ('native','browser','editor','agent')),
  approved_identity_json TEXT NOT NULL CHECK(json_valid(approved_identity_json)),
  UNIQUE(source_id, workspace_id)
) STRICT;

CREATE TABLE payloads (
  payload_id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id),
  modality TEXT NOT NULL CHECK(modality IN ('text','image')),
  projection_version TEXT NOT NULL,
  encoding TEXT NOT NULL CHECK(encoding IN ('approved-text-json','image/png','image/webp')),
  digest_scheme_version INTEGER NOT NULL CHECK(digest_scheme_version>=1),
  keyed_digest BLOB NOT NULL CHECK(length(keyed_digest)=32),
  data BLOB NOT NULL,
  encoded_bytes INTEGER NOT NULL CHECK(encoded_bytes=length(data)),
  created_at_utc TEXT NOT NULL,
  CHECK((modality='text' AND encoding='approved-text-json' AND encoded_bytes BETWEEN 1 AND 524288)
     OR (modality='image' AND encoding='image/png' AND encoded_bytes BETWEEN 1 AND 4194304)
     OR (modality='image' AND encoding='image/webp' AND encoded_bytes BETWEEN 1 AND 1048576)),
  UNIQUE(workspace_id, modality, projection_version, encoding, digest_scheme_version, keyed_digest),
  UNIQUE(payload_id, workspace_id, modality)
) STRICT;

CREATE TABLE observations (
  observation_id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id),
  source_id TEXT NOT NULL,
  device_id TEXT NOT NULL,
  device_sequence INTEGER NOT NULL CHECK(device_sequence>0),
  boot_id TEXT NOT NULL,
  adapter_submission_id TEXT NOT NULL,
  policy_epoch INTEGER NOT NULL CHECK(policy_epoch>=0),
  source_epoch INTEGER NOT NULL CHECK(source_epoch>=0),
  session_epoch INTEGER NOT NULL CHECK(session_epoch>=0),
  wall_start_utc TEXT NOT NULL,
  wall_end_utc TEXT NOT NULL,
  monotonic_start_ns INTEGER NOT NULL CHECK(monotonic_start_ns>=0),
  monotonic_end_ns INTEGER NOT NULL CHECK(monotonic_end_ns>=monotonic_start_ns),
  clock_domain_id TEXT NOT NULL,
  envelope_json TEXT NOT NULL CHECK(json_valid(envelope_json)),
  -- Same value as json_extract(envelope_json,'$.item.locator'); NULL when the item has none.
  locator TEXT,
  FOREIGN KEY(source_id,workspace_id) REFERENCES sources(source_id,workspace_id),
  UNIQUE(observation_id,workspace_id),
  UNIQUE(device_id,device_sequence),
  UNIQUE(workspace_id,source_id,adapter_submission_id),
  CHECK(json_type(envelope_json,'$.observation_id') IS 'text' AND json_extract(envelope_json,'$.observation_id') IS observation_id),
  CHECK(json_type(envelope_json,'$.workspace_id') IS 'text' AND json_extract(envelope_json,'$.workspace_id') IS workspace_id),
  CHECK(json_type(envelope_json,'$.source.source_id') IS 'text' AND json_extract(envelope_json,'$.source.source_id') IS source_id),
  CHECK(json_type(envelope_json,'$.device_id') IS 'text' AND json_extract(envelope_json,'$.device_id') IS device_id),
  CHECK(json_type(envelope_json,'$.boot_id') IS 'text' AND json_extract(envelope_json,'$.boot_id') IS boot_id),
  CHECK(json_type(envelope_json,'$.adapter.submission_id') IS 'text' AND json_extract(envelope_json,'$.adapter.submission_id') IS adapter_submission_id),
  CHECK(json_type(envelope_json,'$.time.clock_domain_id') IS 'text' AND json_extract(envelope_json,'$.time.clock_domain_id') IS clock_domain_id),
  CHECK(json_type(envelope_json,'$.authorization.class') IS 'text' AND json_extract(envelope_json,'$.authorization.class') IS 'capture'),
  CHECK(json_type(envelope_json,'$.device_sequence') IS 'text' AND json_extract(envelope_json,'$.device_sequence') IS CAST(device_sequence AS TEXT)),
  CHECK(json_type(envelope_json,'$.authorization.policy_epoch') IS 'text' AND json_extract(envelope_json,'$.authorization.policy_epoch') IS CAST(policy_epoch AS TEXT)),
  CHECK(json_type(envelope_json,'$.authorization.source_epoch') IS 'text' AND json_extract(envelope_json,'$.authorization.source_epoch') IS CAST(source_epoch AS TEXT)),
  CHECK(json_type(envelope_json,'$.authorization.session_epoch') IS 'text' AND json_extract(envelope_json,'$.authorization.session_epoch') IS CAST(session_epoch AS TEXT))
) STRICT;

CREATE TABLE observation_payloads (
  observation_id TEXT NOT NULL,
  workspace_id TEXT NOT NULL,
  representation_id TEXT NOT NULL,
  modality TEXT NOT NULL CHECK(modality IN ('text','image')),
  payload_id TEXT NOT NULL,
  wall_start_utc TEXT NOT NULL,
  wall_end_utc TEXT NOT NULL,
  monotonic_start_ns INTEGER NOT NULL CHECK(monotonic_start_ns>=0),
  monotonic_end_ns INTEGER NOT NULL CHECK(monotonic_end_ns>=monotonic_start_ns),
  clock_domain_id TEXT NOT NULL,
  expires_at_utc TEXT NOT NULL,
  PRIMARY KEY(observation_id, representation_id),
  FOREIGN KEY(observation_id,workspace_id) REFERENCES observations(observation_id,workspace_id) ON DELETE CASCADE,
  FOREIGN KEY(payload_id,workspace_id,modality) REFERENCES payloads(payload_id,workspace_id,modality)
) STRICT;

CREATE TABLE coverage_gaps (
  gap_id TEXT PRIMARY KEY,
  device_id TEXT NOT NULL,
  wall_start_utc TEXT NOT NULL,
  wall_end_utc TEXT NOT NULL,
  reason TEXT NOT NULL CHECK(reason IN (
    'policy_excluded','paused','session_unverified','source_changed',
    'permission_missing','adapter_unavailable','timeout','queue_full',
    'storage_blocked','size_limit','sampling_gap')),
  modality TEXT NOT NULL CHECK(modality IN ('text','image','all')),
  -- `git` or `note` on a feeder-failure gap; NULL on other gaps (BRA-187).
  feeder TEXT CHECK(feeder IN ('git','note'))
  -- No source title, URL, input text, or path in a suppressed gap.
) STRICT;

CREATE TABLE control_state (
  singleton INTEGER PRIMARY KEY CHECK(singleton=1),
  paused INTEGER NOT NULL CHECK(paused IN (0,1)),
  policy_epoch INTEGER NOT NULL CHECK(policy_epoch>=0),
  next_device_sequence INTEGER NOT NULL CHECK(next_device_sequence>0),
  approved_policy_json TEXT NOT NULL CHECK(json_valid(approved_policy_json))
) STRICT;
INSERT INTO control_state VALUES (1,1,0,1,'{"capture_enabled":false}');

CREATE VIRTUAL TABLE text_search USING fts5(
  payload_id UNINDEXED,
  workspace_id UNINDEXED,
  body,
  tokenize='unicode61'
);
-- Required in a release build with compatible FTS5 (>=3.42).
-- Structural validators on older SQLite may skip ONLY this line and must report it.
INSERT INTO text_search(text_search,rank) VALUES('secure-delete',1);

CREATE INDEX observations_by_scope_time ON observations(workspace_id,wall_start_utc,device_sequence);
CREATE INDEX observations_by_workspace_sequence ON observations(workspace_id,device_sequence);
CREATE INDEX observations_by_source_time ON observations(source_id,wall_start_utc);
CREATE INDEX observations_by_source_locator ON observations(source_id,workspace_id,locator,wall_start_utc,observation_id);
CREATE INDEX payload_refs_by_expiry ON observation_payloads(expires_at_utc);
CREATE INDEX payload_refs_by_payload ON observation_payloads(payload_id);
-- M1 one-text+one-image validator. Identity is representation_id; drop this index to admit more than one per modality.
CREATE UNIQUE INDEX observation_payloads_m1_one_per_modality ON observation_payloads(observation_id, modality);
CREATE TABLE embedding (payload_id TEXT PRIMARY KEY REFERENCES payloads(payload_id), model_id TEXT NOT NULL, dim INTEGER NOT NULL CHECK(dim=256), dtype TEXT NOT NULL CHECK(dtype='f32'), vec BLOB NOT NULL CHECK(length(vec)=1024), created_at TEXT NOT NULL) STRICT;
CREATE TABLE appshot_meta (observation_id TEXT PRIMARY KEY REFERENCES observations(observation_id) ON DELETE CASCADE, tiled_dhash BLOB CHECK(tiled_dhash IS NULL OR length(tiled_dhash)=128), pinned INTEGER NOT NULL DEFAULT 0 CHECK(pinned IN (0,1))) STRICT;
