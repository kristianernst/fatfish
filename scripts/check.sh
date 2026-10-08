#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
# No-network source guard (BRA-220): offline and cheap, so it runs first.
sh scripts/no-network.sh
sh scripts/build-sqlcipher-test.sh
export FATFISH_SQLCIPHER_TEST_MANIFEST="$(pwd)/target/sqlcipher-test/manifest.json"
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
# Default-parallel. crash_child raises NOFILE and CLOEXECs inherited fds
# (BRA-67); do not serialize the suite to hide a child-exit flake.
cargo test --locked
cargo run --locked -- fixtures
python3 -B scripts/sp03_evidence.py
python3 -B scripts/linux_fake_lane_reports.py --self-test
if [ "$(uname -s)" = Darwin ]; then
  sh scripts/build-probe.sh
fi
