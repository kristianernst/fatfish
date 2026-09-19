# GET `q=go` must not Stop

- Date: 2026-09-19
- Session: `bc-69198e53-6034-5b5f-b8f2-98ef98cc2d30`
- Related issue: [BRA-88](https://linear.app/brainf/issue/BRA-88/owner-session-shell-ui-enrollstartcapturepauseackrevoke)
- Area: Owner HTML inspector dispatch

## What we hit
Confirm plates that Stop on execute (`cache` / `restart` / `backup` / `disk`) share `arg == "go"`. GET dispatch used to forward `form_arg`, so `GET /cache?q=go` ran real Stop with no `local_origin` check. Same class as #60 offline GET and #63 restart remedi.

## Why it matters
Cross-site navigation can Stop capture without the confirm button. POST already origin-checks.

## Options / tradeoffs
Keep GET on the plate (empty arg) so confirm / Demo UI still renders. Execute only via origin-checked POST. Do not split a second command.

## Recommended next step
#64: `routed_arg` — GET never forwards execute-on-go (`/cache` `/restart` `/backup` `/disk`); POST still does after `local_origin`. Sibling #65/#66 should use this helper when they restack; do not open a new stream.

#67 explore-10: `execute_on_get` also strips GET args on `/failed` `/pending` `/whatsnew` `/feedback`. Those plates do not Stop on `go`; GET `/stop?q=go` does not run `stop`. After #68, GET `/interrupt` `/unenroll` stay in `execute_on_go`. Regression `get_explore10_cannot_stop_recording`.
