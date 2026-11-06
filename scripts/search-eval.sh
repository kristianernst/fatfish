#!/bin/sh
# FAT-5: run the search-quality eval (report only). Exit non-zero only if the
# harness itself breaks; scores never fail the build.
# Usage: sh scripts/search-eval.sh
set -eu
cd "$(dirname "$0")/.."
cargo run --locked --quiet --bin search-eval
