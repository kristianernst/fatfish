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
#64 remedi: drop `/cache` from GET `form_arg`. Sibling tips #65 `GET /backup?q=go` and #66 `GET /disk?q=go` still forward `go` — fold the same GET-empty / POST-execute split on those PRs, do not open a new stream.
