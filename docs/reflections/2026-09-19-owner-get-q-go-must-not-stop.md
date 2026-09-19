# GET `?q=go` must not execute Stop-confirm

- Date: 2026-09-19
- Session: `bc-ec53f082-87b2-5611-946a-0059903de2f2`
- Related issue: BRA-88
- Area: Owner HTML dispatch

## What we hit
George HOLD on explore-6/7/8: GET `?q=go` on Stop-confirm plates (`/restart`, `/cache`, `/backup`) reached `stop()` without an origin-checked POST.

## Why it matters
Prefetch / typed URL / cross-origin GET can stop a live Recording. Same class as the #60 offline GET.

## Options / tradeoffs
Keep GET on the route so the confirm plate still opens. Drop the route from GET `form_arg` so `q=go` is ignored. POST + `local_origin` still executes.

## Recommended next step
Any new Stop/Clear/Backup/Quit/Restart confirm: GET presentation-only, POST execute, plus a GET-cannot-stop-recording test. Do this before Ready.
