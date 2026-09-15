---
name: synthetic-feedback
description: Run fatfish's M1.0 synthetic Rust and native probe feedback loop, including expected denials and concrete evidence. Use when validating probe changes or a fresh worktree; this does not validate real-work capture.
---

# fatfish synthetic feedback

Run from the assigned worktree root. The current feedback surface is a Rust CLI and a macOS probe, with no product UI. Read the [runbook](../../../spikes/M1.0/README.md) for native experiments beyond this loop and [findings](../../../spikes/M1.0/findings.md) for unpassed release gates.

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

The check script runs formatting, Clippy with warnings denied, tests, fixtures, and, on macOS, an ad-hoc signed native build. Require exit 0 from both commands. A checksum failure needs investigation; do not regenerate the archive checksum manifest as a workaround.

For a short fixture iteration:

```sh
cargo run --locked -- fixtures
```

Inspect the JSON as well as the exit code. At the current baseline:

- All eight macOS Rust tests pass, including the late-worker race and rejection before disk-store creation.
- All 13 session entries discard late callbacks, block automatic resume, and reject the old ticket after explicit rearm.
- Eight geometry cases pass. Mixed scale, fractional pixels, oversized frames, and unknown scale produce `dimensions: null`; denial is the expected result.
- `a_b_a_old_ticket` is `rejected`, `capture_enabled` is false, and `native_gates` is `NOT_ESTABLISHED`.

Fixture JSON is embedded at compile time. Use Cargo after editing `tests/fixtures/`; an old binary does not reread those files. The [tests](../../../tests/probes.rs) and [fixture runner](../../../src/fixtures.rs) define the current oracle. Add or change a fixture only for the behavior under development.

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
decrypted-page deletion oracle. The production macOS artifact pin remains blocked;
never copy the test artifact hash into `native/sqlcipher-build.json` to unblock it.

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

Expect exit 2 with `console_session_unavailable_no_appkit_or_capture`. Record the blocker and stop native testing there. Do not grant recording/Accessibility permissions, broaden terminal access, create Keychain items, enable capture, or replace the incomplete SQLCipher pin to make this loop pass. Permissioned windows, physical transitions, signing/Keychain behavior, and encryption success need the separate runbook experiments and owner decisions.

The native build needs Xcode and a valid macOS SDK. `scripts/build-probe.sh` accepts `FATFISH_SDK`; its default Xcode SDK can differ from `xcrun --show-sdk-path`. Preserve the working default unless an actual SDK error requires another installed SDK. Other Unix hosts skip the native build and macOS SQLite test; report that reduced coverage. This run verified macOS arm64 only. The storage module uses Unix APIs; do not claim Windows support.

## Report the result

Report the commit, platform/toolchain, commands and exit codes, fixture assertions, and unresolved native gates to the owning Fleet issue. Store useful new findings under `docs/reflections/`. [BRA-31](https://linear.app/brainf/issue/BRA-31/holding-agent-feedback-simulator-post-m10-basics) tracks a later simulator; documentation and green synthetic probes alone do not promote it to Working or pass SP-01/02/03.
