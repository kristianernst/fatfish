# Policy authority contract

Status: agreed boundary for M1.1. Not an implementation of capture, and not part of the
checksummed original handoff package. It fixes what the policy authority
([BRA-41](https://linear.app/brainf/issue/BRA-41)) owes the capture runtime
([BRA-43](https://linear.app/brainf/issue/BRA-43)) and what the runtime owes it back.
The journal side of the same milestone is
[`journal-handoff.md`](journal-handoff.md); where the two overlap, the vocabulary is
shared, not restated. Storage layout stays in [`001_journal.sql`](001_journal.sql) and the
persisted envelope in [`observation.schema.json`](observation.schema.json).

The types are `src/policy/`, inside the existing crate. Spec §3.1 asks for separate crates
eventually and for modules until a compilation boundary earns the split; nothing here
earns it yet.

## 1. Three things that are not the same

**Identity** is what a source is. It is normalized and parsed: a bundle identity, a browser
profile with an origin, an editor root with a canonical resource. A window title is not
identity (§5.1), and `SourceIdentity::validate` rejects what policy cannot compare rather
than guessing.

**Lease** is short-lived permission for one bounded read of one source in one modality
(§3.2). It is represented by a `Ticket`: an in-process capability with no serialization,
no stored form and no bearer secret. A ticket cannot be minted outside `crate::policy`, and
possessing one is not permission to read something adjacent.

**Epoch** is a generation counter whose change invalidates outstanding work (§6.2). It does
not describe what is permitted; it describes which permissions are still current.

An identity is enrolled once and outlives many epochs. An epoch bump outlives many tickets.
A ticket authorizes one read and expires.

| Epoch | Changes on | Scope |
|---|---|---|
| `policy_epoch` | pause, resume, grant or revoke, policy activation | authority-wide |
| `source_epoch` | activation, navigation or document change, window replacement, workspace reassignment, relevant permission change | one source |
| `session_epoch` | any observed session transition, including apparent resume | authority-wide |

Epochs are `u64` capped at 19 digits, which is what `observation.schema.json` can carry.
`next()` returns `None` at the ceiling and the authority blocks: an authority that can no
longer retire a generation must not keep issuing under it.

A `source_id` binds to an *enrollment key* — the stable part of an identity. The volatile
part is the *generation key*. A request that presents a known `source_id` with a different
enrollment key is an identity swap and is denied. A request that presents a different
generation key is the same source in a new generation: the source epoch moves, which
invalidates every ticket already issued for it.

## 2. Admission

The runtime asks for one modality of one source and gets exactly one answer.

```text
Request { source_id, identity, want: Text | Image(Reviewed | AutomaticNative) }
  -> Decision::Admit(Ticket) | Decision::Deny(DenyReason)
```

Evaluation follows §5.2 in order, and the first stop wins: global stop and session state,
built-in exclusions, workspace assignment, identity validity, explicit deny rules, explicit
allow rules, then modality restrictions. Where several grants match, the most restrictive
applicable result wins — capabilities are intersected, never unioned — and every grant that
had to permit the read is named on the ticket, because `authorization.grant_ids` is an
array. Grants that disagree about the workspace suppress the capture instead of picking one.

There is no metadata-only capability in M1.1. A request either yields an authorized read or
a deny that the runtime records as a coarse gap; a candidate with no approved representation
is a gap, not an empty observation (§12.3).

A ticket carries the workspace, the source, the authorizing grants, the epoch triple
observed at admission, an `Allowance`, and an expiry. The `Allowance` is the modality plus
the caps the runtime must enforce, and the retention class the writer turns into a date.

| Cap | Value | Source |
|---|---|---|
| approved UTF-8 text per capture | 262,144 | §8.1, `policy.example.toml` `[text]` |
| structured text payload | 524,288 | §9.4, `[text]` |
| input pixels | 8,000,000 | §10.6, `[images]` |
| encoded image bytes | 4,194,304 | §10.6, `[images]` |
| ticket lifetime | 2 s | §7.1 forces a text attempt after 2 s, so an older ticket describes a state nobody asked about |

Queue depths and the 32 MiB aggregate candidate budget (§7.3) are the runtime's to enforce;
overflow there is its own `queue_full` gap and never reaches admission.

## 3. Revalidation

The epoch triple is checked at least three times for a capture that commits: at admission,
after the read and projection, and inside the writer's commit transaction
(`journal-handoff.md` §5). The middle check is the runtime's, and the authority exposes it
as a validation of the ticket it issued; the check is equality of the live triple plus an
unexpired ticket. There is no partial validity and no grace window.

The authority never reads a journal value as an admission input. A stored `source_epoch` is
a historical label. On restart, capture begins from a fresh admission cycle;
`control_state.paused` is the one stored value that affects future capture and it can only
deny.

## 4. Pause

`pause()` is an ordering point, not a request. At that point the authority stops new
acquisition and admission and invalidates outstanding authorization, in this order:

1. Admission closes. No further ticket is issued under the paused epoch.
2. The policy epoch moves. Every outstanding ticket is now stale, including tickets the
   runtime is about to use and tickets already handed to an OS call.
3. The runtime drains: work not yet admitted is discarded; an admitted operation either
   completes or aborts, and either way is accounted for; an acquisition in progress is
   cancelled where cancellation exists and otherwise allowed to deliver into a discard.
4. The writer reports `quiesced(paused_epoch)` (`journal-handoff.md` §5).
5. The persisted pause flag commits, and the pause is acknowledged.

The linearization point is the acknowledgment, not the click (§6.3). A commit that completed
before the barrier may remain in the journal; removing it is a separate forget operation. A
native callback that arrives after the barrier must discard its buffer without persistence —
"do not promise that an in-flight operating-system operation can always be cancelled" — and
because the epoch moved, its ticket no longer validates.

The pause/epoch lock is never held across accessibility traversal, image encoding, or any
other unbounded work, and a full data queue cannot block a pause (§6.3). Control work
outranks capture work.

Resume is not the inverse of pause. It requires a freshly verified session, moves the
epochs again, and reopens admission for new requests only; nothing queued before the pause
is replayed (§6.5). The worked example the runtime conformance suite should hold:

```text
source epoch 7 -> ticket issued -> pause acknowledged -> resume -> source epoch 8
  -> late callback arrives holding the epoch-7 ticket -> rejected, discarded, no commit
```

The same holds without a resume: after the barrier, an epoch-7 ticket never validates again.

## 5. Deny reasons

`DenyReason` is the owner-facing distinction of §6.1 — paused by you, source excluded,
permission missing, session not verified, storage unavailable — and the persisted gap keeps
only the coarse class.

| Coarse gap reason | Deny reasons that collapse into it |
|---|---|
| `policy_excluded` | `NoActivePolicy`, `CaptureDisabled`, `HardExcluded`, `PrivateBrowsing`, `AdapterRouting`, `AmbiguousWorkspace`, `ExplicitDeny`, `NoGrant`, `ModalityNotGranted`, `EpochChanged`, `EpochExhausted` |
| `paused` | `Paused` |
| `session_unverified` | `SessionUnverified` |
| `permission_missing` | `PermissionMissing` |
| `storage_blocked` | `StorageBlocked` |
| `source_changed` | `InvalidIdentity`, `SourceRebound`, `SourceChanged` |
| `timeout` | `TicketExpired` |

`adapter_unavailable`, `queue_full`, `size_limit` and `sampling_gap` stay with the runtime,
which owns the conditions that produce them. A gap record carries no title, URL, text or
path, and a rejection code never echoes the value it rejected (§18).

## 6. What this does not settle

The enrollment flow that assigns a `source_id`, the policy editing and persistence path, the
adapter registry of §8.4, scheduling and debouncing, the frozen-candidate review capability
of §10.3, retention scheduling, deletion, and anything the journal writer owns. The
authority also does not evaluate content: rules that depend on actual text or pixels run
after acquisition, inside the runtime's projection step, and cannot be promoted into an
admission decision (§4.3).
