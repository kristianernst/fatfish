# Submitted metadata is an M1.2 shape, not a B1 struct

- Date: 2026-09-15
- Session: `bc-c7e0950d-a885-57e3-a053-c7e51896ccbf`
- Related issue: BRA-43
- Area: journal handoff, Codex review loop

## What we hit

Codex on #18 tip `f976635` opened P2 `r4012375788`: put the complete `submitted_metadata`
envelope on `Submission` (adapter name/version, trigger/actor, representation extent,
quality, editable state, `modality_status`, `clock_domain_id`, …).

B1 already carries the §1 scalars and payload handles: `submission_id`, device/boot, clocks,
identity, grants, retention, `modality`/`encoding`/`projection_version`/`keyed_digest`.

## Why it matters

`contracts/journal-handoff.md` lines 65–66: M1.2 owns the submit shape; derive it from
`observation.schema.json` by removing writer-allocated fields; do not keep a second
hand-written schema. Filling those remaining envelope fields on the synthetic sink would
be that second schema, and Codex would keep asking for the next missing key.

## Options / tradeoffs

- **Implement the envelope on B1.** Unblocks this P2, duplicates M1.2, and the schema can
  drift before a writer exists.
- **Push back, leave the thread open.** Matches the contract. CLEAN waits on owner
  agreement, not on more B1 fields.

## Recommended next step

Keep the envelope in M1.2. Kristian can resolve `PRRT_kwDOUX3Gns6iY5w5` if he agrees, or
tell B1 to implement it anyway.
