# HOLD consume PR #36 moving tip

- Date: 2026-09-17
- Session: bc-2a75a307-b605-528b-91dd-19954c99b929
- Related issue: BRA-63
- Area: owner UI

## What we hit
George put Ryan’s OwnerControls PR #36 on HOLD to restack onto main after #35. Tip `5a747d4` will move.

## Why it matters
Hard-depending on that SHA would leave the UI branch dirty against a rewritten iface history.

## Options / tradeoffs
Stack on #36 now vs stay on main with a thin runtime/journal adapter named like OwnerControls.

## Recommended next step
Stay on main. Re-point `OwnerPanel` command bodies to `OwnerControls` when Ryan pings a new Ready SHA. Do not rewrite his stream.
