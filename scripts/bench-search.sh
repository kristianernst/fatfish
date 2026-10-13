#!/bin/sh
# Synthetic search and context latency.
# Seeds 20000 notes into a temp journal with a fixed seed, warms up, then
# times search and context for sqlite, alpha and sqlit. Prints p50/p95.
# Release build. No network. Never reads FATFISH_HOME or a real journal.
# Usage: sh scripts/bench-search.sh
set -eu
cd "$(dirname "$0")/.."
unset FATFISH_HOME
export PATH="${HOME}/.cargo/bin:${PATH}"
exec cargo run --release --locked --quiet --bin bench-search
