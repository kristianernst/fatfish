-- Journal format 5 -> 6, before the copy. The table it replaces checks that each
-- envelope field below equals its column; format 6 keeps those only in the column.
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
  FOREIGN KEY(source_id,workspace_id) REFERENCES sources(source_id,workspace_id),
  UNIQUE(observation_id,workspace_id),
  UNIQUE(device_id,device_sequence),
  UNIQUE(workspace_id,source_id,adapter_submission_id),
  -- Each of these lives in its column only, so the two can never disagree.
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
  -- A time the columns do not rebuild (another wall-time form) stays, on the same clock.
  CHECK(json_type(envelope_json,'$.time') IS NULL OR json_extract(envelope_json,'$.time.clock_domain_id') IS clock_domain_id)
) STRICT;
