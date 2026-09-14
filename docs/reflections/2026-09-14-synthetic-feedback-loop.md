# fatfish synthetic feedback is already runnable

- Date: 2026-09-14
- Session: Codex `01a0a18b-9636-7b60-b3f1-e78cf37ce449`, under `01a0a187-806f-7113-9108-0bcf002ddbf2`
- Related issue: [BRA-35](https://linear.app/brainf/issue/BRA-35/codex-orchestration-worker-defaults-feedback-loop-and-oracle-handoff), [BRA-31](https://linear.app/brainf/issue/BRA-31/holding-agent-feedback-simulator-post-m10-basics)
- Area: M1.0 worker feedback

## What we hit

Fresh worktree at `04dd6bacc7bb7ddcbb248e7f8cf3b11c974f5069`, verified on macOS 27.0 (26A428), arm64, Rust/Cargo 1.91.1, Swift 6.3.2. The named Rust toolchain and dependency cache already existed; this was a fresh local build, not a clean-machine dependency bootstrap. No network or permission escalation was needed.

| Command | Result |
| --- | --- |
| `sh scripts/check.sh` | Exit 0: rustfmt, Clippy, 8 tests, fixtures, release build, Swift build, ad-hoc signature verification. |
| `cargo run --locked -- fixtures` (inside the check script) | Exit 0: 13 session transitions, 8 geometry cases, stale A→B→A ticket rejected; capture false and native gates not established. |
| `shasum -a 256 -c SHA256SUMS.txt` | Exit 0: every listed file matched. |
| `cargo run --locked -- sqlcipher-inspect /fatfish/nonexistent/library.dylib` | Exit 2: `library_unavailable`, capture false. |
| `cargo run --locked -- sqlcipher-inspect /usr/lib/libsqlite3.dylib` | Exit 2: `sqlcipher_build_not_verified`; no encryption, eligible storage, or disk database. |
| `target/native/FatFishProbe.app/Contents/MacOS/FatFishProbe preflight` | Exit 0: screen/AX permissions and console/login booleans false, lock unverified, supported build false, no permission prompt. |
| `target/native/FatFishProbe.app/Contents/MacOS/FatFishProbe windows baseline` | Exit 2: `console_session_unavailable_no_appkit_or_capture`, capture false. |

No window content was acquired, Keychain item created, or disk database opened. The macOS rejection test also verified that system SQLite cannot create a fixture directory.

## Why it matters

Agents can build, exercise the actual Rust fixture runner, and see meaningful success and failure results now. The runbook's older stable-toolchain workaround is unnecessary on this machine today. Fixture inputs are compiled into the executable, so changes need a Cargo invocation rather than a stale binary. Preflight exit 0 and native build success do not establish permission, lock, capture, or encryption behavior.

## Options / tradeoffs

The existing CLI provides feedback without another wrapper or dependency. A UI shell or a second state simulator would duplicate this small probe surface. A later runner becomes useful when it can drive an implemented capture path with synthetic sources and inspect that path's real results.

## Recommended next step

Use the [synthetic-feedback skill](../../.agents/skills/synthetic-feedback/SKILL.md) for current workers. Keep BRA-31 Holding. When a real capture surface exists, scope the smallest runner around it: typed synthetic inputs, deterministic replay/reset, actual default-deny decisions and output inspection, bounded success/failure runs, and machine-readable evidence. Keep native-only gates explicit; screenshots become relevant only when there is a product UI or an authorized native fixture to observe.
