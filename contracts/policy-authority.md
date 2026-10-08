# Policy authority contract

Status: agreed boundary for M1.1. Not an implementation of capture, and not part of the
checksummed original handoff package. It fixes what the policy authority
([BRA-41](https://linear.app/brainf/issue/BRA-41)) owes the capture runtime
([BRA-43](https://linear.app/brainf/issue/BRA-43)) and what the runtime owes it back.
The journal side of the same milestone is
[`journal-handoff.md`](journal-handoff.md); where the two overlap, the vocabulary is
shared, not restated. Storage layout stays in [`m12/001_journal.sql`](m12/001_journal.sql) and the
persisted envelope in [`m12/observation.schema.json`](m12/observation.schema.json).
Frozen originals remain at the unversioned checksummed paths.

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
no stored form and no bearer secret. A ticket cannot be minted outside `crate::policy`, it
cannot be copied, and it names the identity it was admitted for — in full, down to the
process, window, document, tab and path. Possessing one is not permission to read something
adjacent, and it is not permission to read the same thing twice: the authority spends the
lease when the read begins, so a second acquisition needs a second admission.

**Epoch** is a generation counter whose change invalidates outstanding work (§6.2). It does
not describe what is permitted; it describes which permissions are still current.

An identity is enrolled once and outlives many epochs. An epoch bump outlives many tickets.
A ticket authorizes one read and expires.

| Epoch | Changes on | Scope |
|---|---|---|
| `policy_epoch` | pause, resume, grant or revoke, policy activation, permission change, entering any blocking state | authority-wide |
| `source_epoch` | activation, navigation or document change, window replacement, workspace reassignment, learning that this source is now excluded or can no longer be identified | one source |
| `session_epoch` | any observed session transition, including apparent resume | authority-wide |

Epochs are `u64` capped at `i64::MAX`. The journal stores all three in STRICT `INTEGER`
columns, which are signed 64-bit, and `m12/observation.schema.json` carries at most 19 digits;
the smaller limit is the one that binds, because an epoch a live ticket cannot be committed
under is worse than an exhausted one. `next()` returns `None` at the ceiling and the
authority blocks: an authority that can no longer retire a generation must not keep issuing
under it.

A `source_id` is enrolled against the *stable* part of an identity: the bundle, or the
browser profile and origin, or the editor root. Everything else — process, window, document,
tab, path — is volatile. A request that presents a known `source_id` whose stable part
differs is an identity swap: the request is denied and that source's generation is retired, once per attempt, because a runtime confused about which source it is reading should lose its outstanding reads rather than keep them. A request whose volatile part differs is the same
source in a new generation: the source epoch moves, which invalidates every ticket already
issued for it. Both comparisons are structural, over parsed values; no identity is flattened
into a delimited string that another identity could collide with.

## 2. The document the authority compiles

The authority compiles one JSON document and either activates it whole or refuses it
whole. That document is the authorization half of the owner's policy: version, enabled,
grants, denies. The timing, queue, image cadence and retention knobs in
`examples/policy.example.toml` are runtime and writer configuration rather than admission
inputs, so they are not in it.

The dispositions in that file — `unknown_source`, `unknown_session`, `private_browsing`,
`native_browser_fallback` — have no field here either. The authority enforces all four
unconditionally, so there is nothing to weaken and no document that can express weakening
them.

A grant names a selector, a workspace, and what it permits. Both capabilities default to
off: absent `text` is no text, absent `images` is no images. A deny names a selector and
nothing else, because a deny that can be argued with is not a deny. The `agent_feeder`
selector names an allowlisted agent-workspace feeder (`git` or `note`); it is not native capture.

Path rules compare case in the direction that denies more. A deny matches either spelling of
a case-varying path, because a case-insensitive volume opens `/atlas/PRIVATE/secret` and
`/atlas/private/secret` as one file and canonicalization does not correct case; a grant
matches only the spelling the owner wrote. The authority cannot ask the volume which rule
applies, and §5.2 says the most restrictive applicable result wins, so it applies the
restrictive answer to each side rather than guessing one rule for both.

The commented `[[grants]]` block in `examples/policy.example.toml` is an illustration from
the original handoff and not this document's shape: it writes the source as flat
`source_kind`/`origin` fields where the compiled document takes a `selector` object. The
caps in that file are authoritative and tested against; the grant block is not.

| Refusal | Cause |
|---|---|
| `unsupported_version` | `schema_version` is read before the document is parsed, so a future vocabulary is refused as a version rather than misread as a malformed version 1 |
| `malformed` | not JSON, missing a required field, carrying a field this build does not know, or carrying a value that does not parse at all — an unusable origin, a workspace label outside its pattern. The parser's own message is discarded: it can quote the value it rejected |
| `duplicate_grant_id` | `authorization.grant_ids` would stop identifying which rule applied |
| `invalid_rule` | a selector that parses but policy cannot compare: an unbounded identifier, or a path prefix that is relative or contains a traversal segment. Also reviewed images on an `agent_feeder` grant: agent feeders are text only |
| `grants_hard_exclusion` | a grant naming a built-in exclusion. The exclusion wins, and the document does not activate |
| `automatic_visual_unavailable` | automatic visuals on a browser or editor selector. M1 does not ship them (§10.5), and silently downgrading the grant to reviewed would be a different permission than the owner wrote |

A refusal leaves the previously active policy exactly as it was, epochs included. An
authority that never had a valid policy still has none, and denies everything.

The built-in exclusions are the §5.4 defaults: login and authorization surfaces, keychain,
terminals, the recorder's own interface, and path-level secrets (`.env*`, `/.ssh/`,
`/.aws/`, `/.gnupg/`, `/secrets/`). Path matching there is deliberately broad, because
over-denial is the safe direction. They are a safeguard, not a catalogue of sensitive
software.

## 3. Admission

The runtime asks for one modality of one source and gets exactly one answer.

```text
Request { source_id, identity, want: Text | Image(Reviewed | AutomaticNative) }
  -> Decision::Admit(Ticket) | Decision::Deny(DenyReason)
```

Evaluation follows §5.2 in order, and the first stop wins: global stop and session state,
built-in exclusions, workspace assignment, identity validity, explicit deny rules, explicit
allow rules, then modality restrictions. The OS permission checked at the global stop is the
one the adapter uses for that request: Accessibility for native text, Screen Recording for
any image. Browser, editor and agent-feeder text do not require Accessibility; those adapters
do not read through AX. Where several grants match, the most restrictive
applicable result wins — capabilities are intersected, never unioned — and every grant that
had to permit the read is named on the ticket, because `authorization.grant_ids` is an
array. Grants that disagree about the workspace suppress the capture instead of picking one.

There is no metadata-only capability in M1.1. A request either yields an authorized read or
a deny that the runtime records as a coarse gap; a candidate with no approved representation
is a gap, not an empty observation (§12.3).

Routing is decided before any rule is consulted (§8.3). Generic native capture of a
recognized browser or of the reference editor is denied outright — not conditionally, and
not only for text. §5.4 and §11 exclude `.env`, key material and secrets directories from
every editor buffer, so a coarser adapter reading that window, by text or by whole-window
screenshot, would read exactly what those rules exclude (INV-03, §10.5). Installing a finer
adapter must never widen what a coarser one can reach, and the built-in exclusions do not
become conditional on the policy happening to mention paths. A private browsing context is
denied for the same reason it cannot be granted — there is no context in which it produces a
persistable observation.

These refusals run before the source is bound, so they leave no epoch behind to move. A
refusal of a source the authority already knows therefore retires that source's generation
explicitly. Finding out that a window has gone private, that an editor moved to an excluded
file, or that a buffer no longer has a resource anyone can name are all blocking transitions
for that source, and §6.1 revokes leases on those. A global `permission_missing` stop does
the same when the presented identity is not the one last bound for that source: the outward
reason stays `permission_missing`, but the previous generation still ends.

A ticket carries a lease identity, the workspace, the source, the admitted source identity
in full, the authorizing grants, the epoch triple observed at admission, an `Allowance`, and
an expiry. The `Allowance` is the modality plus the caps the runtime must enforce, and the
retention class the writer turns into a date.

At most eight grants may authorize one read, because `authorization.grant_ids` carries at
most eight. A read whose provenance cannot be recorded in full is refused at admission
rather than discovered at the commit boundary, after the content has been acquired.

Identity extents are counted in characters, which is what `m12/observation.schema.json` counts.
Counting bytes would refuse a Danish or CJK path the envelope would have carried.

Identity validity is not only an extent check. A path containing a `.` or `..` segment, or
an encoded separator, is refused before any rule sees it: `/atlas/../admin/tokens` is inside
a grant for `/atlas` by string and inside `/admin` in fact, which would widen the grant and
evade the deny at the same time (§5.1).

| Cap | Value | Source |
|---|---|---|
| approved UTF-8 text per capture | 262,144 | §8.1, `policy.example.toml` `[text]` |
| structured text payload | 524,288 | §9.4, `[text]` |
| input pixels | 8,000,000 | §10.6, `[images]` |
| encoded image bytes | 4,194,304 | §10.6, `[images]` |
| ticket lifetime | 2 s | §7.1 forces a text attempt after 2 s, so an older ticket describes a state nobody asked about |

Queue depths and the 32 MiB aggregate candidate budget (§7.3) are the runtime's to enforce;
overflow there is its own `queue_full` gap and never reaches admission.

## 4. Spending a lease, and rechecking it

A read has two authority steps, and they are not the same step.

**Claiming** is what starts the read. The runtime hands back the ticket together with the
identity it is about to read, and the authority answers once: the identity must equal the
admitted one, the epoch triple must still be live, the ticket must be unexpired, and the
lease must not already have been spent. A second claim of the same lease is refused even
though nothing about the policy has changed, which is what makes "one bounded read" a rule
rather than a description.

Identity equality is the part that does not follow from the epochs. A source epoch moves
when the authority *observes* a change; between two observations, an adjacent window,
document or tab of the same enrolled source would pass an epoch-and-expiry check. Comparing
the identity closes that window, and it is also what §6.2 asks for when it puts the
normalized source identity on the ticket.

**Rechecking** is idempotent and answers "is this authorization still current?". It is the
check after the read and projection, and the answer a late callback gets. Same test, minus
the spend.

The identity handed back must be the one the runtime just resolved for the thing it is about
to read. Handing back the ticket's own identity makes the comparison a tautology, and the
authority cannot tell the difference — an adapter cannot grant itself authority (§3.2), and
this is one of the places where that is the runtime's obligation rather than a check.

For an automatic capture the writer performs the final epoch check inside the commit
transaction (`journal-handoff.md` §5), and the acquisition lease is still the thing being
checked. A reviewed image is different: review may take up to a minute (§10.3), so the
two-second read lease is long gone by the time the owner saves, and by design — it is a
live-read authority, and holding one open across a preview would be the wrong permission to
keep alive. The acquisition lease is spent when the candidate is acquired and frozen; a save
is checked against the frozen-candidate capability instead, together with current policy,
session and source grant, but explicitly not against whether the source is still foreground.
Defining and implementing that capability is §10.3 work in M1.5. What M1.1-A fixes is that
nothing downstream should expect a read lease to survive a review.

The authority never reads a journal value as an admission input. A stored `source_epoch` is
a historical label. On restart, capture begins from a fresh admission cycle;
`control_state.paused` is the one stored value that affects future capture and it can only
deny.

## 5. Pause

`pause()` is an ordering point, not a request. At that point the authority stops new
acquisition and admission and invalidates outstanding authorization, in this order:

1. Admission closes. No further ticket is issued under the paused epoch.
2. The policy epoch moves. Every outstanding ticket is now stale, including tickets the
   runtime is about to use and tickets already handed to an OS call.
3. The runtime drains: work not yet admitted is discarded; an admitted operation either
   completes or aborts, and either way is accounted for; an acquisition in progress is
   cancelled where cancellation exists and otherwise allowed to deliver into a discard.
4. The writer reports `quiesced(paused_epoch)` (`journal-handoff.md` §5). That is the epoch
   after the bump; `quiesced` is defined at-or-below, so it covers everything admitted
   before the pause.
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

## 6. Deny reasons

`DenyReason` is the owner-facing distinction of §6.1 — paused by you, source excluded,
permission missing, session not verified, storage unavailable — and the persisted gap keeps
only the coarse class.

| Coarse gap reason | Deny reasons that collapse into it |
|---|---|
| `policy_excluded` | `NoActivePolicy`, `CaptureDisabled`, `HardExcluded`, `PrivateBrowsing`, `AdapterRouting`, `AmbiguousWorkspace`, `ExplicitDeny`, `NoGrant`, `ModalityNotGranted`, `TooManyGrants`, `EpochChanged`, `LeaseConsumed`, `EpochExhausted` |
| `paused` | `Paused` |
| `session_unverified` | `SessionUnverified` |
| `permission_missing` | `PermissionMissing` |
| `storage_blocked` | `StorageBlocked` |
| `source_changed` | `InvalidIdentity`, `SourceRebound`, `SourceChanged` |
| `timeout` | `TicketExpired` |

`adapter_unavailable`, `queue_full`, `size_limit` and `sampling_gap` stay with the runtime,
which owns the conditions that produce them. A gap record carries no title, URL, text or
path, and a rejection code never echoes the value it rejected (§18).

## 7. What this does not settle

The enrollment flow that assigns a `source_id`, the policy editing and persistence path, the
adapter registry of §8.4, scheduling and debouncing, the shape and expiry of the
frozen-candidate review capability of §10.3, retention scheduling, deletion, and anything
the journal writer owns. The
authority also does not evaluate content: rules that depend on actual text or pixels run
after acquisition, inside the runtime's projection step, and cannot be promoted into an
admission decision (§4.3).
