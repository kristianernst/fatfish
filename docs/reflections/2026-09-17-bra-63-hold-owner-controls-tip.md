# Bound owner UI to restacked OwnerControls tip

- Date: 2026-09-17
- Session: bc-2a75a307-b605-528b-91dd-19954c99b929
- Related issue: BRA-63
- Area: owner UI

## What we hit
#36 moved twice: `5a747d4` → `6ec2246` (after #35) → `c4ff67bb` on main `93242534` (after #37). `src/owner.rs` was unchanged across the last restack.

## Why it matters
#40 must Graphite-stack on the live iface tip. #37 overlaps `src/lib.rs`, `native/Probe.swift`, `native/Probe.h`. New main `check.sh` also runs `python3 -B scripts/sp03_evidence.py`.

## Options / tradeoffs
Keep a CaptureRuntime adapter on main vs rebase onto #36 and wrap `OwnerControls` only.

## Recommended next step
Stack #40 on #36 tip `c4ff67bb`. Do not edit `src/owner.rs`. George Astras #36 first.
