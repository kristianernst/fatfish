# HOLD hard-bind — #36 not CLEAR

- Date: 2026-09-17
- Session: bc-2a75a307-b605-528b-91dd-19954c99b929
- Related issue: BRA-63
- Area: owner UI stack

## What we hit
#36 tip `c4ff67bb` on main `93242534` is NOT CLEAR (George P1). Ryan will remediate; the iface tip will move.

## Why it matters
#40 is Graphite-parented on `c4ff67bb`. Treating that SHA as final locks UI proofs/Ready to a dead tip.

## Options / tradeoffs
Rewrite #40 onto main behind a CaptureRuntime adapter vs soft-hold the #36 parent and keep the current `OwnerControls` wrap as a re-pointable working copy.

## Recommended next step
Soft-hold. Do not assume `c4ff67b` remains the base. Keep #40 draft. Re-point when Ryan pings a new Ready SHA. Do not merge. Do not edit `src/owner.rs`.
