---
name: synthetic-feedback
description: Run fatfish's M1.0 synthetic Rust and native probe feedback loop, including expected denials and concrete evidence. Use when validating probe changes or a fresh worktree; this does not validate real-work capture.
---

# fatfish synthetic feedback

Run from the assigned worktree root. The feedback surface is the Rust CLI, the macOS probe, and the owner UI. Keep `sh scripts/check.sh` as the tip gate. Storage and SP-03 plans stay in [m1.2-storage](../../../docs/test-plans/m1.2-storage.md) and [sp03-physical-lifecycle](../../../docs/test-plans/sp03-physical-lifecycle.md). Read the [runbook](../../../spikes/M1.0/README.md) for native experiments beyond this loop and [findings](../../../spikes/M1.0/findings.md) for unpassed release gates.

## Establish the environment

```sh
git rev-parse HEAD
git status --short
rustup toolchain list
rustc --version
cargo --version
```

Use the pin in `rust-toolchain.toml` (currently 1.91.1, including rustfmt and Clippy). If absent, the existing CI bootstrap is:

```sh
rustup toolchain install 1.91.1 --profile minimal --component rustfmt --component clippy
```

The runbook's `RUSTUP_TOOLCHAIN=stable` workaround is machine-specific. Use it only when that compiler matches the pin exactly. The verified fresh worktree had the named 1.91.1 toolchain and cached dependencies; it needed no override. Use `--locked` throughout. Recover missing network/cache access within the task's authorization; do not change dependency versions or the lockfile to make setup pass. Offline mode only helps when the dependencies are already cached.

## Run and inspect the loop

```sh
sh scripts/check.sh
shasum -a 256 -c SHA256SUMS.txt
```

The check script runs formatting, Clippy with warnings denied, tests, fixtures, and, on macOS, an ad-hoc signed native build. Require exit 0 from both commands. A checksum failure needs investigation; do not regenerate the archive checksum manifest as a workaround. Root `SHA256SUMS.txt` lists frozen handoff artifacts only (`docs/archive/`, `assets/`, frozen `contracts/` and `examples/` originals). Do not add live trees (`README.md`, `acceptance/`, `decisions/`, `contracts/m12/`, `examples/m12/`).

### M1.3 synthetic native text

Live policy authority + fake adapter + encrypted journal. No AX or ScreenCapture.

```sh
cargo test --locked --lib runtime::native_text -- --nocapture
```

Require `status: SYNTHETIC_NATIVE_TEXT_PASS`, `enrolled_app_e2e: NOT_STARTED`, and `capture_enabled: false`. The fixture directory is removed. See [M1.3 evidence](../../../acceptance/m1.3-native-text-evidence.md).

```sh
cargo run --locked -- native-text-exercise /absolute/pinned/library /absolute/new/fixture-directory
```

The test fixture is not the production pin in `native/sqlcipher-build.json`. The CLI exits 2 before creating a journal directory unless the library matches that pin. The passing scenario uses the test-only SQLCipher loader.

### M1.3 enrolled-app E2E

One native app enrolled through live policy + encrypted journal. Fake adapter
still supplies text. No AX or ScreenCapture. Physical lock/sleep/logout/reboot
gates remain NOT RUN and do not block this path.

```sh
cargo test --locked --lib runtime::enrolled_app -- --nocapture
```

Require `status: ENROLLED_APP_E2E_PASS`, `enrolled_app_e2e: PASS`,
`physical_lock_sleep_logout_reboot: NOT_RUN`, and `capture_enabled: false`.
The fixture directory is removed. See [enrolled-app evidence](../../../acceptance/m1.3-enrolled-app-evidence.md).

```sh
cargo run --locked -- enrolled-app-exercise /absolute/pinned/library /absolute/new/fixture-directory
```

The test fixture is not the production pin in `native/sqlcipher-build.json`. The CLI exits 2 before creating a journal directory unless the library matches that pin.

### BRA-86 Linux fake lane

Cloud Agents iterate owner enroll→start→pause→revoke→reopen plus the
existing journal/policy/fixture surfaces on Linux, FakeAdapter only:

```sh
sh scripts/linux-fake-lane.sh
```

Require `run_class=fake_acquisition`, `live_ax=false`,
`capture_enabled=false`. See [linux-fake-lane](../../../docs/acceptance/linux-fake-lane.md).
`sh scripts/check.sh` stays the tip gate. This does not run live AX.

### BRA-63 owner controls (Rust interface)

