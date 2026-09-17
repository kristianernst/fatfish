# Parallel crash_child SIGKILL flake (BRA-67)

- Date: 2026-09-17
- Session: bc-abe00633-6c4c-5d97-a0ee-5e9947e49520
- Related issue: BRA-67
- Area: journal crash-child spawn / inherited fds

## What we hit
`process_crash_before_during_after_commit_recovers_atomically` expects the child to die `Some(9)`. Under default-parallel macOS `cargo test --lib` it has failed with `signal() == None` (WIFEXITED). Focused and `RUST_TEST_THREADS=1` runs pass. stderr was discarded, so a child panic or failed exec looked like a missing SIGKILL. `cloexec_inherited` used `close_range` on Linux only; Darwin `pre_exec` was a no-op. Darwin default NOFILE is 256; Linux here is 524288.

## Why it matters
A child that `execve`s the test binary inherits the suite's fd table. If the table is full, exec fails and the child exits (signal None). If lock/SQLite fds survive exec, BSD flock can outlive `Drop` and flake reopen. Serializing `check.sh` hid both.

## Options / tradeoffs
- Serialize the suite (`RUST_TEST_THREADS=1`) — rejected for BRA-67.
- Weaken SIGKILL/atomic asserts — rejected.
- Raise NOFILE in the child + CLOEXEC fds ≥ 3 on all Unix; pipe stderr into the SIGKILL assert (chosen).

## Recommended next step
Keep the SIGKILL assert. Re-prove default-parallel `cargo test --locked --lib` on Darwin Studio (George) if this Cloud Agent only has Linux.
