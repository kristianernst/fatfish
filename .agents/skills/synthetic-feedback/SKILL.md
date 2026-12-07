---
name: synthetic-feedback
description: Run fatfish's synthetic Rust and Swift verification loop, including expected storage denials and checksum checks. Use when validating changes; this does not validate real-work capture.
---

# fatfish synthetic feedback

Run from the repository root. Keep `sh scripts/check.sh` exit 0 as the merge gate.

## Toolchain pin

Use the pin in `rust-toolchain.toml` (`1.91.1`, including `rustfmt` and `clippy`):

```sh
rustup toolchain install 1.91.1 --profile minimal --component rustfmt --component clippy
```

Use `--locked` throughout. Do not change dependency versions or `Cargo.lock` to make setup pass.

## Run the loop

```sh
git rev-parse HEAD
sh scripts/check.sh
shasum -a 256 -c SHA256SUMS.txt
```

Require exit 0 from both. `check.sh` runs the no-network guard, OpenSSL LTS check, install/supply-chain/repro/eval script tests, `cargo fmt`, `cargo clippy` (warnings denied), workspace tests, synthetic fixtures, `search-eval`, and on macOS the `fatfish.app` build + Swift test suite. Never regenerate `SHA256SUMS.txt` as a workaround for a checksum failure.

On Linux, exercise the owner/journal/policy surfaces with the fake adapter via `sh scripts/linux-fake-lane.sh`. Require `run_class=fake_acquisition`, `live_ax=false`, `capture_enabled=false`.

## Check expected storage denial

Run separately so the nonzero exit code is visible:

```sh
dir=$(mktemp -u "${TMPDIR:-/tmp}/fatfish-denial-XXXXXX")
cargo run --locked -- sqlcipher-exercise "$dir"
cargo run --locked -- sqlcipher-exercise "$dir"; rm -rf "$dir"
```

The first run must exit 0 with `wrong_key: SQLITE_NOTADB`, `missing_key: SQLITE_NOTADB`, and `database_unchanged_by_wrong_key: true`. The second run must exit 2 with `status: BLOCKED`, `reason: fixture_directory_must_be_new`, and `capture_enabled: false`.

## macOS app snapshots

`scripts/build-app.sh` requires Xcode and XcodeGen (`brew install xcodegen`). Running `fatfish.app/Contents/MacOS/fatfish --synthetic --snapshot-dir DIR` writes every UI surface as a 2x PNG over synthetic data and exits without reading any real journal or prompting for permissions.