Library `fatfish_spikes::owner::OwnerControls` plus CLI. No UI. Synthetic
adapter and encrypted journal. Enrollment, recording (requested vs confirmed),
and journal availability are separate snapshot fields. Pause is `Pausing`
until `poll` acks; `stop` is an independent stop path; `close`/`Drop` also
stop the recorder. Inspect/search read the journal.

```sh
cargo test --locked --lib owner -- --nocapture
```

Require `status: OWNER_CONTROLS_PASS`, `ui: false`, `live_ax: false`,
`requested_pause_not_confirmed: true`, `independent_stop: true`,
`close_stops_recorder: true`, `inspect_from_journal: true`,
`capture_enabled: false`. The fixture directory is removed.

```sh
cargo run --locked -- owner-controls-exercise /absolute/pinned/library /absolute/new/fixture-directory
```

The test fixture is not the production pin in `native/sqlcipher-build.json`. The CLI exits 2 before creating a journal directory unless the library matches that pin.

### BRA-63 owner UI (thin inspector)

Local HTML inspector + Darwin panel over `OwnerControls`. Pause stays
`Pausing…` until `poll` acks. Inspect/search read the journal.

```sh
cargo test --locked --lib owner_ui -- --nocapture
```

Require `status: OWNER_UI_PASS`, `backend: owner_controls`,
`pausing_until_ack: true`, `independent_stop: true`, `close_stops: true`,
`search_from_journal: true`, `capture_enabled: false`. HTML snapshots show
Pausing… then Paused. Native AppKit is NOT_ESTABLISHED on Linux.

```sh
cargo run --locked -- owner-ui exercise /absolute/pinned/library /absolute/new/fixture-directory [html-directory]
```

The test fixture is not the production pin in `native/sqlcipher-build.json`. The CLI exits 2 before creating a journal directory unless the library matches that pin.

### Native owner marker continuity (BRA-70)

The signed native panel reads the existing synthetic fixture key from Data
Protection Keychain. It never creates a key or replaces a failed journal. The
Rust `owner-ui serve` command still uses an ephemeral process key; use the native
panel for pre/post-renewal continuity. After the separately authorized signing
setup below:

