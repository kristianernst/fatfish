#!/bin/sh
# Hybrid search timings. The fake encoder always runs. The real model
# runs only when FATFISH_MODEL_DIR points at an installed model; otherwise
# that test returns without loading weights.
set -eu
cd "$(dirname "$0")/.."
export PATH="${HOME}/.cargo/bin:${PATH}"
cargo test --locked --lib journal::tests::hybrid::fake_search_timing -- --exact --nocapture
cargo test --locked --lib journal::tests::hybrid::real_model_smoke -- --exact --ignored --nocapture
