# Journal handoff contract

Status: agreed boundary for M1.1 and M1.2. Not an implementation, and not part of the
checksummed original handoff package. It fixes only what the policy authority
([BRA-41](https://linear.app/brainf/issue/BRA-41)), the capture runtime
([BRA-43](https://linear.app/brainf/issue/BRA-43)) and the encrypted journal writer (M1.2)
must agree on before any of them is written. Storage layout stays in
[`001_journal.sql`](001_journal.sql); the persisted envelope stays in
[`observation.schema.json`](observation.schema.json).

## Parties

| Party | Owns | Milestone |
|---|---|---|
| Policy authority | source identity, leases, epochs, admission decisions, pause state | M1.1-A |
| Capture runtime | adapters, bounded queues, pause barrier, candidate projections | M1.1-B |
| Journal writer | the single writer on the encrypted store; the only component that can make a record durable | M1.2 |

Every arrow below is in-process. There is no IPC, no disk-backed queue, and no second
writer on this path.

## 1. Submission envelope

A submission is one observation plus at most one payload per modality. The runtime fills
it; the writer validates it.

| Field | Filled by | Notes |
|---|---|---|
| `submission_id` | runtime | Idempotency key, unique per workspace and source. A retry reuses it. Persists as `observations.adapter_submission_id`. |
| `workspace_id`, `source_id` | policy authority | Already-approved scope, copied from the ticket. |
| `device_id`, `boot_id` | runtime | Device and boot identity. |
| `policy_epoch`, `source_epoch`, `session_epoch` | policy authority | Epoch triple observed at admission. The writer rechecks it against live values inside the commit transaction. |
| `wall_start_utc`, `wall_end_utc`, `monotonic_start_ns`, `monotonic_end_ns` | runtime | Two clock domains, both required; wall time alone cannot order events. |
| `envelope_json` | runtime | Approved projection metadata, valid against `observation.schema.json`. |
| payload handles | runtime | Per modality: `modality`, `encoding`, `projection_version`, `keyed_digest`, and the byte buffer. |
| `retention_class` | policy authority | A class, not a date. The writer derives `expires_at_utc`, so retention authority stays in one place. |
| `device_sequence` | **writer** | Allocated inside the commit transaction. A submission that carries one is rejected. |

Never crosses the boundary: the lease or ticket handle itself, rejected candidates, the
database key, and any value that would let a later reader reconstruct capture authority.

## 2. Accepted versus committed

**Accepted** means the writer has taken ownership. It has checked shape, size bounds,
scope references and the epoch triple as of that moment, and the runtime may release its
buffers. Accepted is not durability, not visibility, and not a guarantee of commit.

**Committed** means one SQLCipher transaction succeeded: payloads inserted or reused,
observation row created, links written, FTS updated, `device_sequence` allocated and
maintenance state recorded, under `synchronous=FULL`.

The adapter is acknowledged on **committed** only. Accepted exists for two internal
reasons: the runtime needs a point at which it can free payload bytes, and the pause
barrier needs a finite set to drain. The set of accepted-but-not-terminal submissions is
exactly the in-flight set.

## 3. Terminal outcomes

Every submission reaches exactly one of these, and the writer reports it exactly once.

| Outcome | Meaning | Gap reason | Retryable |
|---|---|---|---|
| `committed` | Durable and visible to readers. | none | n/a |
| `rejected_before_accept` | Shape, bounds, scope or epoch invalid at the boundary. Nothing stored; the runtime still owns its bytes. | `policy_excluded`, `source_changed` or `size_limit` | no |
| `superseded` | `submission_id` already committed. The existing observation id is returned; no duplicate row. | none | n/a |
| `revoked_in_flight` | Pause, revoke or an epoch change won the race after accept. No transaction is committed. | `paused`, `session_unverified` or `source_changed` | no |
| `write_failed` | Storage-side failure: disk full, reserve breached, codec failure, schema block, crash during transaction. No partial record. | `storage_blocked` | yes, same `submission_id` |

Overflow before a submission is ever built is the runtime's own `queue_full` gap and never
reaches the writer.

Only `write_failed` is retryable. Retrying a revoked submission would reinstate capture
authority the policy layer has already withdrawn. Gap records carry coarse reasons only:
no titles, URLs, text or paths, as `001_journal.sql` already requires.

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
reporting. This covers buffers the writer allocated; copies made by the OS, the allocator
or the crypto library are not claimed to be erased.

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
| `schema_version` | journal writer | on-disk structure | requires a tested migration path; never changes authority |
| key generation | key lifecycle (SP-03) | which key opens the store | wrong or missing key is a hard stop: no plaintext fallback, no reset |

A capture-policy epoch bump is never written as a schema version or a key rotation, and a
schema or key change never grants capture authority.

## 7. Deliberately not fixed here

Search ranking and FTS query syntax, the retention scheduler, deletion and forget flows,
the inspector, export, and cross-device sync. Those are M1.2 and later product work and
must not be pulled forward into this boundary.
