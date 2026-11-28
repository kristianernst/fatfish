-- Executable additions to the frozen illustrative layout. New stores then take the
-- format-6 rebuild (migrate_6.sql, migrate_6_swap.sql) in the same transaction.
CREATE TABLE observation_expiry (
    observation_id TEXT PRIMARY KEY REFERENCES observations(observation_id) ON DELETE CASCADE,
    expires_at_utc TEXT NOT NULL
) STRICT;
CREATE INDEX metadata_by_expiry ON observation_expiry(expires_at_utc);
CREATE TABLE journal_maintenance (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    cleanup_pending INTEGER NOT NULL CHECK(cleanup_pending IN (0,1))
) STRICT;
INSERT INTO journal_maintenance VALUES(1,0);
UPDATE schema_meta SET value='5' WHERE key='schema_version';
