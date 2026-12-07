# Contributing to fatfish

Project name is **fatfish** (lowercase). Follow [`AGENTS.md`](AGENTS.md) and [`.agents/skills/coding-philosophy/SKILL.md`](.agents/skills/coding-philosophy/SKILL.md).

## Workflow

- Open one plain branch per change as a PR against `main`.
- Bring a branch up to date by merging `main` into it; never force-push or rebase a pushed branch.
- **Merge gate:** `sh scripts/check.sh` exiting `0` on the PR head. Never enable auto-merge.
- **Synthetic data only:** tests, fixtures, and proofs use synthetic inputs. Never record real work or personal data to verify a change.

## Prerequisites

- **Rust:** `1.91.1` via [rustup](https://rustup.rs) (pinned in `rust-toolchain.toml`, with `rustfmt` and `clippy`). Ensure `~/.cargo/bin` comes before `/usr/bin` in `PATH`.
- **Linux:** `gcc`, `make`, `perl`, `python3`, and `ripgrep` (`rg`). On Debian/Ubuntu:
  ```sh
  sudo apt-get update && sudo apt-get install -y build-essential perl python3 ripgrep
  ```
  `build.rs` compiles the vendored SQLCipher amalgamation statically with `cc`, and on Linux `openssl-sys` builds vendored OpenSSL 3.5 LTS with `perl` and `make`.
- **macOS:** Xcode Command Line Tools (`xcode-select --install`) and `ripgrep` (`brew install ripgrep`). Building `fatfish.app` also requires full Xcode and [XcodeGen](https://github.com/yonaskolb/XcodeGen) (`brew install xcodegen`).

## Running checks

```sh
sh scripts/check.sh
```

`check.sh` runs offline in order: the no-network source guard (`scripts/no-network.sh`), OpenSSL 3.5 LTS lock pin check, install/supply-chain/repro/eval script tests, `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, `cargo test --locked --workspace`, golden fixture checksums, lexical `scripts/search-eval.sh`, macOS app build + Swift tests (on Darwin), Linux `unshare -rn` smoke, and optional `scripts/ort-no-network.sh` when local embedding files are present.

Add `FATFISH_LINUX_PROOF=1` on Linux to include the synthetic X11/Wayland AT-SPI capture proof (`scripts/linux-capture-proof.sh`). See [`.agents/skills/synthetic-feedback/SKILL.md`](.agents/skills/synthetic-feedback/SKILL.md) for the full verification loop.

## Building from source & macOS app

```sh
sh scripts/install.sh                     # build and install CLI (+ fatfish-walker on Linux) to ~/.local/bin
sh scripts/build-app.sh                   # build target/native/fatfish.app (macOS 26+, Swift 6, zero WebKit)
```

To preserve macOS Accessibility permissions across local rebuilds without an Apple Developer account, create a self-signed Code Signing certificate named `fatfish` in Keychain Access; `build-app.sh` signs with it automatically when present and falls back to ad-hoc (`-`) otherwise.

Run `fatfish.app/Contents/MacOS/fatfish --synthetic --snapshot-dir DIR` to render every UI surface over synthetic data without touching any real journal.

## Supply-chain and no-network checks

`sh scripts/supply-chain.sh` runs `scripts/no-network.sh`, `scripts/check-openssl-lts.sh`, `cargo deny` against [`deny.toml`](deny.toml), and `cargo audit` (when installed). It is not part of `check.sh` because it fetches the RustSec advisory database over the network.

Install the tools with:

```sh
cargo install --locked cargo-deny@0.20.2 cargo-audit@0.22.2
```

Set `FATFISH_CARGO_TOOLS=/path/to/bin` to resolve `cargo-deny` and `cargo-audit` from an alternate directory before `~/.cargo/bin` and `PATH`.

`deny.toml` bans HTTP, TLS, async-socket, DNS, WebSocket, SSH, and `libgit2` crates across normal, dev, and build dependencies (`openssl-sys`/`openssl-src` stay allowed solely for Linux SQLCipher crypto, pinned to OpenSSL 3.5 LTS `~300.5`). `scripts/no-network.sh` bans IP/TCP/UDP/libc sockets and network shell tools across Rust sources and included files, allowing local Unix domain sockets only in `src/journal/embed_ipc.rs` and `src/onboard/ipc.rs`.

## Packaging & reproducible releases

`sh scripts/package.sh` builds a release tarball (`fatfish-linux-x86_64.tar.gz` or `fatfish-macos-arm64.tar.gz`), its `.sha256`, and `install-release.sh` into `dist/`.

To keep the Linux release compatible with glibc 2.30+ (Debian 11 / Ubuntu 20.04+), build inside Debian 11:

```sh
docker run --rm -v "$PWD":/src -v "$HOME/.cargo/registry":/usr/local/cargo/registry -w /src \
  -e CARGO_TARGET_DIR=/src/target/bullseye -e RUSTUP_TOOLCHAIN=1.91.1-x86_64-unknown-linux-gnu \
  rust:1.91.1-bullseye sh -c 'git config --global --add safe.directory /src; sh scripts/package.sh'
```

Both `scripts/package.sh` and `scripts/repro-release.sh` source `scripts/repro-release-flags.sh`, which pins:
- `SOURCE_DATE_EPOCH` to the `HEAD` committer timestamp (preventing OpenSSL `built on:` clock drift), and
- `RUSTFLAGS` `--remap-path-prefix` mappings for the checkout root (`/fatfish`), `CARGO_HOME` (`/cargo-home`), and `CARGO_TARGET_DIR` (`/target`).

Note: do not add checkout-specific `-ffile-prefix-map` flags to `CFLAGS` (OpenSSL embeds its compiler flags in `libcrypto`), and reuse one fixed absolute `CARGO_TARGET_DIR` when comparing Linux builds (`openssl-src` records `ENGINESDIR`/`MODULESDIR` from `--prefix`). Run `sh scripts/repro-release.sh` on Linux x86_64 to verify two clean checkouts produce identical SHA-256 hashes for `fatfish` and `fatfish-walker`.
