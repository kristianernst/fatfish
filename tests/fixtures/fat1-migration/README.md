# FAT-1 migration fixtures

Synthetic on-disk layouts for CLI behaviour tests in `tests/it/fat1_migration.rs`.
See `docs/design/fat1-migration-test-plan.md`.

## Rules

- **Fixture files only.** Keychain-era state is modelled as files under this tree.
  Nothing here, and no test that uses it, may read a real Keychain or call the
  `security` CLI, even on macOS (George, FAT-1 board).
- Exclusive temp homes (`0700`, create-new) receive planted copies; fixtures are
  never used as a live `--home`.

## Layouts

| Path | Meaning |
| --- | --- |
| `keychain-era/agents/` | Journal path exists (`DIR/agents/`) and **no** `agents.key`. Stands for the retired SP-03 / Keychain-era layout: the key lived outside the home. No released build keyed a journal via Keychain; this is synthetic refuse coverage only. |
| `keys/valid-32.hex` | 32-byte key as 64 hex chars. Planted as `agents.key` for overwrite / wrong-key / O_EXCL cases. |
| `keys/truncated-16.hex` | 16-byte key as 32 hex chars. Must be refused as `key_invalid`. |

Partial init / crash states (key without journal, zero-byte key, symlink key, loose modes) are built in the test process on exclusive temp dirs; they are not checked in as live homes.
