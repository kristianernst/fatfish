# Demo preview must not outrank live capture

- Date: 2026-09-19
- Session: `bc-08a93aaf-ec6f-519b-9153-1fd489a00c23`
- Related issue: [BRA-88](https://linear.app/brainf/issue/BRA-88/owner-session-shell-ui-enrollstartcapturepauseackrevoke)
- Area: Owner HTML inspector Demo plates

## What we hit
Astra HOLD on #65/#66/#67: a stale Demo tab can POST an intermediate preview (`/backup?q=backing`, `/disk?q=freeing`, `/failed?q=stopped`) after another tab starts capture. The handler accepted the Demo state without Stop, and the renderer checked that state before `live_capture()`, replacing Pause/Stop with Waiting… / Freeing / Session Ended.

## Why it matters
Recording continues while the visible plate looks finished or in-progress and hides independent Stop.

## Options / tradeoffs
Reject/ignore the preview while live (keep the plate open so Backup & stop / Free & stop / Failed Retry stay) and check `live_capture()` first in plate/actions/body. Do not use `aux_ok()` — that refuses the whole plate; Backup/Disk/Failed must remain visible during Recording.

Shared helper on #65: `OwnerPanel::reject_demo_preview`. Copy onto #66 (`freeing`/`freed`) and #67 (`stopped`). GET `?q=go` Stop hardening stays separate (`routed_arg` / `execute_on_go`).

## Recommended next step
#65 owns the helper + Backup regression. Sibling remedi CAs already running for #66 (`bc-37ab7777`) and #67 (`bc-42a3285e`) — do not write those branches from this stream.
