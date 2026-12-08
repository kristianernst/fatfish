#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
# No-network source guard: offline and fast, so it runs first.
# Fail closed without rg; never skip the guard.
if ! command -v rg >/dev/null 2>&1; then
  echo "no-network: ripgrep (rg) is required: brew install ripgrep / apt install ripgrep" >&2
  exit 2
fi
sh scripts/no-network.sh
# Repo hygiene, markdown link/path integrity, and Swift zero-network/Keychain guard.
sh scripts/check-docs-and-hygiene.sh
sh scripts/test-hygiene.sh
# openssl-src must stay on OpenSSL 3.5 LTS (300.5.x). Offline lock check.
sh scripts/check-openssl-lts.sh
# install.sh / smoke.sh: parse + fake-toolchain cases, no build.
sh scripts/test-install.sh
# Supply-chain and no-network guard self-test (offline, fake cargo tools).
sh scripts/test-supply-chain.sh
sh scripts/test-repro-release.sh
sh scripts/test-search-eval.sh
deps_dir="${CARGO_TARGET_DIR:-target}/debug/deps"
if [ -d "$deps_dir" ] && [ "$(ls -f "$deps_dir" 2>/dev/null | wc -l)" -gt 20000 ]; then
  echo "check: warning: $deps_dir has more than 20,000 entries; consider running 'cargo clean'" >&2
fi
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo clippy --locked --no-default-features --all-targets -- -D warnings
# Default-parallel. crash_child raises NOFILE and CLOEXECs inherited fds;
# do not serialize the suite to hide a child-exit flake.
cargo test --locked --workspace
# Golden ingest fixtures are pinned by hash. macOS without sha256sum has shasum.
if command -v sha256sum >/dev/null 2>&1; then
  (cd tests/fixtures/golden && sha256sum -c --quiet SHA256SUMS)
else
  (cd tests/fixtures/golden && shasum -a 256 -c --quiet SHA256SUMS)
fi
# Search-quality eval: prints recall/MRR; never fails on scores.
sh scripts/search-eval.sh
if [ "$(uname -s)" = Darwin ]; then
  sh scripts/build-app.sh
  if [ "${FATFISH_SKIP_APP_QA:-0}" = 1 ]; then
    echo "check: skipping app QA/snapshot harness (FATFISH_SKIP_APP_QA=1)"
  else
    (
      app_qa_tmp="$(mktemp -d)"
      trap 'rm -rf "$app_qa_tmp"' EXIT
      trap 'rm -rf "$app_qa_tmp"; exit 130' INT
      trap 'rm -rf "$app_qa_tmp"; exit 143' TERM
      target/native/fatfish.app/Contents/MacOS/fatfish --qa-dir "$app_qa_tmp/qa"
      target/native/fatfish.app/Contents/MacOS/fatfish --snapshot-dir "$app_qa_tmp/plates"
    )
  fi
  # Native Swift tests. FATFISH_TEST_BIN exercises the app transport against
  # the fatfish built here, using a throwaway journal.
  cargo build --locked --bin fatfish
  target_dir=${CARGO_TARGET_DIR:-$PWD/target}
  case "$target_dir" in
    /*) ;;
    *) target_dir="$PWD/$target_dir" ;;
  esac
  FATFISH_TEST_BIN="$target_dir/debug/fatfish" swift test --package-path native/FatfishApp
fi
# Linux unshare -rn CLI smoke (byte-identical + optional strace).
# Offline harness first; the real smoke builds fatfish and runs on Linux only.
sh scripts/test-unshare-smoke.sh
# Embedding model path no-network proof (verifies ONNX Runtime telemetry stays
# disabled). Runs when model and runtime are present; skips otherwise.
sh scripts/ort-no-network.sh
# Synthetic X11/Wayland AT-SPI walker proof. Opt-in only, never on by default.
if [ "${FATFISH_LINUX_PROOF:-}" = 1 ]; then
  sh scripts/linux-capture-proof.sh
fi
