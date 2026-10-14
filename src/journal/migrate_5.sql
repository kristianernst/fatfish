-- Journal format 4 -> 5. One transaction: a failure leaves format 4.
-- The table starts empty. Backfill fills it after the upgrade.
CREATE TABLE embedding (payload_id TEXT PRIMARY KEY REFERENCES payloads(payload_id), model_id TEXT NOT NULL, dim INTEGER NOT NULL CHECK(dim=256), dtype TEXT NOT NULL CHECK(dtype='f32'), vec BLOB NOT NULL CHECK(length(vec)=1024), created_at TEXT NOT NULL) STRICT;
UPDATE schema_meta SET value='5' WHERE key='schema_version';
