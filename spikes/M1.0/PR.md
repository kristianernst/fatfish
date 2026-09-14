BRA-27: add handoff and M1.0 native feasibility probes

The M1 handoff requires native session, window-isolation and encryption evidence before recording real work. This change adds the handoff package plus a Rust probe CLI/static library and a thin in-process macOS harness for SP-01/02/03. It contains no real-work recording command, production journal, model, sync or autonomous action.

SP-01 has public-signal inventory, an OS/transition matrix, content-free permission/session preflight, and synthetic late-callback/race traces. SP-02 has selected synthetic NSWindow capture through ScreenCaptureKit, in-memory pixel validation, occlusion/overlay/menu/display/scale fixtures and explicit source-generation invalidation. SP-03 has a scoped Data Protection Keychain probe and an artifact-pinned SQLCipher inspection/storage experiment that rejects unavailable keys, ordinary SQLite and unverified builds before opening a disk database. No reset or plaintext fallback exists.

All three native release gates remain **BLOCKED**. On macOS 27.0 build 26A428, the ad-hoc signed arm64 bundle builds and verifies, but there is no valid signing identity, accessible GUI session/Screen Recording permission, or installed/pinned SQLCipher artifact. Keychain read returned -25291. Physical transition, native pixel, encrypted wrong-key and restart tests were not run. Synthetic fixture passes are not native release evidence.

Validation: Rust format and strict Clippy checks; eight Rust tests; 13 synthetic transition labels, eight geometry cases, pixel contamination checks and A→B→A invalidation; Swift build with warnings denied; local signature verification; negative SQLite startup/no-file-creation checks. The GitHub workflow runs synthetic checks and an ad-hoc build only; its hosted run is pending publication. Native libraries, dependency licenses, command results and limitations are in `spikes/M1.0/evidence/`.

Run `cargo test --locked`, `cargo run --locked -- fixtures`, and `sh scripts/check.sh`. Build with `sh scripts/build-probe.sh 'Apple Development: YOUR IDENTITY'`, then run `target/native/FatFishProbe.app/Contents/MacOS/FatFishProbe preflight`. Full bounded commands and the physical test protocol are in `spikes/M1.0/README.md`.

Owner decisions: consistent signing identity and Keychain access policy, reviewed SQLCipher artifact pin, second physical macOS build and native transition/display fixtures. Default-deny product rules and all observation contracts remain unchanged. Kristian owns the merge; this PR must not be merged automatically.
