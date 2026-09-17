# Bound owner UI to OwnerControls Ready tip

- Date: 2026-09-17
- Session: bc-2a75a307-b605-528b-91dd-19954c99b929
- Related issue: BRA-63
- Area: owner UI

## What we hit
George had put #36 on HOLD to restack after #35. Tip `5a747d4` moved. Ryan’s Ready tip is now `6ec2246` on main `b0b1db15`.

## Why it matters
The temporary runtime/journal adapter on #40 would drift from the settled iface.

## Options / tradeoffs
Keep the stub vs rebase #40 onto #36 and wrap `OwnerControls` only.

## Recommended next step
Stack #40 on #36. Do not edit `src/owner.rs`.
