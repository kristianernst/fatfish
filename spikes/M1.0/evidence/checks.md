# Check results — 2026-09-14

> **Superseded.** This is the dated 2026-09-14 record and is kept unchanged below. The current gate is `sh scripts/check.sh` with the toolchain from `rust-toolchain.toml`. `.github/workflows/ci.yml` is a partial mirror and triggers on every PR, pushes to main, and workflow_dispatch but fails on billing (GitHub Actions). Signed Keychain/journal results are in the [BRA-48 signed harness](../../../acceptance/sp03-macos-signed-harness.md); later probe commands such as `keychain-delete-fixture` postdate the API scan row.

All captured stdout is restricted to synthetic fixtures, runtime versions/options, permission/session booleans and probe error codes. No screenshots, AX text, window titles, URLs, Keychain values or user content are included.

| Command/check | Result | Evidence / scope |
|---|---|---|
| Initial `shasum -a 256 -c SHA256SUMS.txt` | PASS, 31 handoff entries | Original manifest preserved in `handoff-original.sha256`; README, three acceptance status rows and diagram links after archive relocation subsequently updated |
| `RUSTUP_TOOLCHAIN=stable cargo fmt --all -- --check` | PASS | Rust source format |
| `RUSTUP_TOOLCHAIN=stable cargo clippy --locked --offline --all-targets -- -D warnings` | PASS | All targets, including FFI safety-comment lint |
| `RUSTUP_TOOLCHAIN=stable cargo test --locked --offline` | PASS, 8 tests | Synthetic input only; ordinary platform SQLite negative control is in memory |
| `target/debug/fatfish-spikes fixtures` | Exit 0 | `synthetic-race-and-geometry.jsonl`; 13 session labels, 8 geometry cases, A→B→A |
| `RUSTUP_TOOLCHAIN=stable CARGO_NET_OFFLINE=true sh scripts/build-probe.sh` | Exit 0 | Native Swift warnings denied, local ad-hoc signature verified |
| `FatFishProbe preflight` | Exit 0, observations unverified | `preflight.jsonl`; zero permission prompts |
| `FatFishProbe watch-session 2` | Exit 2, BLOCKED | `session-watch.jsonl`; no accessible console session |
| `FatFishProbe windows baseline` | Exit 2, BLOCKED | `windows-baseline.jsonl`; no AppKit startup or pixels |
| `FatFishProbe keychain-read` | Exit 2, BLOCKED; OSStatus -25291 | `keychain-read.jsonl`; no key returned |
| `fatfish-spikes sqlcipher-inspect /usr/lib/libsqlite3.dylib` | Exit 2, BLOCKED | `sqlite-negative.jsonl`; missing SQLCipher/version/build options, no disk DB |
| `cargo metadata --locked --offline --format-version 1` | Exit 0 | `dependency-licenses.json`; metadata inventory, not legal approval |
| Dedicated secrets/advisory scanner | NOT RUN | `gitleaks` / `cargo-audit` unavailable; no network advisory refresh |
| Scoped private-key/token pattern scan | PASS, no matching files | Repository text files excluding build output and Git internals; limited pattern scan, not a dedicated scanner |
| Forbidden content/fallback API scan | PASS, no matches | No desktop/rectangle screenshot, permission-request, AX-content, Keychain delete or Keychain update calls in native/Rust code |
| GitHub Actions | NOT RUN | Draft workflow prepared; repository publication blocked |

The earlier unguarded AppKit watcher aborted with exit 134. The final harness checks console/login availability first; the final run above demonstrates the blocked startup path. No physical lock transition or native capture pass is recorded.

The null SQLCipher artifact pin is intentional. Wrong-key, encrypted canary/WAL and restart tests exist as runnable guarded code but were not entered. A native GUI fixture command completing in future will still not grant real-work capture or certify an entire OS build.
