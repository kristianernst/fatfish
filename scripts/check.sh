#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
sh scripts/build-sqlcipher-test.sh
export FATFISH_SQLCIPHER_TEST_MANIFEST="$(pwd)/target/sqlcipher-test/manifest.json"
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo run --locked -- fixtures
python3 -B scripts/sp03_evidence.py
if [ "$(uname -s)" = Darwin ]; then
  sh scripts/build-probe.sh
fi
