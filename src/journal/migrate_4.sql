-- Journal format 3 -> 4. One transaction: a failure leaves format 3.
-- Commit order for recent, and the envelope locator for status.
ALTER TABLE observations ADD COLUMN locator TEXT;
UPDATE observations SET locator=json_extract(envelope_json,'$.item.locator');
CREATE INDEX observations_by_workspace_sequence ON observations(workspace_id, device_sequence);
CREATE INDEX observations_by_source_locator ON observations(source_id, workspace_id, locator, wall_start_utc, observation_id);
UPDATE schema_meta SET value='4' WHERE key='schema_version';
