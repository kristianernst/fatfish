---
name: synthetic-feedback
description: Run fatfish's M1.0 synthetic Rust feedback loop, including expected denials and concrete evidence. Use when validating probe changes or a fresh worktree; this does not validate real-work capture.
---

# fatfish synthetic feedback

Run from the assigned worktree root. The feedback surface is the Rust CLI and the owner UI. The signed macOS probe and its Keychain path were retired in FAT-1. Keep `sh scripts/check.sh` as the tip gate. Storage plans stay in [m1.2-storage](../../../docs/test-plans/m1.2-storage.md). Read the [runbook](../../../spikes/M1.0/README.md) for native experiments beyond this loop and [findings](../../../spikes/M1.0/findings.md) for unpassed release gates.

## Pin

Use the pin in `rust-toolchain.toml` (currently 1.91.1, including rustfmt and Clippy). If absent:

```sh
rustup toolchain install 1.91.1 --profile minimal --component rustfmt --component clippy
```

Use `--locked` throughout. Do not change dependency versions or the lockfile to make setup pass. Use the runbook's `RUSTUP_TOOLCHAIN=stable` workaround only when that compiler matches the pin exactly.

## Run the loop

```sh
git rev-parse HEAD
sh scripts/check.sh
shasum -a 256 -c SHA256SUMS.txt
```

Require exit 0 from both. `check.sh` runs fmt, Clippy (warnings denied), tests, fixtures, the fake-lane report self-test, and, on macOS, an ad-hoc signed `fatfish.app` build. A checksum failure needs investigation; never regenerate `SHA256SUMS.txt` as a workaround. It lists frozen handoff artifacts only (`docs/archive/`, `assets/`, frozen `contracts/` and `examples/` originals); do not add live trees.

On Linux, Cloud Agents exercise the owner/journal/policy surfaces with the FakeAdapter only via `sh scripts/linux-fake-lane.sh`. Require `run_class=fake_acquisition`, `live_ax=false`, `capture_enabled=false`; see [linux-fake-lane](../../../docs/acceptance/linux-fake-lane.md). This does not run live AX.

## Check the expected denial

Run separately so the nonzero status is visible:

```sh
dir=$(mktemp -u "${TMPDIR:-/tmp}/fatfish-denial-XXXXXX")
cargo run --locked -- sqlcipher-exercise "$dir"
cargo run --locked -- sqlcipher-exercise "$dir"; rm -rf "$dir"
```

The first run must exit 0 with `wrong_key: SQLITE_NOTADB`, `missing_key: SQLITE_NOTADB` and `database_unchanged_by_wrong_key: true`. It exits 2 if the linked SQLCipher opens the store under a wrong or missing key. SQLCipher's `hmac check failed` lines on stderr are that expected rejection. The second run must exit 2 with `status: BLOCKED`, `reason: fixture_directory_must_be_new` and `capture_enabled: false`, because an existing store is never reused or reset. A Cargo build error is not this negative control. Do not grant recording/Accessibility permissions, create Keychain items, enable capture or live AX, or replace the production SQLCipher pin in `native/sqlcipher-build.json` to make this loop pass.

## Focused lanes (linked out)

Each lane's commands, required status lines and gates live with its evidence; follow those rather than copying recipes here. The [tests](../../../tests/it/probes.rs) and [fixture runner](../../../src/fixtures.rs) define the current oracle.

Fixture JSON is embedded at compile time. Use Cargo after editing `tests/fixtures/`; an old binary does not reread those files.

| Lane | Where it lives |
| --- | --- |
| M1.2 encrypted journal | [m1.2-journal-evidence](../../../acceptance/m1.2-journal-evidence.md), [m1.2-sqlcipher-test-fixture](../../../docs/test-plans/m1.2-sqlcipher-test-fixture.md) |
| M1.3 synthetic native text | [m1.3-native-text-evidence](../../../acceptance/m1.3-native-text-evidence.md) |
| M1.3 enrolled-app E2E | [m1.3-enrolled-app-evidence](../../../acceptance/m1.3-enrolled-app-evidence.md) |
| M1.3 live AX (TextEdit) | [m1.3-live-ax-evidence](../../../acceptance/m1.3-live-ax-evidence.md) |
| Owner controls / owner UI | [BRA-63](https://linear.app/brainf/issue/BRA-63), `cargo test --locked --lib owner` |
| Owner marker continuity | [BRA-70](https://linear.app/brainf/issue/BRA-70), `cargo test --locked --lib owner_ui` |
| Owner AX rehearsal / new window | [bra73-owner-ax-rehearsal](../../../docs/test-plans/bra73-owner-ax-rehearsal.md) ([BRA-73](https://linear.app/brainf/issue/BRA-73), [BRA-74](https://linear.app/brainf/issue/BRA-74)), `env -u FATFISH_LIVE_AX cargo test --locked --lib selection`, `env -u FATFISH_LIVE_AX cargo test --locked --lib runtime::ax` |
| SP-03 signed harness, Keychain | Retired (FAT-1); historical record in [sp03-macos-signed-harness](../../../acceptance/sp03-macos-signed-harness.md) |

`scripts/build-app.sh` needs Xcode and XcodeGen (`brew install xcodegen`). For the app itself, `fatfish.app/Contents/MacOS/fatfish --synthetic --snapshot-dir DIR` writes every surface as a PNG over made-up data and exits. Other Unix hosts skip the native build; report that reduced coverage.

The storage module uses Unix APIs; do not claim Windows support.

## Native owner panel (retired)

The signed native owner panel (BRA-70, BRA-71) read its key from the Data
Protection Keychain. It was deleted with the rest of the SP-03 probe in FAT-1;
its last version is at `git show 6cf37eb:native/Owner.swift`. The Rust owner
tests still run:

```sh
cargo test --locked --lib owner_ui -- --nocapture
```

Require `OWNER_MARKER_REOPEN_PASS`, two retained markers, reopens paused, and
passing wrong/missing-key, corrupt-store, and bounded-input cases.

## Report the result

Report the commit, platform/toolchain, commands and exit codes, fixture assertions, and unresolved native gates to the owning ticket or PR. Store useful new findings under `docs/reflections/`. [BRA-31](https://linear.app/brainf/issue/BRA-31/holding-agent-feedback-simulator-post-m10-basics) tracks a later simulator; documentation and green synthetic probes alone do not promote it to Working or pass SP-01/02/03.
