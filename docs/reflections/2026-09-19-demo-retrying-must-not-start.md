# Demo `retrying` must not start capture

- Date: 2026-09-19
- Session: `bc-3ca32e80-6ddc-572b-bdb2-071462b93504`
- Related issue: [BRA-88](https://linear.app/brainf/issue/BRA-88/owner-session-shell-ui-enrollstartcapturepauseackrevoke)
- Area: Owner HTML Failed plate

## What we hit
Demo Retrying… posted `/failed?q=retrying`. Handler treated `retrying` as `retry` and called `start()` / `resume()` while Idle or Paused with Notes enrolled.

## Why it matters
Demo fiction became real capture. Distinct from leftover Demo masking live controls (`stopped` / `backing` / `freeing`).

## Options / tradeoffs
Keep one Failed plate. Split the match: `retrying` sets `FailedDemo::Retrying` only; `retry` keeps `start()`. Failed `stopped` while live uses main's `reject_demo_preview`. GET already strips args.

## Recommended next step
#67 remedi on main `d16c20e1`. Sibling plates with Demo `*-ing…` that share an execute verb should split the same way. Do not open a new stream.
