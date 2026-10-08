# Contributing (fatfish)

## Naming
Project name is **fatfish** (lowercase).

## Workflow
Follow [`AGENTS.md`](AGENTS.md) for branching, PRs, review, and merge (Graphite `gt`; GitHub tools only when Graphite is unavailable). Board work on Linear **Fatfish Fleet** (Stage via labels only). George merges small / ordinary PRs; Kristian merges large / critical-path.

## Local checks on Linux (Debian box)
`sh scripts/check.sh` is the local gate. Verified on Debian 13 (trixie):

- Rust 1.91.1 via rustup (pinned in `rust-toolchain.toml`). Put `~/.cargo/bin` before `/usr/bin` in `PATH`: Debian's `/usr/bin/cargo` is 1.85.1 and refuses this crate (`rust-version = "1.91"`).
- `sudo apt-get update`, then `sudo apt-get install gcc make curl perl pkg-config libssl-dev zlib1g-dev libzstd-dev python3 ripgrep`. The SQLCipher test build fetches with `curl`, checks with `shasum` (from `perl`), compiles with `cc` (`gcc`, also Rust's linker), runs `make`, links the static `libcrypto.a` from `libssl-dev`, and adds its `-lz -lzstd` via `pkg-config`. `check.sh` also runs `python3`, and first runs `scripts/no-network.sh`, which needs `rg` (`ripgrep`).
- Check the real exit code (a plain `| tee` hides it):
  `bash -o pipefail -c 'export PATH="$HOME/.cargo/bin:$PATH"; sh scripts/check.sh 2>&1 | tee /tmp/fatfish-check.log'; echo EXIT:$?`

## Supply-chain check

`sh scripts/supply-chain.sh` runs `cargo deny` against `deny.toml` (and `cargo audit` when installed). It is **not** part of `check.sh`: it needs network (RustSec DB) and tools that check.sh does not. Gates run it on any PR that touches `Cargo.lock`.

Install with `cargo install --locked cargo-deny@0.20.2 cargo-audit@0.22.2`, or install into another root and point `FATFISH_CARGO_TOOLS` at its `bin/` (e.g. on the Debian box: `FATFISH_CARGO_TOOLS=/workspace/lars-cargo-tools/bin sh scripts/supply-chain.sh`). The script has no built-in tools directory; a relative `FATFISH_CARGO_TOOLS` is taken from the directory you run it in. It looks up `cargo-deny` / `cargo-audit` in `$FATFISH_CARGO_TOOLS`, then `~/.cargo/bin`, then `PATH`, prints the path and version of each binary it runs, and keeps rustup's `cargo` from `~/.cargo/bin`. A missing `cargo-audit` is a `WARNING:` on stderr, not a failure. `sh scripts/test-supply-chain.sh` checks that lookup offline with fake tools.

No network (BRA-220): your journal stays on this machine, encrypted with your key; fatfish itself never sends anything over the network. `deny.toml` bans HTTP, TLS, async-socket, DNS, WebSocket, SSH and libgit2 crates (normal, dev and build dependencies) and jsonschema's `resolve-http` / `resolve-async` / `tls-*` features. `openssl-sys` / `openssl-src` stay allowed: they are SQLCipher's crypto, not TLS (BRA-211). `check.sh` runs `scripts/no-network.sh` first, and `supply-chain.sh` runs it before cargo-deny (offline, needs `rg`; also runnable alone): it fails on `std::net`, `tokio::net`, `TcpStream`, `TcpListener`, `UdpSocket`, `ToSocketAddrs`, `libc::socket` / `connect` / `sendto` / `getaddrinfo` or `AF_INET(6)` in Rust sources (ignore files, hidden paths and rg config cannot hide a file), on any string literal whose first word is `curl`, `wget`, `nc`, `ssh` or `scp`, and on `include!` / `include_str!` / `include_bytes!` / `#[path]` unless each is a relative `"path"` literal naming an existing file inside the repo: `include!` and `#[path]` only a `"*.rs"` file (also scanned when under `target/` or `vendor/`), `include_str!` / `include_bytes!` only a file without those tool names. `include_str` / `include_bytes` anywhere not followed by `!` fails too (`use std::include_str as inc;`, a re-export, `m!(0, include_str)`), and so does a `use` or re-export of `include` (BRA-223, BRA-225, BRA-226). `path = ` right after `#[`, or after any comma when a string literal or a macro variable (`$p`) follows, is checked as `#[path]` without parsing strings or comments, so `format!("{path}", path = p)` passes but `path = "x"` (not `"*.rs"`) fails (BRA-227). The bare `include_str` / `include_bytes` and `use include` checks skip a comment-only line (a plain `//` first, no `"` or `*/` after it); a `///` or `//!` doc comment (doctests compile and run; `////` is plain) or any other comment naming them still fails (BRA-227). Every source `rg` uses `--text`, and a `.rs` file containing a NUL byte fails outright (BRA-230): without that, a NUL makes `rg` skip the file as binary. `path = ".."` after `!(` / `!{` / `![` (macro args) and `#[$ident = ..]` (dynamic path key) are checked as `#[path]` too (BRA-230). Accepted: a tool name split up or not stored as plain text (UTF-16, escaped) in an included file passes, and so does a `.rs` file or directory symlinked in from outside the tree (`rg` does not follow symlinks), or a bare `include` outside a `use` (a field or argument named `include`, or `m!(0, include)`) (BRA-226), or further-split macro path tokens (`#[$k $e "x"]`, `cfg_attr(.., $k = ..)`) that leave no `path =` literal for the guard to catch (accepted gap; do not chase with regex) (BRA-232). Only `src/owner_ui/html.rs` may use `std::net::TcpListener` (the owner UI spike server), only as a direct `bind(` call (no fn pointer), and only as exactly `bind(("127.0.0.1", port))` or `bind("127.0.0.1:port")`. `test-supply-chain.sh` covers the guard too.

## Coding
Follow `AGENTS.md`, `coding-philosophy`, and `agent-report-back`. Synthetic inputs and default-deny for M1 capture work. No real-work recording.

## Discoveries
Actionable finds → new Fatfish Fleet issue after collision check (`Holding` if filing only). Tradeoffs → `docs/reflections/`.
