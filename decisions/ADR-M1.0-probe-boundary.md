# M1.0 probe boundary — 2026-09-14

> **Superseded in part (FAT-1, 2026-11-02).** The Swift harness, its Keychain path and the Rust FFI it linked are deleted. The journal is keyed from an owner-only key file ([docs/scope.md](../docs/scope.md#key-file-and-threat-model)).

> **Superseded by** the static SQLCipher 4.19.0 link and the raw-key format: [`native/sqlcipher-build.json`](../native/sqlcipher-build.json), [`build.rs`](../build.rs), [`vendor/sqlcipher-4.19.0/PROVENANCE.md`](../vendor/sqlcipher-4.19.0/PROVENANCE.md), and `raw_key` in [`src/storage/connection.rs`](../src/storage/connection.rs) (BRA-177). The notes below are the 2026-09-14 record.

Status: implemented experiment; all affected native release gates remain blocked.

The handoff recommends Rust core/adapters, objc2 bindings, rusqlite, and an in-process Swift shell. M1.0 needs narrow feasibility observations before production modules exist. This environment has a macOS SDK and Rust, but no valid signing certificate, accessible GUI session permissions, or SQLCipher artifact. Network installation and Git publication are unavailable.

The probe uses a Rust static library/CLI for synthetic race replay, geometry/pixel checks, runtime manifest checks and the SQLCipher experiment. A single Swift AppKit harness links Rust in-process and owns NSWorkspace, ScreenCaptureKit and Security objects. This temporary native boundary uses Apple's SDK directly; it does not add a backend process, product runtime, or Python dependency. SQLCipher is loaded through a small audited C ABI wrapper for library inspection; a pinned production rusqlite build remains an M1.2 decision.

Alternatives were adding unavailable objc2 ScreenCaptureKit/rusqlite packages before observation, or fabricating passes with portable mocks. The selected experiment can compile offline and separates synthetic checks from native findings. This does not replace the planned production Rust adapters or encryption integration. No new product default, modality, permission rule, contract, or observation schema is introduced.

Only integer values and synchronously borrowed buffers cross the C ABI. Swift owns native objects on the main thread; Rust never retains their pointers. Raw RGBA is checked in memory, wiped where owned, and discarded. Security/CGImage/Swift copy-on-write buffers may have additional OS/runtime copies; no universal memory-erasure claim is made. SQLCipher function pointers are tied to the live library, statements finalize before connection close, and no connection crosses threads. FFI preconditions are documented at each unsafe use. Rust uses abort-on-panic for release, preventing unwinding into Swift.

The SQLCipher pin begins deliberately incomplete. Disk tests require the exact hash/source/options/version and an existing synthetic key; absence or mismatch cannot create or reset a store. Product capture is structurally absent. Native notifications can only revoke a synthetic generation, never grant a real source or resume recording.

Migration: use the findings to select verified session signals and pinned native dependencies in M1.1/M1.2. Reimplement through the planned Rust bindings when useful, preserving the fixture oracle and native evidence matrix. Keep unverified OS builds, automatic visuals and storage blocked. Tests affected: SP-01/02/03; no SEC/FID/REL release gate is claimed complete.
