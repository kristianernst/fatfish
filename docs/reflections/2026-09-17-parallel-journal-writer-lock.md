# Parallel cargo tests can lose the journal writer lock

- Date: 2026-09-17
- Session: bc-28e9d59b-dded-5d31-9bb8-c85c7e761e99
- Related issue: BRA-62
- Area: journal / M1.3 fixtures

## What we hit
`sh scripts/check.sh` passed in isolation, then later parallel `cargo test --lib` runs failed with `journal_writer_already_open` on reopen (`journal::tests::resume`, `runtime::enrolled_app`, `runtime::native_text`). Those last two key fixture dirs by `std::process::id()`, so two tests in one process share a path.

## Why it matters
A green BRA-62 `check.sh` can flip red if another cargo test is in flight or if lib tests overlap PID-keyed dirs. Not a product journal bug.

## Options / tradeoffs
Leave as-is and rerun isolated. Or give each test a unique leaf (random id, not PID). Reviewer-owned; not this fixtures PR.

## Recommended next step
Run `check.sh` alone. If the flake returns without a concurrent cargo, switch those dirs off PID.
