# M1.0 native feasibility probes — BRA-27

This is a synthetic experiment harness. **SP-01, SP-02 and SP-03 remain BLOCKED for real-work capture.** There is no recording command, policy enrollment, production journal, model, relay, sync or network client. The supported OS-build set is empty.

The specification is in `docs/archive/`, with contracts/examples/acceptance/assets at the repository root. Its default/modality/permission rules are unchanged. Later slices (M1.1 policy/runtime, M1.2 journal, M1.3 native-text) are in tree; this README is the M1.0 native probe runbook.

## Run the checks

```sh
cargo test --locked
cargo run --locked -- fixtures
sh scripts/check.sh
```

The local owner-ui HTTP inspector (`owner-ui serve`) is behind the cargo feature `owner-ui` (off by default), so default `fatfish-spikes` builds do not link `TcpListener` (BRA-224):

```sh
cargo run --locked --features owner-ui -- owner-ui serve /absolute/new/fixture-directory [port]
```

Rust 1.91.1 is pinned in [`rust-toolchain.toml`](../../rust-toolchain.toml) (with rustfmt and Clippy), which rustup selects automatically. The original M1.0 machine had that compiler only under the `stable` toolchain name; on such a machine use `RUSTUP_TOOLCHAIN=stable` after confirming `rustc +stable --version` is exactly 1.91.1. Dependencies are pinned by `Cargo.lock`. `CARGO_NET_OFFLINE=true` works with the already populated Cargo cache. `sh scripts/check.sh` requires `python3` (`scripts/linux_fake_lane_reports.py` and `scripts/space-golden-guard.py`); its tests use the statically linked SQLCipher in-process, with no separate SQLCipher test build (BRA-170).

`fixtures` reports 13 synthetic session transitions, eight geometry cases, and A→B→A rejection. Tests include a late worker released only after the block acknowledgment. These are ordering and geometry experiments, **not observations of OS lock or capture behavior**.

## Build and run the signed native probe

> **Retired (FAT-1, 2026-11-02).** The signed Swift probe (`FatFishProbe.app`: `native/Probe.swift`, `native/Owner.swift`, `scripts/build-probe.sh`), the Keychain isolation fixture, the Personal Team provisioning scripts and the SP-03 evidence checks are deleted. fatfish keys its journal from an owner-only `agents.key` file instead (see [docs/scope.md](../../docs/scope.md)). No released build ever keyed a journal from the Keychain; only this harness did. The sections below are the historical record; the code is at `git show 6cf37eb:native/Probe.swift` and siblings.

On an Apple Silicon Mac with Xcode and the Rust compiler:

```sh
sh scripts/build-probe.sh
# For consistent certificate-backed permission tests:
sh scripts/build-probe.sh 'Apple Development: YOUR IDENTITY'
probe=target/native/FatFishProbe.app/Contents/MacOS/FatFishProbe
"$probe" preflight
"$probe" watch-session 60
```

The default signature is ad-hoc, with hardened runtime. It proves only that the bundle can be built and its local signature verified. A certificate-backed identity, signing/access policy, and physical transition tests are still required. `FATFISH_SDK` can select an explicit SDK. This build used Xcode's macOS 26.5 SDK, an arm64 macOS 14.0 deployment target, and Swift 6.3.2 in Swift 5 language mode. See [build manifest](evidence/build-manifest.json).

The probe never requests OS permissions. For the manual permission matrix, enroll this exact signed bundle in System Settings yourself, then rerun the probes. Do not grant a terminal broader recording access as a workaround. Run from a terminal in the signed-in GUI session. `preflight` reads only permission/session booleans; no AX content, window list, titles or pixels. `watch-session` runs for 1–600 seconds, logs public notification codes and monotonic receipt times, and invalidates the synthetic generation on every transition, including wake/activation. It cannot establish that a missing event means unlocked.

## SP-02 synthetic windows

```sh
"$probe" windows baseline
"$probe" windows occlusion
"$probe" windows overlays
"$probe" windows menus
"$probe" windows multiple-monitors
"$probe" windows scaling
"$probe" windows aba
```

