# Journal handoff contract

Status: agreed boundary for M1.1 and M1.2. Not an implementation, and not part of the
checksummed original handoff package. Policy authority
([BRA-41](https://linear.app/brainf/issue/BRA-41)), capture runtime
([BRA-43](https://linear.app/brainf/issue/BRA-43)), and the encrypted journal writer (M1.2)
are on main. Live M1.2 storage layout stays in
[`m12/001_journal.sql`](m12/001_journal.sql); the persisted envelope stays in
[`m12/observation.schema.json`](m12/observation.schema.json). Frozen M1 originals
remain at the unversioned checksummed paths.

## Parties

| Party | Owns | Milestone |
|---|---|---|
| Policy authority | source identity, leases, epochs, admission decisions, pause state | M1.1-A |
| Capture runtime | adapters, bounded queues, pause barrier, candidate projections | M1.1-B |
| Journal writer | the single writer on the encrypted store; the only component that can make a record durable | M1.2 |

Every arrow below is in-process. There is no IPC, no disk-backed queue, and no second
writer on this path.

## 1. What a submission carries

A submission is one observation plus its payload handles. A stored payload link is
identified by `representation_id`; modality is an attribute. M1 admits at most one
representation per modality as a versioned validator (removable uniqueness), not as
identity. The runtime fills the submission; the writer validates it. It is not the
persisted envelope, and the two are kept apart deliberately.

| Field | Filled by | Notes |
|---|---|---|
| `submission_id` | runtime | Idempotency key, unique per workspace and source. A retry reuses it. Persists as `observations.adapter_submission_id`. |
| `workspace_id`, `source_id` | policy authority | Already-approved scope, copied from the ticket. |
| `device_id`, `boot_id` | runtime | Device and boot identity. |
| `policy_epoch`, `source_epoch`, `session_epoch` | policy authority | Epoch triple observed at admission. The writer rechecks it against live values inside the commit transaction. |
| `wall_start_utc`, `wall_end_utc`, `monotonic_start_ns`, `monotonic_end_ns` | runtime | Two clock domains, both required; wall time alone cannot order events. |
| `submitted_metadata` | runtime | The approved projection, minus every writer-allocated field. See below. |
| payload handles | runtime | Per representation: `modality`, `encoding`, `projection_version`, `keyed_digest`, both clock domains, and the byte buffer. |
| `retention_class` | policy authority | A class, not a date. The writer derives `expires_at_utc`, so retention authority stays in one place. |
| `observation_id`, `device_sequence`, representation and payload identifiers, `authorization.class` | **writer** | Allocated or resolved by the writer. A submission carrying any of them is rejected. M1 stamps `authorization.class` `capture`. |
| `digest_scheme_version` | **writer** | Payload-row metadata on `payloads` (and `schema_meta`), not an envelope field. A submission carrying it is rejected. M1 stamps 1. |

Never crosses the boundary: the lease or ticket handle itself, rejected candidates, the
database key, and any value that would let a later reader reconstruct capture authority.

### Submitted metadata versus the persisted envelope

`m12/observation.schema.json` describes the **persisted** envelope, and it requires fields the
runtime is not allowed to choose: `observation_id`, `device_sequence`, each
representation's `representation_id` and `payload_id`, and `authorization.class`. Submitted
metadata is the same structure with exactly those fields absent, and with `modality_status`
stating what the runtime intended rather than what survived. `digest_scheme_version` is
writer-owned payload-row metadata, not an envelope property; additionalProperties on the
schema would reject it if copied into `envelope_json`.

The writer validates submitted metadata against the submit shape, admits each modality,
and then constructs the persisted envelope itself. It allocates `observation_id` and the
representation identifiers, allocates `device_sequence` inside the commit transaction,
resolves each surviving payload to a `payload_id` by inserting or reusing it, and recomputes
`modality_status` to match the representations it is actually storing. Only that constructed
value is checked against `m12/observation.schema.json`, and only it is written to
`observations.envelope_json`.

This is the rule `contracts/m12/README.md` already states for browser intake, applied to every
adapter: the core constructs the persisted envelope and never forwards a client's. A
submission that supplies a writer-allocated field is rejected rather than trusted or
silently overwritten, and `adapter.submission_id` in the submitted metadata must equal the
submission's own `submission_id`.

M1.2 owns the submit shape. Derive it from `m12/observation.schema.json` by removing exactly the
writer-allocated fields; do not maintain a second hand-written schema that can drift.

## 2. Accepted versus committed

**Accepted** means the writer has taken ownership. It has checked the submission-level
fields, scope references and the epoch triple as of that moment, admitted the modalities
that passed their own limits, and the runtime may release its buffers. Accepted is not
durability, not visibility, and not a guarantee of commit.

**Committed** means one SQLCipher transaction succeeded: payloads inserted or reused,
observation row created, links written, FTS updated, `device_sequence` allocated and
maintenance state recorded, under `synchronous=FULL`.

The adapter is acknowledged on **committed** only. Accepted exists for two internal
reasons: the runtime needs a point at which it can free payload bytes, and the pause
barrier needs a finite set to drain. The set of accepted-but-not-terminal submissions is
exactly the in-flight set.

## 3. Terminal outcomes

While the writer process is alive, every submission reaches exactly one of these and the
writer reports it exactly once.

| Outcome | Meaning | Gap reason | Retryable |
|---|---|---|---|
| `committed` | Durable and visible to readers. | none | n/a |
| `rejected_before_accept` | Shape, scope or epoch invalid at the boundary, a writer-allocated field supplied, or every modality dropped. Nothing stored; the runtime still owns its bytes. | `policy_excluded`, `source_changed` or `size_limit` | no |
| `superseded` | `submission_id` already committed. The existing observation id is returned; no duplicate row. | none | n/a |
| `revoked_in_flight` | Pause, revoke or an epoch change won the race after accept. No transaction is committed. | `paused`, `session_unverified` or `source_changed` | no |
| `write_failed` | Storage-side failure the writer survives: disk full, reserve breached, schema or migration block. No partial record. | `storage_blocked` | yes, same `submission_id` |

Overflow before a submission is ever built is the runtime's own `queue_full` gap and never
reaches the writer.

Only `write_failed` is retryable. Retrying a revoked submission would reinstate capture
authority the policy layer has already withdrawn. Gap records carry coarse reasons only:
no titles, URLs, text or paths, as `001_journal.sql` already requires.

A process crash is outside the guarantee. If the writer dies between accept and commit,
there is no outcome at all: §4 explains why nothing durable is left to recover from, so the
adapter learns only that its acknowledgment never arrived. Attempt accounting must treat a
missing outcome as its own case rather than as a broken invariant, and recovery is a fresh
admission cycle, not a replay of the lost submission.

### Partial modality

Each modality in a submission is admitted independently, before the transaction opens. A
payload that is over its byte limit, undecodable or missing is dropped and the submission
continues with what is left.

The submission-level outcome stays single. It is `committed` when at least one modality
survives and `rejected_before_accept` when every modality fails. `representations` has
`minItems: 1`, so an observation holding nothing cannot exist; all-failed has to be a
rejection rather than an empty commit.

A dropped modality is recorded in the observation's `modality_status`: `failed` when the
payload itself was bad, `suppressed` when policy removed it. Only the surviving
representations are stored. This is what spec §17 asks for when an image codec fails — drop
the image, show the reason, let the text commit — so image codec failure is a dropped
modality, not a `write_failed`.

No coverage gap is written for a dropped modality. The observation exists and its
`modality_status` carries the reason; gaps are for intervals with no observation at all.

Dropping happens before the transaction opens, so the writer still never commits a partial
record: the reduced modality set is decided first, then committed atomically.

## 4. In-flight payload ownership

Custody moves in one direction and is never shared.

1. **Adapter custody**, before submit. Bytes exist only in process memory. Any failure
   drops and zeroizes them. They are never written to a temp file and never logged.
2. **Writer custody**, from accept to terminal outcome. Submit is a move. The runtime must
   not read or mutate the buffer afterwards.
3. **Store custody**, after commit. Bytes exist only inside the encrypted database.
   Temporary storage is memory-only (`TEMP_STORE=3`), so query and index work cannot spill
   plaintext to disk.

On any non-committed terminal outcome the writer zeroizes the bytes it owns before
reporting, and it zeroizes a dropped modality's bytes the same way even when the submission
commits. This covers buffers the writer allocated; copies made by the OS, the allocator or
the crypto library are not claimed to be erased.

A crash between accept and commit loses the submission. That is intended: there is no
plaintext spool to recover from. If the gap record was not written first, the loss leaves
no trace, and the coverage timeline will not show it.

## 5. Completion signal for the pause barrier

The writer exposes one monotone signal per submission, its terminal outcome, and one
derived predicate, `quiesced(epoch)`.

`quiesced(e)` is true when no submission accepted under an epoch at or below `e` is still
in flight and the writer holds no open transaction.

Pause acknowledgment requires all three, in order:

1. Admission is closed, so no new submission can be accepted under the paused epoch.
2. `quiesced(paused_epoch)` is true.
3. The persisted `control_state.paused` flag is committed.

The barrier waits on `quiesced`, never on a wall-clock timeout. The §16 budget (p95 within
250 ms, maximum 1 s) is met by bounding the in-flight set and by short-circuiting a revoked
submission to `revoked_in_flight` without doing storage work.

The final epoch recheck happens inside the commit transaction, so the check and the write
are serialized against pause and revoke. Zero old-epoch commits after acknowledgment is the
SEC-03 oracle. Because `control_state.paused` is persisted, a restart after pause stays
paused.

## 6. Authorization is not provenance

A committed record stores `source_id`, `workspace_id`, `device_id`, the epoch triple and
the adapter submission id. Those are provenance: they say where a record came from.

They are not capability. No code path turns a stored row into a lease, a ticket or a grant.
Lease issuance reads live inputs only: current policy, current source identity resolution,
current session state, current permissions. A stored `source_epoch` is a historical label,
not a live epoch, and the policy authority must never accept a value read from the journal
as an input to an admission decision.

On restart, capture begins from a fresh admission cycle. Nothing is resumed from stored
rows. `control_state.paused` is the single stored value that affects future capture, and it
can only deny.

Three counters share the word "version" and must never be compared, reused or derived from
each other:

| Counter | Owner | Meaning | Effect of a change |
|---|---|---|---|
| `policy_epoch`, `source_epoch`, `session_epoch` | policy authority | live capture authority generation | invalidates tickets and in-flight submissions; no data migration |
| `schema_version` | journal writer | on-disk structure (stored format 6; formats 2 to 5 upgrade on open) | requires a tested migration path; never changes authority |
| key generation | key lifecycle (SP-03) | which key opens the store (raw-key form; a legacy passphrase-form store is rekeyed once on open and verified before the open succeeds) | wrong or missing key is a hard stop: no plaintext fallback, no reset |

A capture-policy epoch bump is never written as a schema version or a key rotation, and a
schema or key change never grants capture authority.

Before the first step of any store upgrade (key form or schema) changes the file, the
writer, under the writer lock, first runs the expiry DELETE on the old store in its own
transaction (every format this build opens has the expiry tables and columns; secure_delete
scrubs the freed pages), then `wal_checkpoint(TRUNCATE)`, so neither the WAL nor the copy
carries an expired row. A copy already there predates that expiry. While the key is still in
the passphrase form (a retry after a crash or a `rekey_failed`) the store is still the
original, so an open entering the upgrade replaces any existing copy, never keeps or
re-stamps it: the copy goes first, by the same durable removal as in forget, failing closed
with `journal_pre_upgrade_copy_not_removed` (exit 2) before anything is expired, copied or
marked, and the fresh copy is as good a restore point. Once the rekey has committed but the
store is still below the current format (a failed schema step, or a store an earlier build
rekeyed), the older copy may be the only store the previous build opens, so it stays unless
this expiry deletes rows (records or gaps); then it goes first in the same way and the fresh
copy is of the rekeyed store, which the previous build cannot open: privacy wins over that
restore point. If the expiry fails, the upgrade stops with `journal_migration_failed` (exit 2): the
transaction rolls back, no copy is taken and no marker is written. Then it writes
`journal.pre-upgrade.db` beside the store: a byte-identical, verified copy (same key, same
directory, 0600). Once the copy is in place the writer durably creates
`journal.upgrade-pending` and removes it only after the last step is verified. While it or
`journal.rekey-pending` exists the store may already differ from the copy, so the copy never
expires, however old. The open that completes the upgrade
re-stamps the copy's mtime after the final verify, then fsyncs the directory, then unlinks
the marker and fsyncs the directory again, so a power loss cannot bring the marker back and
re-stamp the copy a second time. The store is already at the current format by then: if the
re-stamp fails the open still succeeds and the marker stays, so the next open retries it. A
marker that can never be unlinked would keep the copy re-stamped on every open, so it never
expires on its own and a later upgrade keeps it unless that upgrade's expiry deletes rows
(records or gaps): the journal reports it as `upgrade_marker_stuck` in `Journal::inspect`, and `fatfish status` shows it
(an `Upgrade marker stuck` row, and `"upgrade_marker_stuck":true` in its JSON). It counts toward the store quota while it exists. If the free space
left after the copy would fall below the writer's 2 GiB reserve, the upgrade is refused with
`journal_upgrade_needs_space` (exit 2) before anything is written; the store stays at its
old key form and format.

- **Expiry.** The copy is kept for 7 days from the completed upgrade, judged by the file's
  mtime, and that rule never expires it while an upgrade is still pending. But whenever
  `expire` deletes any rows (records or gaps) it deletes the copy first, by the same durable
  removal and failing closed as in forget, so expired rows never outlive their expiry in the
  copy; a leftover `journal.upgrade-pending` at the current format does not keep it.
  `expire` runs only on an open journal, whose store is already at the current format, so no
  upgrade is genuinely mid-flight there. An open that enters the upgrade expires the store first, after
  dropping any older copy that held what it expired, so its own expire finds nothing due and
  keeps the copy. Any other open holds a copy taken before its expiry, so an expire there
  that deletes rows (records or gaps) drops it: a later-day open after the rekey committed,
  such as one that only retries a stuck marker, is a retry whose expiry drops the copy.
  Privacy wins over the restore point.
- **Forget.** A `forget` that matches anything (a stored observation, a pending submission,
  or for `--all`, which also deletes every coverage gap, a stored gap)
  deletes the copy before it deletes rows, and fails with
  `journal_pre_upgrade_copy_not_removed`, deleting nothing, if the copy cannot be removed;
  `fatfish forget` reports that as exit 2 with `retryable: true` (it is not retryable
  anywhere else). A forget that matches nothing keeps the copy: its content is a subset of the journal at
  upgrade time, and an earlier forget already deleted the copy if it held matching items.
  `fatfish forget --dry-run` writes nothing: it reads through `Snapshot` (writer lock, a
  query_only connection opened `immutable=1` with no WAL frames, `readonly_shm=1` with them),
  so there is no upgrade, expiry, checkpoint or maintenance, and `journal.db`, `-wal` and
  `-shm` stay byte for byte. A store that still needs an upgrade is read at its stored format;
  rows already due to expire are not counted, since the real forget's open deletes them first.
  For `--all` it also counts the coverage gaps the forget deletes (`would_forget_gaps`; the real
  forget reports `forgotten_gaps`). It decides the match with the forget's own predicate (an
  item or a gap; it holds the writer lock, so no submission is in flight to match), and its copy
  line and `pre_upgrade_copy` are true exactly when the forget leaves no copy where one exists:
  the forget matches, or, on a store at the current format, the open's expiry drops it (rows
  due, or the copy's own window has passed with no upgrade marker to restamp it). An open that
  upgrades the store always leaves a copy, fresh or kept and restamped, so there only a match
  removes it.
  The real forget's `Also deleted the pre-upgrade copy.` is judged under the writer lock: the
  copy was there when its open took the lock and is gone after the forget (the open's expiry
  or the match deleted it). No other writer runs in between, so another writer's delete is
  never claimed (George's #149 gate).
  WAL frames with no `-shm` (a writer killed and its index removed) can't be read without
  writing a new index, so the dry run refuses with `journal_snapshot_unavailable` (exit 2,
  `retryable: true`) and writes nothing. The read commands (`status`, `context`, `search`,
  `recent`) read through the same view and never write the journal either, fallback
  included (BRA-187): a format-2 store is read at format 2, and WAL frames with no `-shm`
  get the same refusal. Their one write is expiry of rows already due, under the writer
  lock, with the copy rule above. With no rows due a read opens no writer connection and writes
  nothing, so it never drops a copy that is merely past its 7 days. That is a deferral, not a
  leak: the copy is the same encrypted file, unreadable without the key, and the next
  writer's open (`fatfish ingest` or `fatfish forget`, for example; not `fatfish init`, whose
  recovery runs no expiry) drops it, since every such open's expiry applies the copy rule
  above. `fatfish forget --dry-run` already reports that drop
  (`pre_upgrade_copy`). `fatfish init` on an existing journal recovers the WAL
  (a writer's open under the writer lock, then its close) and changes nothing else: no
  upgrade, expiry, source registration or unpause. It reads the format read-only first, so a
  newer store is refused before any recovery or checkpoint, its files byte for byte, unless
  the newer format is only in WAL frames with no `-shm`: then recovery merges the WAL and
  removes `-wal` and `-shm` before it refuses. Nothing is lost (format 6, the rows and
  integrity survive), but the files change. Any writer's open recovers it too.
  Deletion is an unlink followed by a directory fsync, not a secure erase (the same as the
  WAL).
- **Leftovers.** `forget` and `expire` also remove a `journal.pre-upgrade.db.partial` left by
  a crash while the copy was being written.

A format-2 journal that fails to migrate (for example a pre-existing orphan row caught by
`foreign_key_check`) reports the generic `journal_migration_failed` (exit 2). The migration
is one transaction, so the store stays at format 2 row-for-row, but its key form may already
be upgraded. A format-3 journal that fails the format-4 step stays at format 3 in that same
one transaction: the locator column and the new indexes are not left half-applied. A format-4
journal that fails the format-5 step stays at format 4 in that same one transaction: the
`embedding` table is not left half-applied. A format-5 journal that fails the format-6 step
stays at format 5 in that same one transaction, its envelopes and embeddings whole. A build
from before a step refuses a store at that step's format (`journal_schema_version_blocked`,
exit 2) and does not read or rewrite it.
To open that store with the older build, restore the pre-upgrade copy: with no fatfish process running, move `journal.db` (and any
`journal.db-wal` and `journal.db-shm`) **outside** the journal directory, then rename
`journal.pre-upgrade.db` to `journal.db`. Do not leave them in a subfolder of the journal
directory: any directory entry there that is not a plain file makes the next open refuse
with `journal_unexpected_directory_entry`. The previous build opens the restored store,
unless a retry's expiry deleted rows after the rekey and so replaced it with a copy of the
rekeyed store, which the previous build cannot open. Inspect it with the previous build,
repair the offending rows offline, then reopen with this build. Restoring never deletes
either file.
Restoring loses everything written after the copy was made, including any embedding rows.
A later upgrade of a rekeyed
store keeps the older copy unless its expiry deletes rows (records or gaps), so restoring
then goes back to before the first upgrade. Format 5 is the `embedding` table only. The
open takes `journal.pre-upgrade.db` before that DDL. A kill after the copy and before the
DDL commits leaves format 4 and no table; the next open finishes the step. A statement
error rolls the transaction back to format 4, so that failure does not need the copy.
Forget and expiry delete embedding rows in the same transaction as the payload. Format 6
compacts `observations` envelopes, denormalizes `feeder` and `expires_at_utc`, quantizes
`embedding` into a `WITHOUT ROWID` symmetric `int8` table, adds `image/webp` + `dhash` on
`payloads`, allows all feeders on `coverage_gaps`, adds `sessions` / `session_links`, and
reclaims freed pages via `PRAGMA incremental_vacuum`; a kill before commit leaves format 5.

Builds older than #130 (BRA-177 raw key) read a raw-key store as a wrong key
(`sqlite_query_26`). They never reach a format check, so they can never show "format is
newer" for a store this build wrote.

## 7. Deliberately not fixed here

Search ranking and FTS query syntax, the retention scheduler, deletion and forget flows,
the inspector, export, and cross-device sync. Those are M1.2 and later product work and
must not be pulled forward into this boundary.

## 8. M1.2 identity, class, clocks, and custodian

These seams belong in the contract before the journal writer is called done. They do not
add team mode, accounts, sync, or a second authorization class.

**Representation identity.** `observation_payloads` is keyed by
`(observation_id, representation_id)`. Modality is a column. M1's one-text-plus-one-image
rule is `observation_payloads_m1_one_per_modality` plus envelope `maxItems: 2`. Drop the
index (and raise `maxItems`) when a later milestone admits more than one representation of
the same modality; do not change the primary key to do that.

**Capture class.** The persisted envelope requires `authorization.class = "capture"`. That
value never implies sync, export, or publish. A later share path is a private observation
plus a separate publish authorization and a separate artifact.

**Envelope vs relational.** Composite workspace foreign keys already bind sources, payloads,
and payload links to the observation's workspace. The writer writes the same identity,
workspace, source, device, boot, submission id, clock domain, class, device sequence, and
epoch triple into columns and `envelope_json`; SQL CHECKs refuse disagreement. From format 6
those fields are stored in their columns only and every read puts them back in the envelope;
the CHECKs then refuse a stored envelope that carries them.

**Digest scheme.** Payload uniqueness is
`(workspace_id, modality, projection_version, encoding, digest_scheme_version, keyed_digest)`.
The MAC key is derived from the store key with domain label
`fatfish/journal/payload-digest/v{n}` where `n` is `digest_scheme_version`. The MAC input is
length-prefixed `workspace_id`, modality, `projection_version`, encoding, and payload bytes.
An unkeyed hash of concatenated fields is not domain separation. M1 stamps scheme version 1.
`digest_scheme_version` is not an `observation.schema.json` field and must not be written
into `envelope_json`.

**Per-representation timing.** `observation_payloads` stores wall start/end, monotonic
start/end, and `clock_domain_id` for that representation. Fill them from the representation's
own `time` object. Copying `observation.time` to satisfy NOT NULL is a contract violation
even when the clocks happen to match.

**Custodian.** `workspaces.owner_principal_id` is an opaque local identifier for the
custodian of this store. It is not an account, Apple ID, or sync principal.
