# Demo Crash Resumed/Started again must not start capture

- Date: 2026-09-19
- Session: `bc-07365814-df8c-56ac-8022-cb4c2950ca61`
- Related issue: [BRA-88](https://linear.app/brainf/issue/BRA-88/owner-session-shell-ui-enrollstartcapturepauseackrevoke)
- Area: Owner HTML Crash plate

## What we hit
Demo Resumed / Started again posted `/crash?q=resume` / `q=again`. `crash()` treated those as real Resume / Start again and called `start()` while Idle or Paused with Notes enrolled.

## Why it matters
Demo fiction became real capture. Same class as #67 Failed Demo `retrying` sharing `retry`. Distinct from leftover Demo masking live controls (`stopped` / `backing` / `freeing`).

## Options / tradeoffs
Keep one Crash plate. Split the match: `resumed` / `started` set `CrashDemo` only; `resume` / `again` keep `start()`. GET already strips crash args.

## Recommended next step
#69 remedi on this tip. Ready-ping George. Do not merge.