Every invocation is a bounded one-shot fixture. It creates its own borderless green source and, where needed, magenta occluder/overlay/menu or blue source B. ScreenCaptureKit selection requires both that retained NSWindow's ID and the probe PID. There is no argument accepting an external PID/window or display capture. Metadata enumeration is transient and foreign metadata is not emitted. Pixels stay in RAM; the Rust oracle accepts only an entirely green RGBA frame of the expected size. Output is dimensions, scale, enums and booleans. No PNG, screenshot, preview, thumbnail or pixel hash is saved. Automatic visuals and reviewed real-work capture remain unavailable.

`multiple-monitors` requires a second physical display. Run `scaling` once at each actual display scale; it does not simulate a hardware change. Mixed-display overlap, fractional pixel dimensions, missing identity, oversized images and unavailable callbacks are blocked. `aba` injects two source-generation changes after acquisition to test rejection; it does **not** establish detection of a real intervening source switch. Native A→B→A timing, child windows, cross-process occlusion and changing display geometry remain manual gates. See the [fixture matrix](window-fixtures.csv).

## SP-03 Keychain and SQLCipher

> **Retired (FAT-1).** Historical only; see the note above. The Keychain path was never wired into the `fatfish` CLI or app.

The current signed macOS journal flow, provisioning commands and remaining gates
are in [BRA-48's evidence/runbook](../../acceptance/sp03-macos-signed-harness.md).
Physical transitions, independently signed second-app isolation, and profile
renewal are [the BRA-60 runbook](../../docs/test-plans/sp03-physical-lifecycle.md)
and stay **NOT_RUN** until Kristian executes them. It supersedes the missing macOS pin/profile observations below. Explicit
`keychain-delete-fixture` is now available solely for synthetic cleanup; storage
startup never creates, replaces or deletes a key.

```sh
"$probe" keychain-read
# Explicit one-time creation of a synthetic-only item; never replaces an item:
"$probe" keychain-create
"$probe" watch-keychain 60
```

The candidate backend is the Data Protection Keychain, `WhenUnlockedThisDeviceOnly`, synchronization disabled, service `org.fatfish.m1.sp03.synthetic`, account `fixture-key-v1`. Reads forbid interaction through `LAContext`. No key is printed, passed through process arguments/environment, or written to a file. Creation uses Security framework randomness. Explicit `keychain-delete-fixture` exists for synthetic cleanup only; there is no replacement path or login-keychain fallback. Only use creation during the signed synthetic validation session; this run performed reads only.

The signed-app private access group (`3UB628Z9X5.org.fatfish.m1.probe`) and entitlements are validated for the development identity in the [BRA-48 signed harness](../../acceptance/sp03-macos-signed-harness.md); isolation from a second independently signed app is only partly evidenced: BRA-72 equivalent-policy disposable fixtures (partial), and BRA-60 reports signed d8ebd62 passed independent signed-app read isolation with the journal open (evidence outside the repo). The repo matrix row and update/delete isolation stay NOT_RUN (BRA-60 Holding). Do not treat the accessibility constant as a verified macOS screen-lock guarantee. Test keyboard/menu/idle lock, user switching, sleep/wake, logout/restart, and another signed app's inability to read the item. Record OSStatus with an external operator transition timestamp. Failed key retrieval leaves storage closed. The harness closes each SQLCipher connection before returning and retains no key across commands; holding a database across native session transitions is an M1.2 gate, not a completed test here.

```sh
cargo run --locked -- sqlcipher-linked
sh scripts/vendor-sqlcipher.sh --check
```

Linked SQLCipher (BRA-166 PR1a/1b, BRA-169): the amalgamation is vendored and
statically linked. See [`vendor/sqlcipher-4.19.0/PROVENANCE.md`](../../vendor/sqlcipher-4.19.0/PROVENANCE.md)
and [`build.rs`](../../build.rs). The dlopen loader, per-platform artifact pins and
`scripts/build-sqlcipher.sh` are gone; restore the old recipe with
`git show c252deb4:scripts/build-sqlcipher.sh`.

> **Historical (pre-BRA-169):** the two paragraphs below describe the dlopen pin gate
> (`sqlcipher-inspect <library>`, per-platform artifact hashes, and
> `scripts/build-sqlcipher.sh`). They are not current practice.

Inspection loads only the explicit local library and opens an in-memory connection, keyed with throwaway OS randomness so the codec reports its provider. It reports the artifact hash, cipher/SQLite version, SQLite source ID, compile options and the runtime crypto provider and version. Nothing reaches disk. A dylib in Apple's shared cache may have no standalone file/hash; it cannot pass the pin gate. The library is executable code and must come from the owner's trusted build, never captured content.

[The build pin](../../native/sqlcipher-build.json) now fixes the source: SQLCipher Community 4.19.0, its commit, its tarball hash, the embedded SQLite source ID, and the required compile options. Artifact hashes are per platform, and each artifact entry also pins the crypto provider name and version that must be observed at runtime. `linux/x86_64` is recorded from the BRA-42 run, with OpenSSL linked statically so the artifact hash covers the provider; `macos/aarch64` is recorded in the same pin (signed CommonCrypto artifact; see [BRA-48 harness](../../acceptance/sp03-macos-signed-harness.md)). A host that does not match that artifact stays blocked. `sh scripts/build-sqlcipher.sh` builds the pinned source with the platform crypto provider and prints the hash to record. A hash, provider, source, option or version mismatch stays blocked. See [the pin and its Linux evidence](sp-03-pin.md).

On a host with a recorded artifact, the platform-neutral round trip is:

```sh
cargo run --locked -- sqlcipher-exercise /absolute/new/fixture-directory
```

Its key is 32 bytes of OS randomness held in process memory only. That exercises the cipher, not the key lifecycle; the Keychain gate is unaffected.

Only after the pin gate passes, with the Keychain-backed key on macOS:

```sh
"$probe" storage-create "" /absolute/new/fixture-directory
"$probe" storage-reopen "" /absolute/existing/fixture-directory
```

> **Linked build:** the first argument is the old dlopen library path. Under the
> linked SQLCipher backend the C ABI keeps the parameter for the Swift harness but
> **refuses** a non-empty path with exit 64 (`LIBRARY_REFUSED` in `src/lib.rs`); pass `""`. Prefer
> `cargo run --locked -- sqlcipher-linked` and the vendor check / PROVENANCE /
> `build.rs` pointers above instead of building a standalone dylib.

The parent of the new directory must exist. Creation uses exclusive directory/file creation and restrictive modes; reopen never creates a missing file. This is one synthetic database with a fixed canary and FTS row, not the journal migration. The probe tests memory temp storage, secure-delete, FTS5, WAL, correct-key read, wrong-key and missing-key `SQLITE_NOTADB`, unchanged database hash on wrong-key failure, and correct-key reopen. It scans only its own DB/WAL/SHM/journal, for the synthetic marker and for SQLite's plaintext file header. It does not scan unrelated filesystem content. Full temp-file monitoring, signing changes, crash/reboot and physical lock remain unrun gates. Any failure leaves the existing fixture intact; it never resets or falls back to plaintext. Exit 2 means blocked; exit 0 for a fixture result never marks a release gate passed.

## Evidence and decisions

- [Findings and limitations](findings.md)
- [SP-03 pin and Linux encryption evidence](sp-03-pin.md)
- [OS and transition matrix](os-matrix.csv)
- [Public/undocumented API inventory](api-inventory.md)
- [Native window fixture matrix](window-fixtures.csv)
- [Collected content-free evidence](evidence/)
- [Implementation decision](../../decisions/ADR-M1.0-probe-boundary.md)

Before distribution Kristian must select a consistent signing identity and arrange the owner's physical macOS build plus a second tested build (BRA-60). The SQLCipher pin is recorded. No supported build can be declared from sandbox observations.
