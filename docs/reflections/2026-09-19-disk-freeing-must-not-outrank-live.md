# Disk Freeing preview must not outrank live capture

- Date: 2026-09-19
- Session: `bc-6fd8adb4-235c-534f-94ab-3534361283ac`
- Related issue: [BRA-88](https://linear.app/brainf/issue/BRA-88/owner-session-shell-ui-enrollstartcapturepauseackrevoke)
- Area: Owner Disk plate

## What we hit
Astra HOLD on #66 tip `7ffb4bb0`: stale `POST /disk?q=freeing` while Recording set `Freeing` without `stop()`. Renderer checked Freeing before `live_capture()`, hiding Pause+Stop. Same class as #65 Backup `backing` and #67 Failed `stopped`.

## Why it matters
Recording continues while the plate looks in-progress and independent Stop disappears.

## Options / tradeoffs
Adopt main `#65` `OwnerPanel::reject_demo_preview` (ignore `freeing`/`freed` while live; keep Disk open). Renderer checks `live_capture()` first. Do not use `aux_ok()` — Disk must stay visible during Recording. GET `/disk?q=go` stays presentation-only.

## Recommended next step
Ready-ping George Astra on the restacked remedi tip on main `d16c20e1`. Do not write #67 from this stream.
