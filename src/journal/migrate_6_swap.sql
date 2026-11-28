-- Journal format 5 -> 6, after the copy. Same transaction as migrate_6.sql.
DROP TABLE observations;
ALTER TABLE observations_v6 RENAME TO observations;
CREATE INDEX observations_by_scope_time ON observations(workspace_id,wall_start_utc,device_sequence);
CREATE INDEX observations_by_workspace_sequence ON observations(workspace_id,device_sequence);
CREATE INDEX observations_by_source_time ON observations(source_id,wall_start_utc);
CREATE INDEX observations_by_source_locator ON observations(source_id,workspace_id,locator,wall_start_utc,observation_id);
UPDATE schema_meta SET value='6' WHERE key='schema_version';
