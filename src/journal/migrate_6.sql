-- Journal format 5 -> 6, before the Rust copy of compacted envelopes and int8 vectors.
-- Runs inside one transaction with foreign_keys=OFF; failures roll back to format 5.
CREATE TABLE payloads_v6 (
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
  dhash BLOB CHECK(dhash IS NULL OR length(dhash) IN (8,128)),
  CHECK((modality='text' AND encoding='approved-text-json' AND encoded_bytes BETWEEN 1 AND 524288 AND dhash IS NULL)
     OR (modality='image' AND encoding='image/png' AND encoded_bytes BETWEEN 1 AND 4194304)
     OR (modality='image' AND encoding='image/webp' AND encoded_bytes BETWEEN 1 AND 1048576)),
  UNIQUE(workspace_id, modality, projection_version, encoding, digest_scheme_version, keyed_digest),
  UNIQUE(payload_id, workspace_id, modality)
) STRICT;
INSERT INTO payloads_v6(rowid,payload_id,workspace_id,modality,projection_version,encoding,digest_scheme_version,keyed_digest,data,encoded_bytes,created_at_utc,dhash)
  SELECT rowid,payload_id,workspace_id,modality,projection_version,encoding,digest_scheme_version,keyed_digest,data,encoded_bytes,created_at_utc,NULL FROM payloads;

CREATE TABLE coverage_gaps_v6 (
  gap_id TEXT PRIMARY KEY,
  device_id TEXT NOT NULL,
  wall_start_utc TEXT NOT NULL,
  wall_end_utc TEXT NOT NULL,
  reason TEXT NOT NULL CHECK(reason IN (
    'policy_excluded','paused','session_unverified','source_changed',
    'permission_missing','adapter_unavailable','timeout','queue_full',
    'storage_blocked','size_limit','sampling_gap')),
  modality TEXT NOT NULL CHECK(modality IN ('text','image','all')),
  feeder TEXT CHECK(feeder IN ('git','note','window','shell','transcript','codex','cursor'))
) STRICT;
INSERT INTO coverage_gaps_v6(rowid,gap_id,device_id,wall_start_utc,wall_end_utc,reason,modality,feeder)
  SELECT rowid,gap_id,device_id,wall_start_utc,wall_end_utc,reason,modality,feeder FROM coverage_gaps;

CREATE TABLE observations_v6 (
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
  locator TEXT,
  feeder TEXT CHECK(feeder IS NULL OR feeder IN ('git','note','window','shell','transcript','codex','cursor')),
  expires_at_utc TEXT NOT NULL,
  FOREIGN KEY(source_id,workspace_id) REFERENCES sources(source_id,workspace_id),
  UNIQUE(observation_id,workspace_id),
  UNIQUE(device_id,device_sequence),
  UNIQUE(workspace_id,source_id,adapter_submission_id),
  CHECK(json_type(envelope_json,'$.observation_id') IS NULL),
  CHECK(json_type(envelope_json,'$.workspace_id') IS NULL),
  CHECK(json_type(envelope_json,'$.source.source_id') IS NULL),
  CHECK(json_type(envelope_json,'$.device_id') IS NULL),
  CHECK(json_type(envelope_json,'$.boot_id') IS NULL),
  CHECK(json_type(envelope_json,'$.adapter.submission_id') IS NULL),
  CHECK(json_type(envelope_json,'$.authorization.class') IS NULL),
  CHECK(json_type(envelope_json,'$.device_sequence') IS NULL),
  CHECK(json_type(envelope_json,'$.authorization.policy_epoch') IS NULL),
  CHECK(json_type(envelope_json,'$.authorization.source_epoch') IS NULL),
  CHECK(json_type(envelope_json,'$.authorization.session_epoch') IS NULL),
  CHECK(json_type(envelope_json,'$.time') IS NULL OR json_extract(envelope_json,'$.time.clock_domain_id') IS clock_domain_id),
  CHECK(json_extract(envelope_json,'$.source.agent.feeder') IS feeder)
) STRICT;

CREATE TABLE embedding_v6 (
  workspace_id TEXT NOT NULL,
  payload_id TEXT NOT NULL,
  model_id TEXT NOT NULL,
  vec_i8 BLOB NOT NULL CHECK(length(vec_i8)=260),
  created_at TEXT NOT NULL,
  PRIMARY KEY(workspace_id, payload_id),
  FOREIGN KEY(payload_id) REFERENCES payloads(payload_id)
) WITHOUT ROWID, STRICT;
