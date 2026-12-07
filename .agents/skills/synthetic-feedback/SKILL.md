---
name: synthetic-feedback
description: Run fatfish's synthetic Rust, CLI smoke, and macOS Swift verification loop. Use when validating changes; this does not validate real-work capture.
---

# fatfish synthetic feedback

Run from the repository root. Keep `sh scripts/check.sh` exiting `0` as the merge gate.

## Toolchain pin

Use the pin in `rust-toolchain.toml` (`1.91.1`, with `rustfmt` and `clippy`):

```sh
rustup toolchain install 1.91.1 --profile minimal --component rustfmt --component clippy
```

Use `--locked` throughout. Do not change dependency versions or `Cargo.lock` to make setup pass.

## Run the gate

```sh
git rev-parse HEAD
sh scripts/check.sh
```

`check.sh` runs the no-network source guard, OpenSSL 3.5 LTS pin check, install/supply-chain/repro/eval script tests, `cargo fmt`, `cargo clippy` (warnings denied), workspace tests, golden ingest fixture checksums (`tests/fixtures/golden/SHA256SUMS`), lexical `search-eval`, the macOS app build + Swift test suite (on Darwin), Linux `unshare -rn` smoke, and `scripts/ort-no-network.sh` (when model + runtime files are present).

On Linux, add `FATFISH_LINUX_PROOF=1 sh scripts/check.sh` to run the synthetic X11/Wayland AT-SPI capture proof in a private `Xvfb` + `unshare -rn` namespace.

## CLI smoke in a throwaway home

Exercise the full CLI lifecycle (`init`, `source enable notes`, `ingest`, `recent`, `search`, `status`, `context`, `forget --dry-run`, `forget`) without touching your real home directory:

```sh
cargo build --locked --bin fatfish
sh scripts/smoke.sh target/debug/fatfish
```

`smoke.sh` isolates `HOME`, `FATFISH_HOME`, and `XDG_RUNTIME_DIR` inside a temporary directory and asserts that your real `~/.config/fatfish` and `~/.local/share/fatfish` directories are untouched.

## macOS app snapshots

`scripts/build-app.sh` requires Xcode and XcodeGen (`brew install xcodegen`). Running:

```sh
sh scripts/build-app.sh
target/native/fatfish.app/Contents/MacOS/fatfish --synthetic --snapshot-dir /tmp/fatfish-snapshots
```

writes every UI surface as a 2x PNG over synthetic data and exits cleanly without reading any real journal or prompting for permissions.
