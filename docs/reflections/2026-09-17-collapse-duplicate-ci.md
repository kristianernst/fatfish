# Collapse duplicate CI after BRA-45

- Date: 2026-09-17
- Session: `bc-2e228351-77b5-5305-aa2b-30257fb190a1`
- Related issue: BRA-52
- Area: GitHub Actions

## What we hit

On tip main, `ci.yml` already ran rustfmt/clippy/test and `probes.yml` ran
`scripts/check.sh`, which repeated those Cargo commands. BRA-45/#22 is on
main; the overlap is leftover, not a journal-feature need.

## Why it matters

Every PR paid for two full Rust check sequences. `probes.yml` also skipped
`main` and had no rust-cache. Hosted Actions billing (BRA-55) makes extra
macOS minutes worse; it is not a reason to fake green CI.

## Options / tradeoffs

- Keep two workflow files, strip `check.sh` from probes. Still two entry
  points and probes still off `main`.
- One `ci.yml`. fmt/clippy on Ubuntu; test stays macOS because the SQLCipher
  fixture and CommonCrypto tests live there, and GitHub Ubuntu would need a
  new `libssl-dev` step (BRA-57 is Cloud Agent env, not hosted CI).
- Job name `probes` kept so existing required-check names still match.

## Recommended next step

Land the one-workflow PR. Do not wait on BRA-55. If branch protection stored
the old workflow-qualified check `Synthetic M1.0 probes / probes`, re-select
`probes` from `CI`.
