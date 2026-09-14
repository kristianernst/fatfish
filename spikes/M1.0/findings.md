# M1.0 findings — 2026-09-14

**No native release gate passed.** A runnable Rust CLI/static library and ad-hoc signed native app are implemented. All input content is synthetic; this run made no screen/AX content requests, created no Keychain item, and opened no disk database. The local changes have not been committed or published because the environment blocks those operations.

| Spike | What passed / was observed | What remains blocked | Required fallback |
|---|---|---|---|
| SP-01 | Synthetic generation/race tests; native permission/session preflight; app build/signature verification | Certificate-backed signing, accessible GUI session, all physical lock/switch/sleep/wake/remote paths and second OS build | Unattended real-work capture absent; every unverified build/state blocked |
| SP-02 | Synthetic geometry bounds, foreign-pixel oracle and A→B→A invalidation; native ScreenCaptureKit harness compiles | Screen permission/session unavailable; no physical fixture images acquired; occlusion/menu/display/source-transition behavior unverified | Automatic visuals unavailable; no reviewed real-work path with unproven provenance |
| SP-03 | In-memory system SQLite negative control rejected; missing library rejected before file creation; scoped Keychain read returns -25291 | No chosen SQLCipher artifact/hash/source pin; no signed Keychain create/lock/restart test; wrong-key/encrypted-file tests unrun | Storage remains closed; no plaintext fallback, journal reset or replacement key |

## SP-01 evidence and interpretation

`preflight` reports macOS 27.0 (26A428), Screen Recording false, Accessibility false, and console/login booleans false. These booleans are inaccessible/unverified session evidence, not a claim that the owner's desktop is actually locked or logged out. The signed executable is arm64, macOS 14.0 deployment target, ad-hoc/hardened runtime, with no team identifier. `security find-identity -v -p codesigning` reported zero valid identities in this context.

The public signal inventory includes session-active/resign, system sleep/wake and screen sleep/wake. None is promoted to an exhaustive lock detector. Undocumented candidates are inventoried and not used. Startup and every signal invalidate the Rust generation; no native code can enable product capture. The synthetic trace checks late callback rejection and explicit rearm across 13 transition labels. Those labels do not prove the OS emitted a corresponding event.

An initial watcher attempt aborted while initializing AppKit without a console session (exit 134). The harness was changed to check public console/login state first; it now exits 2 with a content-free blocked reason before initializing AppKit. This is a startup fix, not a native session transition pass.

For each row of [the OS matrix](os-matrix.csv), run the same certificate-signed bundle in a synthetic GUI session, record operator transition time and monotonic notification receipt/barrier/callback order, and retain counts of callbacks rejected after block. Also record transitions with **no** notification. Wake/activation may invalidate work but cannot itself restore a verified unlocked state. A complete, documented detection strategy and a second tested physical build are still needed.

## SP-02 evidence and interpretation

The harness uses the required window filter and single-frame API. Selection is restricted to a retained, visible, non-minimized fixture NSWindow matching both PID and window ID. Width/height, scale, screen intersection, frame stability and epoch are checked. Native buffers are evaluated in RAM and discarded. No desktop, full-display or rectangle capture API is implemented.

The portable fixtures demonstrate arithmetic and fail-closed validation only. The native window commands are blocked before any content read on this host. Therefore no claim can be made about occlusion isolation, overlay/menu exclusion, legibility, display scaling, or physical A→B→A detection. The current native solid-color oracle detects any unexpected pixel for this narrow fixture; it is not a general privacy or fidelity oracle. `aba` is explicitly a generation injection after acquisition, not proof that metadata rechecks eliminate intervening changes.

## SP-03 evidence and interpretation

**Superseded in part.** BRA-42 pinned the SQLCipher source and closed the cipher-level
checks on Linux. The Keychain, signing and physical-lock items below are unchanged. See
[the pin and its evidence](sp-03-pin.md).

The system dylib reports SQLite 3.54.0 and an empty `cipher_version`; its `TEMP_STORE=1`, `THREADSAFE=2` and lack of the required SQLCipher build options fail the gate. Apple's internal codec-related options do not establish a SQLCipher build. The probe inspects this library in memory, rejects it before reserving any directory/database, and tests that no fixture directory appears. The exact manifest is in [the evidence](evidence/sqlite-negative.jsonl).

The Keychain read was scoped to the probe's dedicated service/account and used the Data Protection backend. OSStatus -25291 is the observed result, with no key data. It cannot establish the behavior of a configured certificate-backed app. No create, update, delete, login-keychain lock, system lock, logout or restart was performed by the worker.

The compiled storage experiment supports a pinned library, 32-byte Keychain key, exclusive synthetic DB creation, correct/wrong-key reads, FTS5, WAL/canary checks and reopen. The gate prevented entering that path here. Treat it as compiled but unvalidated until the exact SQLCipher artifact is available. The null build pin is intentional and must not be replaced with a version-only bypass. No production journal or production key is involved.

## Validation scope

Rust formatting, Clippy with warnings denied, eight Rust tests, synthetic fixture execution, native compilation with Swift warnings denied, local code-signature verification and bounded command checks were performed. Evidence logs identify commands and exit status. No native capture fixture, physical transition, encryption success, full temp-file scan, runtime network monitoring, crash/restart/soak or release acceptance is inferred from these checks. Dependency/license metadata is recorded; a refreshed vulnerability advisory scan is blocked by network access.

## Publishing and owner decisions

The requested branch is `k1997ernst/bra-27-m1-section-21-native-feasibility-spikes`. It was **not created**: `git checkout -b` failed to create `.git/HEAD.lock` with `Operation not permitted`; `git status` confirms the unborn `main` branch remains. The configured origin uses `https://origin.cursor.com/kristian-ernst/fatfish.git`; DNS resolution failed. `gh auth status` reports an invalid token, and the GitHub connector returns 404 for the repository. Linear issue lookup is also unauthenticated. No PR URL exists.

Restore a writable Git session and authenticated repository access to create the branch, commit the handoff and implementation, push, and open the prepared PR against `main`. Check the remote base first: local `main` has no commits and `origin/main` is absent locally; remote state could not be verified. If the remote is truly empty, Kristian must establish the desired `main` base before a PR can target it. No commit or merge to `main` was attempted.

Native decisions needed: select the signing identity and exact Keychain access/entitlement policy; select/build and pin SQLCipher Community 4.19.0 with the required SQLite fix/options; select a second physical macOS build and arrange the transition/display fixtures. Keep all three release gates blocked until their evidence is reviewed.