```sh
PROBE=target/native/FatFishProbe.app/Contents/MacOS/FatFishProbe
"$PROBE" owner-controls create "$LIBRARY" "$NEW_DIRECTORY"
# Close the panel before reopening the same absolute directory.
"$PROBE" owner-controls reopen "$LIBRARY" "$NEW_DIRECTORY"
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
then explicitly run `owner-controls reopen` with the same library and directory.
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

### BRA-73 bounded native owner AX rehearsal

The explicit `owner-ax-rehearsal create|reopen` command connects one immutable
TextEdit process/window binding to the owner's keyed journal and control
barrier. It is a synthetic-only rehearsal path, default off; ordinary
`owner-controls` remains the marker fixture. Follow the
[bounded rehearsal runbook](../../../docs/test-plans/bra73-owner-ax-rehearsal.md).
`owner-ax-discover PID` reads only existing-trust process/window metadata and
returns operational binding identifiers; it never reads text, titles or paths.
Missing unique TextEdit AX identifiers block the trial, with no fallback.
The metadata-only `owner-ax-check PID START_NS AX_IDENTIFIER` checks an already
known binding without reading text. Missing/duplicate identifiers deny; never
replace AXIdentifier with a title/frontmost fallback.

Some TextEdit builds reuse AXIdentifier across distinct standard windows and
dialogs. `CFEqual` distinguishes the objects; deduplicating identifier strings
or using CFHash as a transferable identity is unsafe. BRA-74 adds the separate
`owner-ax-new-window create|reopen LIBRARY DIRECTORY PID START_NS SECONDS` mode:
wait for `WAITING_FOR_NEW_WINDOW`, then open exactly one synthetic standard
window within 60 seconds. TextEdit can return `AXCannotComplete` for `AXWindows`
while its Open dialog closes. Retry complete metadata polls only while waiting,
using the fixed baseline and deadline; a selected binding still fails closed.
Baseline and selected AX references remain owned in
the same process; the selected reference is revalidated before/after acquisition.
Selection reads metadata only and precedes Keychain/journal opening. Reopen
selects again and requires Enroll. See the bounded rehearsal runbook above.

```sh
env -u FATFISH_LIVE_AX cargo test --locked --lib selection -- --nocapture
env -u FATFISH_LIVE_AX cargo test --locked --lib runtime::ax -- --nocapture
```

The selection tests cover aliases, ambiguity, old-window role changes, removed
or replaced references, session cancellation, expiry, and no journal opening on
failed selection. These synthetic and CF object tests do not read native text.

```sh
env -u FATFISH_LIVE_AX cargo test --locked --lib rehearsal -- --nocapture
```

Require `OWNER_AX_REHEARSAL_SYNTHETIC_PASS`, `live_ax=false`, and
`capture_enabled=false`. These tests inject AX trees only; the native timer and
postflight callback still need exact-build proof. Re-sign and repeat applicable
signed/physical evidence for this new executable. George's build/scope gate and
Kristian's personal authorization remain separate. No permissions or live AX
may be enabled as part of this software feedback loop.

### M1.3 live AX (one enrolled app)

Bound Accessibility path for `com.apple.TextEdit`. FakeAdapter is not the
acquisition path. On Linux, `macos_ax` is `NOT_RUN`; Mac-gated tests still
compile behind `cfg(macos)`. A Mac operator on a dedicated test account can
promote live AX with `FATFISH_LIVE_AX=1`, `FATFISH_LIVE_AX_PID`,
`FATFISH_LIVE_AX_WINDOW`, and optional `FATFISH_LIVE_AX_START`
(synthetic TextEdit document only).

```sh
cargo test --locked --lib runtime::ax -- --nocapture
cargo test --locked --lib runtime::live_ax -- --nocapture
```

Require `status: LIVE_AX_SLICE_PASS`, `first_supported_app: com.apple.TextEdit`,
`macos_ax: NOT_RUN` on Linux, `frontmost_text_absent: true`,
`independent_edit_searched: true` (edit token absent on the first
observation, then present on a later one), and `capture_enabled: false`. See
[live-AX evidence](../../../acceptance/m1.3-live-ax-evidence.md).

```sh
cargo run --locked -- live-ax-exercise /absolute/pinned/library /absolute/new/fixture-directory
```

The test fixture is not the production pin in `native/sqlcipher-build.json`. The CLI exits 2 before creating a journal directory unless the library matches that pin.

For a short fixture iteration:

```sh
cargo run --locked -- fixtures
```

Inspect the JSON as well as the exit code. Fixture JSON is embedded at compile time. Use Cargo after editing `tests/fixtures/`; an old binary does not reread those files. The [tests](../../../tests/probes.rs) and [fixture runner](../../../src/fixtures.rs) define the current oracle. Add or change a fixture only for the behavior under development.

## Check an expected failure

Run separately from success commands so the expected nonzero status is visible:

```sh
cargo run --locked -- sqlcipher-inspect /fatfish/nonexistent/library.dylib
```

Require exit 2 with `status: BLOCKED`, `reason: library_unavailable`, and `capture_enabled: false`. A Cargo build error is not this negative control.

On macOS also run:

```sh
cargo run --locked -- sqlcipher-inspect /usr/lib/libsqlite3.dylib
```

Require exit 2, `reason: sqlcipher_build_not_verified`, and a manifest with `encryption_present`, `storage_test_eligible`, and `disk_database_opened` all false. Inspection opens an in-memory connection only. The accompanying macOS test checks that the rejected library creates no fixture directory.

## Native boundary and troubleshooting

### M1.2 encrypted journal tests

`scripts/check.sh` now builds or verifies `target/sqlcipher-test/manifest.json`
before running Rust tests. This separate SQLCipher build adds DBPAGE only for the
decrypted-page deletion oracle. The test fixture is not the production pin in
`native/sqlcipher-build.json`; never copy the test artifact hash into that pin.

For a focused iteration after the build:

```sh
cargo test --locked --lib journal::tests
cargo test --locked --lib journal::tests::test_inspector_exercises_the_runtime_without_plaintext_output -- --nocapture
```

The inspector output contains assertions/counts only. Test keys stay in memory;
crash children receive keys over stdin and SIGKILL creates no core dump. Fixture
directories and decrypted-page buffers are never evidence attachments.

SQLite's `OPEN_NOFOLLOW` also rejects symlinked ancestor spellings such as `/var`
on macOS. Canonicalize the trusted fixture directory before opening its DB. Keep
the application's writer lock in its own file: locking the DB file itself with
`flock` interfered with SQLite's locks on this host and produced `SQLITE_BUSY`.

See [M1.2 evidence](../../../acceptance/m1.2-journal-evidence.md) for passing
synthetic cases and the signed-host checks that remain unproved.

On macOS, after the native build succeeds:

```sh
target/native/FatFishProbe.app/Contents/MacOS/FatFishProbe preflight
```

This reads permission/session booleans without requesting access. Exit 0 means the preflight ran; `supported_build: false` and `lock_state: unverified` remain unresolved gates. An ad-hoc signature proves local build integrity only.

When preflight reports no console/login session, the bounded denial check is:

```sh
target/native/FatFishProbe.app/Contents/MacOS/FatFishProbe windows baseline
```

Expect exit 2 with `console_session_unavailable_no_appkit_or_capture`. Record the blocker and stop native testing there. Do not grant recording/Accessibility permissions, broaden terminal access, create Keychain items, enable capture, or replace the production SQLCipher pin to make this loop pass. Permissioned windows, physical transitions, signing/Keychain behavior, and encryption success need the separate runbook experiments and owner decisions.

The native build needs Xcode and a valid macOS SDK. `scripts/build-probe.sh` accepts `FATFISH_SDK`; its default Xcode SDK can differ from `xcrun --show-sdk-path`. Preserve the working default unless an actual SDK error requires another installed SDK. Other Unix hosts skip the native build and macOS SQLite test; report that reduced coverage. This run verified macOS arm64 only. The storage module uses Unix APIs; do not claim Windows support.

On macOS 27, Rust 1.91.1 release proc macros can fail with `E0463` because dyld
rejects a `mis-aligned LINKEDIT string pool`. This matches
[rust-lang/rust#157750](https://github.com/rust-lang/rust/issues/157750).
Verified with Xcode 27.0 (27A266a): `build-probe.sh` defaults
`CARGO_PROFILE_RELEASE_STRIP=none`, preserving an explicit caller override.
Plain `sh scripts/check.sh` and later signed builds use this setting; release
optimization, the Rust pin, dependencies, and signing checks stay unchanged.

## Report the result

### Separately authorized SP-03 signed harness

For a task explicitly covering signing and Keychain lifecycle, follow the
[signed macOS runbook](../../../acceptance/sp03-macos-signed-harness.md).
`scripts/provision-probe.sh TEAM_ID` requests the fixed probe bundle's profile
through the existing Xcode account. Take the team from the certificate OU or
`codesign` TeamIdentifier, never its display-name suffix. A certificate without
an Apple-issued matching profile was insufficient (`SecItemAdd`: -34018).

Sign the dylib with the same team before pinning its final bytes; preserve hardened
library validation. CommonCrypto reports `unknown` here, so the macOS OS-build pin
is also mandatory. Run `scripts/check.sh` first, then restore certificate/profile
signing with `scripts/build-probe.sh IDENTITY_SHA1 PROFILE`, then run
`python3 -B scripts/check-sp03.py IDENTITY_SHA1 LIBRARY NEW_DIRECTORY`.
The smoke owns only a newly created synthetic Keychain item and fixture directory,
removes both on success, and leaves them for diagnosis on failure. Never delete a
pre-existing item to make this test green. Process reopen does not prove physical
lock/logout/reboot; keep those native gates blocked and name their owner.
Physical matrix scaffolding and the Keychain Data Protection / isolation runbook
are in [docs/test-plans/sp03-physical-lifecycle.md](../../../docs/test-plans/sp03-physical-lifecycle.md).
`python3 -B scripts/sp03_evidence.py` validates operator evidence fields; it does
not establish physical PASS. Isolation
from a second independently signed app is `check-sp03-lifecycle.py isolation` on
Kristian’s Mac; missing-entitlement is not that test. Profile renewal is owner
action via Al before 2026-09-22 — record `expires_utc_after_renewal`; do not
automate the Apple Developer portal.

When preserving a baseline key, the separately provisioned isolation app can
run `keychain-cross-read`: it attempts only default/named foreign-group reads,
requires exact `-25300` / `-34018` denials, and never updates/deletes an item.
First prove that app can read its own fixture key. This read-only result does
not satisfy the full matrix row's update/delete requirements. Keep raw samples
and operator timestamps for physical rows; the hold summary's final sample
alone does not establish locked-state denial.

Report the commit, platform/toolchain, commands and exit codes, fixture assertions, and unresolved native gates to the owning Fleet issue. Store useful new findings under `docs/reflections/`. [BRA-31](https://linear.app/brainf/issue/BRA-31/holding-agent-feedback-simulator-post-m10-basics) tracks a later simulator; documentation and green synthetic probes alone do not promote it to Working or pass SP-01/02/03.
