-- Journal format 2 -> 3 (contract v2): agent sources and gap feeder.
-- Runs in one transaction with foreign keys off; rowid keeps latest_source order.
CREATE TABLE sources_v3 (
  source_id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id),
  kind TEXT NOT NULL CHECK(kind IN ('native','browser','editor','agent')),
  approved_identity_json TEXT NOT NULL CHECK(json_valid(approved_identity_json)),
  UNIQUE(source_id, workspace_id)
) STRICT;
INSERT INTO sources_v3(rowid,source_id,workspace_id,kind,approved_identity_json)
  SELECT rowid,source_id,workspace_id,kind,approved_identity_json FROM sources;
DROP TABLE sources;
ALTER TABLE sources_v3 RENAME TO sources;
ALTER TABLE coverage_gaps ADD COLUMN feeder TEXT CHECK(feeder IN ('git','note'));
UPDATE schema_meta SET value='3' WHERE key='schema_version';
