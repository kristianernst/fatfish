# M1 adversarial native boundaries — BRA-62

Synthetic-only. Live AX, ScreenCapture, and physical SP-03 lock/sleep/logout/reboot
gates remain NOT RUN. Lars owns black-box fixtures in parallel; these are the
in-tree hooks and oracles.

## Reproduce

```sh
sh scripts/check.sh
cargo test --locked --lib journal::tests::adversarial -- --nocapture
cargo test --locked --lib runtime::adversarial -- --nocapture
```

## Oracle

| Case | Outcome |
|---|---|
| Late native response after `revoke_uncommitted` | Denied `EpochChanged`; no commit. A later capture under the new generation may commit. |
| Pause inside the commit transaction (`live` fails on the in-transaction recheck) | `RevokedInFlight(Paused)`; observations/payloads/FTS stay 0. |
| Restart after acknowledged permission change | Late callback discarded. Reopen is paused. Capture stays denied (`Paused`, then `PermissionMissing`) until explicit resume and a live grant. |
| Forget vs queued/held/late | Queue drained; late callback denied; held complete is absent; search empty on reopen. No resurrection. |
| Missing / wrong / empty key | No directory created, or existing bytes unchanged. `create=true` on an existing store is `journal_directory_must_be_new`. |
| Interrupted first create (empty reserved file) | `journal_missing_no_reset`; file stays 0 bytes. Retry `create=true` does not replace it. |
| Plaintext SQLite header | `journal_plaintext_refused`; file unchanged. |
| Concurrent second writer | `journal_writer_already_open`. |
| Rejected reopen while a writer is live | Writer lock is taken before any `journal.db` open. Unreadable live DB still returns `journal_writer_already_open` (probe-first would be `journal_file_unavailable_no_reset`). Subprocess exclusive fcntl stays blocked; live search still works. |
| Unreadable `writer.lock` while a writer is live | Open returns `journal_file_unavailable_no_reset` without opening `journal.db`. Subprocess exclusive fcntl stays blocked; live search still works. After drop, writable `F_WRLCK` succeeds. |
| `Fault` `index` / `delete` | Write/delete is an explicit failure; no partial observation; delete fault leaves the row until a successful forget. |

No plaintext fallback. No silent journal replacement.

## Limits

- Physical Keychain/lock matrix is BRA-48 / BRA-60, not this stream.
- Live AX product work is BRA-61, not this stream.
