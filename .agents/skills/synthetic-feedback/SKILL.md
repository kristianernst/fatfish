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
dir=$(mktemp -u "${TMPDIR:-/tmp}/fatfish-denial-XXXXXX")
cargo run --locked -- sqlcipher-exercise "$dir"
cargo run --locked -- sqlcipher-exercise "$dir"; rm -rf "$dir"
```

The first run must exit 0 with `wrong_key: SQLITE_NOTADB`, `missing_key: SQLITE_NOTADB` and `database_unchanged_by_wrong_key: true`. It exits 2 if the linked SQLCipher opens the store under a wrong or missing key. SQLCipher's `hmac check failed` lines on stderr are that expected rejection. The second run must exit 2 with `status: BLOCKED`, `reason: fixture_directory_must_be_new` and `capture_enabled: false`, because an existing store is never reused or reset. A Cargo build error is not this negative control. Do not grant recording/Accessibility permissions, create Keychain items, enable capture or live AX, or replace the production SQLCipher pin in `native/sqlcipher-build.json` to make this loop pass.

When preflight reports no console/login session, the bounded denial check is:

```sh
target/native/FatFishProbe.app/Contents/MacOS/FatFishProbe windows baseline
```

Expect exit 2 with `console_session_unavailable_no_appkit_or_capture`. Record the blocker and stop native testing there.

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
| Native owner marker continuity | [in-file section](#native-owner-marker-continuity-bra-70), [BRA-70](https://linear.app/brainf/issue/BRA-70), `cargo test --locked --lib owner_ui` |
| Native owner session block | [in-file section](#native-owner-session-block-bra-71), [BRA-71](https://linear.app/brainf/issue/BRA-71), `cargo test --locked --lib session_` |
| Owner AX rehearsal / new window | [bra73-owner-ax-rehearsal](../../../docs/test-plans/bra73-owner-ax-rehearsal.md) ([BRA-73](https://linear.app/brainf/issue/BRA-73), [BRA-74](https://linear.app/brainf/issue/BRA-74)), `env -u FATFISH_LIVE_AX cargo test --locked --lib selection`, `env -u FATFISH_LIVE_AX cargo test --locked --lib runtime::ax` |
| SP-03 signed harness, Keychain, physical lock/sleep rows | [sp03-macos-signed-harness](../../../acceptance/sp03-macos-signed-harness.md), [sp03-physical-lifecycle](../../../docs/test-plans/sp03-physical-lifecycle.md) |

Native build and SDK notes (`FATFISH_SDK`) are in the [runbook](../../../spikes/M1.0/README.md); the macOS 27 `E0463` strip workaround ([rust-lang/rust#157750](https://github.com/rust-lang/rust/issues/157750)) is commented in [build-probe.sh](../../../scripts/build-probe.sh). Other Unix hosts skip the native build; report that reduced coverage.

The storage module uses Unix APIs; do not claim Windows support.

## Native owner safety (BRA-70, BRA-71)

Restored verbatim from the pre-collapse runbook; these guards are not documented elsewhere.

### Native owner marker continuity (BRA-70)

The signed native panel reads the existing synthetic fixture key from Data
Protection Keychain. It never creates a key or replaces a failed journal. The
Rust `owner-ui serve` command still uses an ephemeral process key; use the native
panel for pre/post-renewal continuity. After the separately authorized signing
setup below:
(That signing setup now lives in the SP-03 row of the [lane table](#focused-lanes-linked-out) above: [sp03-macos-signed-harness](../../../acceptance/sp03-macos-signed-harness.md).)

```sh
PROBE=target/native/FatFishProbe.app/Contents/MacOS/FatFishProbe
"$PROBE" owner-controls create "" "$NEW_DIRECTORY"
# Close the panel before reopening the same absolute directory.
"$PROBE" owner-controls reopen "" "$NEW_DIRECTORY"
```

`create` requires a new directory; `reopen` requires an existing intact journal
and starts Paused. Enroll, Start, enter a synthetic marker (1–512 UTF-8 bytes),
then Add marker. Start alone adds no text. Pause stays Pausing until Wait for
ack; Stop is also available from the menu bar. Inspect searches the entered
query, or shows recent markers when empty. Close stops and terminates the
native process, releasing the journal. On reopen, inspect the first marker
before Start and Add marker for the second one. Do not use `journal-reopen` on
an owner journal: that command validates a different fixed SP-03 fixture.

```sh
cargo test --locked --lib owner_ui -- --nocapture
```

Require `OWNER_MARKER_REOPEN_PASS`, two retained markers, reopens paused, and
passing wrong/missing-key, corrupt-store, and bounded-input cases. This is
synthetic Rust evidence; native, profile renewal, and physical rows remain
separate operator evidence.

### Native owner session block (BRA-71)

The native owner panel installs session/sleep/display/power-off observers before
opening its journal. Every observed transition, including apparent wake, calls
the Rust owner barrier, clears retained views, and drops the journal. A failed
barrier still releases the handle but reports `barrier_confirmed: false`; it
must not be recorded as a confirmed stop. The panel stays Blocked. Close it,
then explicitly run `owner-controls reopen` with an empty library slot and the same directory.
Reopen reads the existing Keychain item again and starts Paused. No signal
automatically reopens, resumes, creates a key, or replaces a failed store.

Before protected owner operations, before publishing their retained results,
and on a 0.5-second common-mode timer, the panel checks console/login availability,
a fresh noninteractive Keychain read, and the root IORegistry Boolean
`IOConsoleLocked`. Protected results must still match the operation's epoch.
Pause, Stop and Wait for ack bypass these checks and publish status without
retained text, so safety actions do not depend on key availability. Close is
also unconditional. A true, missing, or malformed lock hint blocks. A false
hint or successful key read never resumes a blocked panel. The hint is **not**
a supported universal or immediate lock detector;
event delivery, polling and the operation itself have timing gaps. Public
[session resignation notifications](https://developer.apple.com/documentation/appkit/nsworkspace/sessiondidresignactivenotification)
cover session switching. SP-01 coverage and any real-work/unattended capture
approval remain unestablished. This repair supports supervised synthetic owner
testing only; it does not explain an observed delay in Keychain denial.

```sh
cargo test --locked --lib session_ -- --nocapture
```

Require `NATIVE_OWNER_SESSION_BLOCK_PASS`: pending work revoked, writer released
while the blocked panel still exists, retained views cleared, no wake resume,
and two markers preserved across explicit keyed reopen. The pause-failure test
must report failure and still release the writer. Existing `owner_ui` denial
tests cover wrong/missing keys and corrupt stores without replacement.

For separately authorized physical proof, retain both `owner_session_block`
(Rust barrier result, receipt/completion monotonic times, `journal_open: false`)
and `owner_controls` / `session_blocked` (native views cleared) events. Correlate
them with operator timestamps; `native_signal` or a raw Keychain OSStatus alone
does not prove the owner barrier. App-owned references and zeroizing buffers
are released; this is not a guarantee that every framework or allocator copy
has been erased. Re-sign and repeat continuity/physical evidence for the new
exact executable; results from its parent executable do not transfer.

## Report the result

Report the commit, platform/toolchain, commands and exit codes, fixture assertions, and unresolved native gates to the owning ticket or PR. Store useful new findings under `docs/reflections/`. [BRA-31](https://linear.app/brainf/issue/BRA-31/holding-agent-feedback-simulator-post-m10-basics) tracks a later simulator; documentation and green synthetic probes alone do not promote it to Working or pass SP-01/02/03.
