# FAT-1 migration / keyfile CLI test plan

Owner-only SQLCipher key file (`agents.key`, 0600 in a 0700 dir). Retires
Keychain / Personal Team. Implementation: `ryan/fat-1-keyfile`. Coverage in this
slice: fixtures + CLI behaviour tests in **new files only** (no edits to Ryan's
engine / CLI sources).

Boarded on FAT-1 (George, 2026-11-06):

1. Keychain-era state is **fixture files only**. Nothing may read a real
   Keychain or call the `security` CLI, even on macOS.
2. A crash mid-migration (here: mid-`init` / key+journal create) must leave
   either the old state or the new one — **never** a `journal.db` without an
   `agents.key`. Covered by process-level SIGKILL and filesystem pre-states;
   precise kill seams would need `cfg(test)` hooks in Ryan's files (off-limits).
3. Tests that need Ryan's code stay `#[ignore = "needs FAT-1 keyfile (ryan/fat-1-keyfile)"]`
   until that branch merges.

## Files

| Path | Role |
| --- | --- |
| `tests/fixtures/fat1-migration/` | Synthetic layouts + hex key blobs |
| `tests/it/fat1_migration.rs` | CLI behaviour tests |
| `tests/it/main.rs` | One `mod fat1_migration;` line |
| `docs/design/fat1-migration-test-plan.md` | This plan |

## Accepted Keychain-era outcome

Ryan's CHANGELOG / `docs/scope.md`: **no migration** — no released build keyed a
journal via Keychain; SP-03 harness only. The synthetic Keychain-era fixture
(`agents/` present, no `agents.key`) must be **refused** with `key_missing`, not
rewritten into a keyfile. A future migrate-in-place would need a new test row;
today refuse is the pinned behaviour.

CLI text for refuse paths that Ryan may reword: `TODO(pin after ryan/fat-1-keyfile head)`.
JSON `code` values are stable on main.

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
| Concurrent `init` race | 4 processes | never `journal.db` without key; usable pair or clean refuse | **live** |
| Mid-init SIGKILL | kill process group at 0–20 ms delays | never `journal.db` without key; reopen refuses or works | **live** (timing; see limits) |
| Pre-state: journal dir, no key | Keychain-era plant | `key_missing` | **live** |
| Pre-state: key, no `journal.db` | planted 32-byte key | `journal_missing` | **live** |
| Half-written 0-byte key | empty `agents.key` | `key_invalid` | **live** |
| Refuse 0755 (and other loose) key directory | chmod key parent | `key_permissions_too_open`; TTY names folder | **ignored** → Ryan |
| `init` refuses open folder before writing key | pre-create home 0755 | refuse; no key / no journal | **ignored** → Ryan |
| Symlinked key folder judged by target | rename dir, symlink, loosen target | refuse when target open | **ignored** → Ryan |
| Foreign-uid key folder | engine uses `/root`; CLI stand-in = open folder we own | `key_permissions_too_open` | **ignored** → Ryan (true other-uid is engine-only; CLI cannot retarget key parent) |

## Mid-migration crash coverage — limits

BRA-190's schema SIGKILL harness uses `cfg(test)` crash points inside journal
rekey. We **must not** add seams in Ryan's files. This plan therefore uses:

1. **Filesystem pre-states** that mimic interrupted init (journal path without
   key; key without `journal.db`; zero-byte key).
2. **Process-level SIGKILL** of `fatfish init` (process group) at several delays.

Invariant asserted after every outcome: `!(journal.db.exists() && !agents.key.exists())`.
Reopen then either works (complete new state) or refuses with a stable code
(old / partial state). Timing cannot hit every instruction; when Ryan's branch
merges, optional `cfg(test)` seams in *his* tree can tighten kill points without
changing these behavioural tests.

## What Ryan must confirm

- Refuse (not migrate) for Keychain-era / journal-without-key remains the product
  behaviour after merge.
- Exact TTY lines for `KEY_DIR_OPEN` / `KEY_DIR_NOT_YOURS` (ignored tests assert
  substrings; pin after branch head).
- Foreign-uid stays engine-tested; no CLI flag to split key parent from `--home`.

## Running

```bash
# main / check.sh — ignored tests stay off
cargo test --locked --test it fat1_migration

# against a scratch worktree of ryan/fat-1-keyfile
cargo test --locked --test it fat1_migration -- --include-ignored
```
