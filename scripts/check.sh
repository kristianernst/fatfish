#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
# No-network source guard (BRA-220): offline and cheap, so it runs first.
# Fail closed without rg; never skip the guard.
if ! command -v rg >/dev/null 2>&1; then
  echo "no-network: ripgrep (rg) is required: brew install ripgrep / apt install ripgrep" >&2
  exit 2
fi
sh scripts/no-network.sh
# BRA-211: openssl-src must stay on OpenSSL 3.5 LTS (300.5.x). Offline lock check.
sh scripts/check-openssl-lts.sh
# install.sh / smoke.sh: parse + fake-toolchain cases, no build (BRA-235).
sh scripts/test-install.sh
# The guard's own self-test (offline, fake cargo tools, a few seconds), so it
# cannot silently rot when the allowlisted file moves (BRA-224).
sh scripts/test-supply-chain.sh
sh scripts/test-repro-release.sh
sh scripts/test-search-eval.sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
# owner-ui serve is feature-gated (BRA-224); keep clippy clean with it on too.
cargo clippy --locked --all-targets --features owner-ui -- -D warnings
# Default-parallel. crash_child raises NOFILE and CLOEXECs inherited fds
# (BRA-67); do not serialize the suite to hide a child-exit flake.
cargo test --locked --workspace
cargo run --locked -- fixtures
python3 -B scripts/linux_fake_lane_reports.py --self-test
# The BRA-188 goldens are pinned by hash (BRA-272). macOS without sha256sum has shasum.
if command -v sha256sum >/dev/null 2>&1; then
  (cd tests/fixtures/bra188 && sha256sum -c --quiet SHA256SUMS)
else
  (cd tests/fixtures/bra188 && shasum -a 256 -c --quiet SHA256SUMS)
fi
# ui/space fixture copies and inlined context goldens must match tests/fixtures (BRA-268).
python3 -B scripts/space-golden-guard.py
# FAT-5 search-quality eval: prints recall/MRR; never fails on scores.
sh scripts/search-eval.sh
if [ "$(uname -s)" = Darwin ]; then
  sh scripts/build-app.sh
  # FAT-32: the app's Swift tests. FATFISH_TEST_BIN adds the app's transport against the fatfish
  # built here, in a journal the test makes and throws away.
  cargo build --locked --bin fatfish
  target_dir=${CARGO_TARGET_DIR:-$PWD/target}
  case "$target_dir" in
    /*) ;;
    *) target_dir="$PWD/$target_dir" ;;
  esac
  FATFISH_TEST_BIN="$target_dir/debug/fatfish" swift test --package-path native/FatfishApp
fi
# BRA-220(c): Linux unshare -rn CLI smoke (byte-identical + optional strace).
# Offline harness first; the real smoke builds fatfish and runs on Linux only.
sh scripts/test-unshare-smoke.sh
# FAT-5: the embedding model path makes no network call (ONNX Runtime has
# its own telemetry). Runs whenever the model and runtime are present
# (FATFISH_MODEL_DIR, FATFISH_ORT_LIB); skips with a message otherwise.
sh scripts/ort-no-network.sh
# BRA-280: synthetic X11 AT-SPI walker. Opt-in only, never on by default.
if [ "${FATFISH_LINUX_PROOF:-}" = 1 ]; then
  sh scripts/linux-capture-proof.sh
fi
