# FAT-1 migration / keyfile CLI test plan

Owner-only SQLCipher key file (`agents.key`, 0600 in a 0700 dir). Retires
Keychain / Personal Team. Implementation: FAT-1 key-file PR #270. Coverage:
fixtures + CLI behaviour tests (added in #288, switched on in #270).

Boarded on FAT-1 (George, 2026-11-06):

1. Keychain-era state is **fixture files only**. Nothing may read a real
   Keychain or call the `security` CLI, even on macOS.
2. A crash mid-migration (here: mid-`init` / key+journal create) must leave
   either the old state or the new one — **never** a `journal.db` without an
   `agents.key`. Covered by process-level SIGKILL and filesystem pre-states;
   precise kill seams would need `cfg(test)` hooks in the engine (not added).
3. The key-folder cases were `#[ignore]`d until the key-file branch landed.
   #270 switches them on; nothing in this file is ignored now.

## Files

| Path | Role |
| --- | --- |
| `tests/fixtures/fat1-migration/` | Synthetic layouts + hex key blobs |
| `tests/it/fat1_migration.rs` | CLI behaviour tests |
| `tests/it/main.rs` | One `mod fat1_migration;` line |
| `docs/design/fat1-migration-test-plan.md` | This plan |

## Accepted Keychain-era outcome

CHANGELOG / `docs/scope.md`: **no migration** — no released build keyed a
journal via Keychain; SP-03 harness only. The synthetic Keychain-era fixture
(`agents/` present, no `agents.key`) must be **refused** with `key_missing`, not
rewritten into a keyfile. A future migrate-in-place would need a new test row;
today refuse is the pinned behaviour.

JSON `code` values are the v1 contract. Piped stderr lines are pinned where the
key-file PR fixed them (`Journal found but no key`, `Key folder is open to others`
plus the `chmod 700` fix line).

## Case table

| Behaviour | Fixture / setup | Expected | Status |
| --- | --- | --- | --- |
| Fresh install: 0600 key, 0700 key dir + journal dir | empty exclusive `--home` | `init` 0; modes 0600/0700; `journal.db` present | **live** |
| Reopen | after init | second `init` → `already_initialized`; `status` 0 | **live** |
| Digest intact across reopen | note ingested, then new processes | `recent` still shows body; key bytes unchanged | **live** |
| Keychain-era synthetic → refuse | `fixtures/.../keychain-era` planted | `key_missing`; no key created | **live** (refuse pinned; migrate N/A) |
| Refuse 0644 / 0640 key | chmod after init | `key_permissions_too_open`; mode unchanged | **live** |
| Refuse symlinked key | rename + symlink | `key_invalid` | **live** |
| Refuse truncated / 0-byte / wrong-length key | hex fixtures + planted bytes | `key_invalid` | **live** |
| Refuse non-file key path | `agents.key` as directory | `key_invalid` | **live** |
| Missing key with journal path | same as Keychain-era | `key_missing` | **live** |
| O_EXCL: pre-planted key not overwritten | plant `keys/valid-32.hex` | `journal_missing`; bytes unchanged | **live** |
| Concurrent `init` race | 8 processes | exactly one creates; the other seven exit 0 `already_initialized`; one 0600 32-byte key with one link; no key temp left | **live** |
| Mid-init SIGKILL | kill process group at 0–20 ms delays | never `journal.db` without key; reopen refuses or works; one more `init` leaves no `.agents.key.*` temp | **live** (timing; see limits) |
| Crash-orphaned key temp reaped | plant `.agents.key.<dead-pid>.<nonce>` (0600, ≤32 bytes, incl. a hard link to the key) | next `init` (no key yet) or `status` (key present) deletes it; key bytes and link count intact | **live** |
| Live / unprovable key temps kept | live-pid temp; loose (0640), oversized (33-byte) and symlinked namesakes | all kept; only dead-pid regular private ≤32-byte temps are reaped (engine tests) | **live** |
| Pre-state: journal dir, no key | Keychain-era plant | `key_missing` | **live** |
| Pre-state: key, no `journal.db` | planted 32-byte key | `journal_missing` | **live** |
| Half-written 0-byte key | empty `agents.key` | `key_invalid` | **live** |
| Refuse 0755 (and other loose) key directory | chmod key parent | `key_permissions_too_open`; stderr names folder + `chmod 700` | **live** |
| `init` refuses open folder before writing key | pre-create home 0755 | refuse; no key / no journal | **live** |
| Symlinked key folder judged by target | rename dir, symlink, loosen target | refuse when target open | **live** |
| Foreign-uid key folder | engine uses `/root`; CLI stand-in = open folder we own | `key_permissions_too_open` | **live** (CLI stand-in; true other-uid is engine test `a_key_folder_owned_by_another_user_is_refused` (`/root`)) |

## Mid-migration crash coverage — limits

BRA-190's schema SIGKILL harness uses `cfg(test)` crash points inside journal
rekey. This slice adds no seams to the engine. This plan therefore uses:

1. **Filesystem pre-states** that mimic interrupted init (journal path without
   key; key without `journal.db`; zero-byte key).
2. **Process-level SIGKILL** of `fatfish init` (process group) at several delays.

Invariant asserted after every outcome: `!(journal.db.exists() && !agents.key.exists())`.
Reopen then either works (complete new state) or refuses with a stable code
(old / partial state). Timing cannot hit every instruction; the engine
could add optional `cfg(test)` seams to tighten kill points without changing
these behavioural tests (not done in #270).

## Confirmed in #270

- Refuse (not migrate) for Keychain-era / journal-without-key is the product
  behaviour: no released build keyed a journal via Keychain, so the migration is
  documented N/A (CHANGELOG, `docs/scope.md`).
- Folder and key refusal lines are pinned exactly in the tests.
- Foreign-uid stays engine-tested; no CLI flag splits the key parent from `--home`.

## Running

```bash
# all cases, also run by check.sh
cargo test --locked --test it fat1_migration
```
