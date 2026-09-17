# Fixtures restack after #39 squash needed pid:start_ns

- Date: 2026-09-17
- Session: bc-d556e313-a5dd-5cad-a8a6-c2223a450fbe
- Related issue: BRA-61
- Area: M1.3 call-in fixtures / #42

## What we hit

#42 replayed cleanly onto main `98eb0c8f` (squash of #39). Bound-tree acquire then failed `callin_bound` because merged AX bind is `pid:start_ns`, while fixtures still used raw PIDs (`51001`, `61071`).

## Why it matters

A squash-merge tip is not the frozen mid-stack SHA fixtures were parented on. File-level rebase can succeed while identity format silently diverges.

## Options / tradeoffs

Keep pid-only JSON and format binds in helpers, or store the public `pid:start_ns` in the fixture docs. The latter matches prod identity.

## Recommended next step

When restacking advisory fixtures onto a squash, re-run bound acquire against the new public identity helpers before claiming Ready. Do not invent `live_ax` PASS from this lane.
