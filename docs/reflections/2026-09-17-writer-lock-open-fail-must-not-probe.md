# writer.lock open-fail must not header-probe

- Date: 2026-09-17
- Session: bc-b01f2ed7
- Related issue: BRA-62
- Area: journal open / POSIX locks

## What we hit
`1af63d36` took `writer.lock` before the plaintext header probe, then still called `refuse_plaintext_journal` when the lock file could not be opened. That `File::open`/`close` of `journal.db` drops live SQLCipher POSIX locks. `chmod 000` on `writer.lock` is the repro.

The lock-oracle child must open the DB read-write. `File::open` + `F_WRLCK` is EBADF (Darwin exit 2) and false-passes. Extra live lock-probe children during parallel `check.sh` have flaked unrelated `journal_writer_already_open`.

## Why it matters
Linux OFD locks can leave live search working after a probe close. Error string `journal_file_unavailable_no_reset` is the same on the buggy and fixed paths. Only a writable `F_WRLCK` child, or a structural return before any DB open, proves the contract.

## Options / tradeoffs
- Fail closed on lock-open-fail without touching `journal.db` (chosen).
- Probe after lock-open-fail only when no writer can exist — false; the lock file can be unreadable while a writer is live.

## Recommended next step
Keep `exclusive_db_lock_child` writable; CLOEXEC on `writer.lock` and inherited fds. Do not add more live-writer children than the two P1/P2 oracles.
