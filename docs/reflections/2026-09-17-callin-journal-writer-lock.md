# Call-in fixtures must not add a parallel journal writer

- Date: 2026-09-17
- Session: `bc-9a360643-2cb0-5e89-ad74-1727c4e8bb24`
- Related issue: BRA-61
- Area: M1.3 fixtures

## What we hit

A second BRA-61 journal e2e (pause/revoke/restart/forget on `Journal`)
failed `check.sh` with `journal_writer_already_open` and took Ryan's
live-AX / resume tests with it. Isolated `cargo test --lib` was green.
`flock(LOCK_EX|LOCK_NB)` maps every failure, including lock-table pressure,
to that string.

## Why it matters

`cargo test` shares one process. Extra encrypted journals raise lock
count. Independent fixtures that reopen journals compete with the prod
slice they are supposed to call into.

## Options / tradeoffs

- Keep a parallel journal e2e: flakes `check.sh`.
- Serialize the whole suite: out of scope.
- Call-ins on `CaptureRuntime`/`LiveAx::tree` only; journal restart/forget
  stay on #39 oracles.

## Recommended next step

Use the last option. Do not add another writer in this lane.
