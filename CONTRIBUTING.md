# Contributing (fatfish)

## Naming
Project name is **fatfish** (lowercase).

## Workflow
Follow [`AGENTS.md`](AGENTS.md) for branching, PRs, review, and merge (Graphite `gt`; GitHub tools only when Graphite is unavailable). Board work on Linear **Fatfish Fleet** (Stage via labels only). George merges small / ordinary PRs; Kristian merges large / critical-path.

## Local checks on Linux (Debian box)
`sh scripts/check.sh` is the local gate. Verified on Debian 13 (trixie):

- Rust 1.91.1 via rustup (pinned in `rust-toolchain.toml`). Put `~/.cargo/bin` before `/usr/bin` in `PATH`: Debian's `/usr/bin/cargo` is 1.85.1 and refuses this crate (`rust-version = "1.91"`).
- `sudo apt-get update`, then `sudo apt-get install gcc make curl perl pkg-config libssl-dev zlib1g-dev libzstd-dev python3`. The SQLCipher test build fetches with `curl`, checks with `shasum` (from `perl`), compiles with `cc` (`gcc`, also Rust's linker), runs `make`, links the static `libcrypto.a` from `libssl-dev`, and adds its `-lz -lzstd` via `pkg-config`. `check.sh` also runs `python3`.
- Check the real exit code (a plain `| tee` hides it):
  `bash -o pipefail -c 'export PATH="$HOME/.cargo/bin:$PATH"; sh scripts/check.sh 2>&1 | tee /tmp/fatfish-check.log'; echo EXIT:$?`

## Supply-chain check (optional)

`sh scripts/supply-chain.sh` runs `cargo deny` against `deny.toml` (and `cargo audit` when installed). It is **not** part of `check.sh`: it needs network (RustSec DB) and tools that check.sh does not. Install with `cargo install --locked cargo-deny@0.20.2 cargo-audit@0.22.2`, or set `FATFISH_CARGO_TOOLS` to a directory that contains them (e.g. `/workspace/lars-cargo-tools/bin`).

## Coding
Follow `AGENTS.md`, `coding-philosophy`, and `agent-report-back`. Synthetic inputs and default-deny for M1 capture work. No real-work recording.

## Discoveries
Actionable finds → new Fatfish Fleet issue after collision check (`Holding` if filing only). Tradeoffs → `docs/reflections/`.
