# Restack #40 onto Ready #36 tip

- Date: 2026-09-17
- Session: bc-2a75a307-b605-528b-91dd-19954c99b929
- Related issue: BRA-63
- Area: owner UI stack

## What we hit
#36 tip `c4ff67bb` was not CLEAR (George P1). Ryan remediating moved the Ready tip to `57d1b6b93429c273b7671afcc5da1846a835b39f`.

## Why it matters
Keeping #40 Graphite-parented on `c4ff67bb` locks UI proofs to a dead SHA.

## Options / tradeoffs
Adapter-on-main vs restack the existing `OwnerControls` wrap onto the Ready tip. Public API did not change; revoke-before-persist and distinct source IDs stay in Ryan’s crate.

## Recommended next step
#40 is restacked on `57d1b6b9`. Do not edit `src/owner.rs`. Do not merge. George Astras #36 first on CLEAR.
