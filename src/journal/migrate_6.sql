-- Journal format 5 -> 6 (FAT-29): image/webp payloads and appshot ring metadata.
-- Runs in one transaction with foreign keys off; rowid keeps payloads order, and
-- copying through a TEMP table (in memory under temp_store=MEMORY) recreates
-- `payloads` with the exact unquoted DDL of contracts/m12/001_journal.sql.
CREATE TEMP TABLE payloads_v6_bak (
  rid INTEGER PRIMARY KEY,
  payload_id TEXT NOT NULL,
  workspace_id TEXT NOT NULL,
  modality TEXT NOT NULL,
  projection_version TEXT NOT NULL,
  encoding TEXT NOT NULL,
  digest_scheme_version INTEGER NOT NULL,
  keyed_digest BLOB NOT NULL,
  data BLOB NOT NULL,
  encoded_bytes INTEGER NOT NULL,
  created_at_utc TEXT NOT NULL
) STRICT;
INSERT INTO payloads_v6_bak(rid,payload_id,workspace_id,modality,projection_version,encoding,digest_scheme_version,keyed_digest,data,encoded_bytes,created_at_utc)
  SELECT rowid,payload_id,workspace_id,modality,projection_version,encoding,digest_scheme_version,keyed_digest,data,encoded_bytes,created_at_utc FROM payloads;
DROP TABLE payloads;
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
INSERT INTO payloads(rowid,payload_id,workspace_id,modality,projection_version,encoding,digest_scheme_version,keyed_digest,data,encoded_bytes,created_at_utc)
  SELECT rid,payload_id,workspace_id,modality,projection_version,encoding,digest_scheme_version,keyed_digest,data,encoded_bytes,created_at_utc FROM payloads_v6_bak;
DROP TABLE payloads_v6_bak;
CREATE TABLE appshot_meta (observation_id TEXT PRIMARY KEY REFERENCES observations(observation_id) ON DELETE CASCADE, tiled_dhash BLOB CHECK(tiled_dhash IS NULL OR length(tiled_dhash)=128), pinned INTEGER NOT NULL DEFAULT 0 CHECK(pinned IN (0,1))) STRICT;
UPDATE schema_meta SET value='6' WHERE key='schema_version';
