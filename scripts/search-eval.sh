#!/bin/sh
# FAT-5: run the search-quality eval (report only). Exit non-zero only if the
# harness itself breaks; scores never fail the build.
# Dev example (not a product bin): cargo run --example search-eval.
# Default mode is lexical. Hybrid is opt-in:
#   ORT_DISABLE_TELEMETRY=1 \
#     FATFISH_EVAL_MODEL=/path/to/embeddinggemma-2 \
#     FATFISH_EVAL_RUNTIME=/path/to/libonnxruntime.so \
#     unshare -rn sh scripts/search-eval.sh --mode hybrid
# Usage: sh scripts/search-eval.sh [--mode lexical|hybrid]
set -eu
cd "$(dirname "$0")/.."
# Always set so any ORT init (hybrid) never phones home; harmless for lexical.
export ORT_DISABLE_TELEMETRY=1
# Drop a leading "--" so `sh scripts/search-eval.sh -- --mode hybrid` also works.
if [ "${1:-}" = "--" ]; then
  shift
fi
cargo run --locked --quiet --example search-eval -- "$@"
