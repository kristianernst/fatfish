---
name: synthetic-feedback
description: Run fatfish's M1.0 synthetic Rust and native probe feedback loop, including expected denials and concrete evidence. Use when validating probe changes or a fresh worktree; this does not validate real-work capture.
---

# fatfish synthetic feedback

Run from the assigned worktree root. The feedback surface is the Rust CLI, the macOS probe, and the owner UI. Keep `sh scripts/check.sh` as the tip gate. Storage and SP-03 plans stay in [m1.2-storage](../../../docs/test-plans/m1.2-storage.md) and [sp03-physical-lifecycle](../../../docs/test-plans/sp03-physical-lifecycle.md). Read the [runbook](../../../spikes/M1.0/README.md) for native experiments beyond this loop and [findings](../../../spikes/M1.0/findings.md) for unpassed release gates.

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

Require exit 0 from both. `check.sh` runs fmt, Clippy (warnings denied), tests, fixtures, the SP-03 evidence and fake-lane report self-tests, and, on macOS, an ad-hoc signed native build. A checksum failure needs investigation; never regenerate `SHA256SUMS.txt` as a workaround. It lists frozen handoff artifacts only (`docs/archive/`, `assets/`, frozen `contracts/` and `examples/` originals); do not add live trees.

On Linux, Cloud Agents exercise the owner/journal/policy surfaces with the FakeAdapter only via `sh scripts/linux-fake-lane.sh`. Require `run_class=fake_acquisition`, `live_ax=false`, `capture_enabled=false`; see [linux-fake-lane](../../../docs/acceptance/linux-fake-lane.md). This does not run live AX.

## Check the expected denial

Run separately so the nonzero status is visible:

```sh
cargo run --locked -- sqlcipher-inspect /fatfish/nonexistent/library.dylib
```

Require exit 2 with `status: BLOCKED`, `reason: library_unavailable`, and `capture_enabled: false`. A Cargo build error is not this negative control. Do not grant recording/Accessibility permissions, create Keychain items, enable capture or live AX, or replace the production SQLCipher pin in `native/sqlcipher-build.json` to make this loop pass.

## Focused lanes (linked out)

Each lane's commands, required status lines and gates live with its evidence; follow those rather than copying recipes here. The [tests](../../../tests/probes.rs) and [fixture runner](../../../src/fixtures.rs) define the current oracle.

| Lane | Where it lives |
| --- | --- |
| M1.2 encrypted journal | [m1.2-journal-evidence](../../../acceptance/m1.2-journal-evidence.md), [m1.2-sqlcipher-test-fixture](../../../docs/test-plans/m1.2-sqlcipher-test-fixture.md) |
| M1.3 synthetic native text | [m1.3-native-text-evidence](../../../acceptance/m1.3-native-text-evidence.md) |
| M1.3 enrolled-app E2E | [m1.3-enrolled-app-evidence](../../../acceptance/m1.3-enrolled-app-evidence.md) |
| M1.3 live AX (TextEdit) | [m1.3-live-ax-evidence](../../../acceptance/m1.3-live-ax-evidence.md) |
| Owner controls / owner UI | [BRA-63](https://linear.app/brainf/issue/BRA-63), `cargo test --locked --lib owner` |
| Native owner marker continuity | [BRA-70](https://linear.app/brainf/issue/BRA-70), `cargo test --locked --lib owner_ui` |
| Native owner session block | [BRA-71](https://linear.app/brainf/issue/BRA-71), `cargo test --locked --lib session_` |
| Owner AX rehearsal / new window | [bra73-owner-ax-rehearsal](../../../docs/test-plans/bra73-owner-ax-rehearsal.md) ([BRA-73](https://linear.app/brainf/issue/BRA-73), [BRA-74](https://linear.app/brainf/issue/BRA-74)) |
| SP-03 signed harness, Keychain, physical lock/sleep rows | [sp03-macos-signed-harness](../../../acceptance/sp03-macos-signed-harness.md), [sp03-physical-lifecycle](../../../docs/test-plans/sp03-physical-lifecycle.md) |

Native build and SDK notes (`FATFISH_SDK`) are in the [runbook](../../../spikes/M1.0/README.md); the macOS 27 `E0463` strip workaround ([rust-lang/rust#157750](https://github.com/rust-lang/rust/issues/157750)) is commented in [build-probe.sh](../../../scripts/build-probe.sh). Other Unix hosts skip the native build; report that reduced coverage.

## Report the result

Report the commit, platform/toolchain, commands and exit codes, fixture assertions, and unresolved native gates to the owning Fleet issue. Store useful new findings under `docs/reflections/`. [BRA-31](https://linear.app/brainf/issue/BRA-31/holding-agent-feedback-simulator-post-m10-basics) tracks a later simulator; documentation and green synthetic probes alone do not promote it to Working or pass SP-01/02/03.
