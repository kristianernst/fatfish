# Close inherited locks before CLOEXEC (BRA-67 remedi)

- Date: 2026-09-17
- Session: bc-abe00633-6c4c-5d97-a0ee-5e9947e49520
- Related issue: BRA-67
- Area: journal crash-child pre_exec / BSD flock

## What we hit
`f498e8b1` marked inherited fds `FD_CLOEXEC` on Darwin. CLOEXEC waits until exec, so the child still holds `writer.lock` OFDs. Concurrent `keyed_hold` wrong-key open drops its lock; the crash-child keeps flock. Reopen returns `journal_writer_already_open`. Studio: keyed_hold+crash 5/5 fail on `f498e8b1`, 0/5 on `d6704d53`.

## Why it matters
BSD flock is inherited at fork and stays with the child until it closes the fd or exits. Linux OFD flock + `LOCK_UN` does not keep this window, so Linux CA missed it.

## Options / tradeoffs
- CLOEXEC sweep (f498e8b1) — rejected; lock survives until exec.
- Serialize the suite — rejected.
- Close fds ≥ 3 in `pre_exec` *before* NOFILE bump (chosen). Releases Darwin flock immediately. Then raise a too-low NOFILE so execve still has a slot.

## Recommended next step
George: `unset RUST_TEST_THREADS && cargo test --locked --lib`. Concurrent recipe: `cargo test --locked --lib -- keyed_hold_samples_open_handle_and_releases_for_reopen process_crash_before_during_after_commit_recovers_atomically` (default threads ≥ 2), five times.
