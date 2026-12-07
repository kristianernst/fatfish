#!/bin/sh
# Synthetic search and context latency, then the hybrid timings.
# Seeds 20000 notes into a temp journal with a fixed seed, warms up, then
# times search and context for sqlite, alpha and sqlit. Prints p50/p95.
# Release build. No network. Never reads FATFISH_HOME or a real journal.
# A query with no hits makes the bench exit 1, like search. This script
# still exits 0. Any other status is a real failure.
# The fake encoder always runs. The real model runs only when
# FATFISH_MODEL_DIR points at an installed model and the pinned runtime
# is available; otherwise that test returns without loading weights.
# Usage: sh scripts/bench-search.sh
set -eu
cd "$(dirname "$0")/.."
unset FATFISH_HOME
export PATH="${HOME}/.cargo/bin:${PATH}"
set +e
cargo run --release --locked --quiet --example bench-search
status=$?
set -e
if [ "$status" -ne 0 ] && [ "$status" -ne 1 ]; then
    exit "$status"
fi
cargo test --locked --lib journal::tests::hybrid::fake_search_timing -- --exact --nocapture
cargo test --locked --lib journal::tests::hybrid::real_model_smoke -- --exact --ignored --nocapture
