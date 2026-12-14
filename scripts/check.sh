#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

check_t0="$(date +%s)"
check_tmp="$(mktemp -d)"
lane_pids=""

cleanup_check() {
  for p in $lane_pids; do
    kill "$p" 2>/dev/null || true
  done
  rm -rf "$check_tmp"
}
trap cleanup_check EXIT
trap 'cleanup_check; exit 130' INT
trap 'cleanup_check; exit 143' TERM

run_stage() {
  stage_name="$1"
  shift
  stage_t0="$(date +%s)"
  if "$@"; then
    stage_dt="$(($(date +%s) - stage_t0))"
    printf 'check: [%s] ok (%ss)\n' "$stage_name" "$stage_dt"
  else
    stage_ec=$?
    stage_dt="$(($(date +%s) - stage_t0))"
    printf 'check: [%s] FAIL (exit %s, %ss)\n' "$stage_name" "$stage_ec" "$stage_dt" >&2
    return "$stage_ec"
  fi
}

check_golden_sums() {
  # Golden ingest fixtures are pinned by hash. macOS without sha256sum has shasum.
  if command -v sha256sum >/dev/null 2>&1; then
    (cd tests/fixtures/golden && sha256sum -c --quiet SHA256SUMS)
  else
    (cd tests/fixtures/golden && shasum -a 256 -c --quiet SHA256SUMS)
  fi
}

run_app_qa() {
  (
    app_qa_tmp="$(mktemp -d)"
    trap 'rm -rf "$app_qa_tmp"' EXIT
    trap 'rm -rf "$app_qa_tmp"; exit 130' INT
    trap 'rm -rf "$app_qa_tmp"; exit 143' TERM
    target/native/fatfish.app/Contents/MacOS/fatfish --qa-dir "$app_qa_tmp/qa" &&
      target/native/fatfish.app/Contents/MacOS/fatfish --snapshot-dir "$app_qa_tmp/plates"
  )
}

run_offline_script_tests() {
  run_stage "test-hygiene" sh scripts/test-hygiene.sh
  run_stage "test-install" sh scripts/test-install.sh
  run_stage "test-supply-chain" sh scripts/test-supply-chain.sh
  run_stage "test-repro-release" sh scripts/test-repro-release.sh
}

run_swift_app_lane() {
  run_stage "build-app" sh scripts/build-app.sh
  if [ "${FATFISH_SKIP_APP_QA:-0}" = 1 ]; then
    echo "check: skipping app QA/snapshot harness (FATFISH_SKIP_APP_QA=1)"
  else
    run_stage "app-qa" run_app_qa
  fi
}

# No-network source guard: offline and fast, so it runs first.
# Fail closed without rg; never skip the guard.
if ! command -v rg >/dev/null 2>&1; then
  echo "no-network: ripgrep (rg) is required: brew install ripgrep / apt install ripgrep" >&2
  exit 2
fi
run_stage "no-network" sh scripts/no-network.sh
# Repo hygiene, markdown link/path integrity, version sync, and Swift zero-network/Keychain guard.
run_stage "hygiene" sh scripts/check-docs-and-hygiene.sh
# openssl-src must stay on OpenSSL 3.5 LTS (300.5.x). Offline lock check.
run_stage "openssl-lts" sh scripts/check-openssl-lts.sh
run_stage "fmt" cargo fmt --all -- --check
run_stage "golden-sha256" check_golden_sums

deps_dir="${CARGO_TARGET_DIR:-target}/debug/deps"
if [ -d "$deps_dir" ] && [ "$(ls -f "$deps_dir" 2>/dev/null | wc -l)" -gt 20000 ]; then
  echo "check: warning: $deps_dir has more than 20,000 entries; consider running 'cargo clean'" >&2
fi

if [ "$(uname -s)" = Darwin ]; then
  target_dir="${CARGO_TARGET_DIR:-$PWD/target}"
  case "$target_dir" in
    /*) ;;
    *) target_dir="$PWD/$target_dir" ;;
  esac

  # Independent lanes run in parallel on macOS without sharing Cargo's target/debug
  # or SwiftPM's .build directory:
  # - scripts lane: offline self-tests using mktemp dirs only
  # - swift-app lane: build-app.sh (target/native/) + QA/snapshots
  # - swift-test lane: compile tests in parallel, run after the build lanes
  # - rust lane (foreground): owns all Cargo commands sequentially
  (
    trap - EXIT INT TERM
    run_offline_script_tests
    run_stage "test-unshare-smoke" sh scripts/test-unshare-smoke.sh
  ) >"$check_tmp/scripts.log" 2>&1 &
  scripts_pid=$!
  lane_pids="$lane_pids $scripts_pid"

  (
    trap - EXIT INT TERM
    run_swift_app_lane
  ) >"$check_tmp/swift-app.log" 2>&1 &
  swift_app_pid=$!
  lane_pids="$lane_pids $swift_app_pid"

  rust_ec=0
  swift_test_pid=""
  if run_stage "cargo-build-bin" cargo build --locked --bin fatfish; then
    # Snapshot the compiled binary into an immutable 0700 directory so swift test
    # never races with subsequent cargo clippy/test invocations.
    mkdir -p "$check_tmp/bin"
    chmod 0700 "$check_tmp/bin"
    cp "$target_dir/debug/fatfish" "$check_tmp/bin/fatfish"
    chmod 0755 "$check_tmp/bin/fatfish"
    (
      trap - EXIT INT TERM
      run_stage "swift-build-tests" swift build --package-path native/FatfishApp --build-tests
    ) >"$check_tmp/swift-test.log" 2>&1 &
    swift_test_pid=$!
    lane_pids="$lane_pids $swift_test_pid"
  else
    rust_ec=$?
  fi

  if [ "$rust_ec" -eq 0 ]; then
    run_stage "clippy-workspace" cargo clippy --locked --workspace --all-targets -- -D warnings || rust_ec=$?
  fi
  if [ "$rust_ec" -eq 0 ]; then
    run_stage "clippy-no-default" cargo clippy --locked --no-default-features --all-targets -- -D warnings || rust_ec=$?
  fi
  if [ "$rust_ec" -eq 0 ]; then
    # Default-parallel. crash_child raises NOFILE and CLOEXECs inherited fds;
    # do not serialize the suite to hide a child-exit flake.
    run_stage "cargo-test" cargo test --locked --workspace || rust_ec=$?
  fi
  if [ "$rust_ec" -eq 0 ]; then
    run_stage "test-search-eval" sh scripts/test-search-eval.sh || rust_ec=$?
  fi
  if [ "$rust_ec" -eq 0 ]; then
    # Search-quality eval: prints recall/MRR; never fails on scores.
    run_stage "search-eval" sh scripts/search-eval.sh || rust_ec=$?
  fi

  scripts_ec=0
  wait "$scripts_pid" || scripts_ec=$?
  swift_app_ec=0
  wait "$swift_app_pid" || swift_app_ec=$?
  swift_test_ec=0
  if [ -n "$swift_test_pid" ]; then
    wait "$swift_test_pid" || swift_test_ec=$?
  fi
  lane_pids=""

  # Vision latency is measured against the production timeout. Running that
  # measurement during Xcode and Rust builds measures compiler contention.
  # Keep the entire test suite and its normal in-suite parallelism intact.
  if [ -n "$swift_test_pid" ] && [ "$swift_test_ec" -eq 0 ]; then
    run_stage "swift-test" env FATFISH_TEST_BIN="$check_tmp/bin/fatfish" \
      swift test --package-path native/FatfishApp >>"$check_tmp/swift-test.log" 2>&1 || swift_test_ec=$?
  fi

  printf '\n--- lane: scripts (exit %s) ---\n' "$scripts_ec"
  cat "$check_tmp/scripts.log"
  printf '\n--- lane: swift-app (exit %s) ---\n' "$swift_app_ec"
  cat "$check_tmp/swift-app.log"
  if [ -n "$swift_test_pid" ]; then
    printf '\n--- lane: swift-test (exit %s) ---\n' "$swift_test_ec"
    cat "$check_tmp/swift-test.log"
  fi

  first_fail=0
  for ec in "$rust_ec" "$scripts_ec" "$swift_app_ec" "$swift_test_ec"; do
    if [ "$ec" -ne 0 ] && [ "$first_fail" -eq 0 ]; then
      first_fail=$ec
    fi
  done
  if [ "$first_fail" -ne 0 ]; then
    total_dt="$(($(date +%s) - check_t0))"
    printf 'check: FAILED (rust=%s scripts=%s swift-app=%s swift-test=%s, total %ss)\n' \
      "$rust_ec" "$scripts_ec" "$swift_app_ec" "$swift_test_ec" "$total_dt" >&2
    exit "$first_fail"
  fi
else
  run_offline_script_tests
  run_stage "test-search-eval" sh scripts/test-search-eval.sh
  run_stage "clippy-workspace" cargo clippy --locked --workspace --all-targets -- -D warnings
  run_stage "clippy-no-default" cargo clippy --locked --no-default-features --all-targets -- -D warnings
  # Default-parallel. crash_child raises NOFILE and CLOEXECs inherited fds;
  # do not serialize the suite to hide a child-exit flake.
  run_stage "cargo-test" cargo test --locked --workspace
  # Search-quality eval: prints recall/MRR; never fails on scores.
  run_stage "search-eval" sh scripts/search-eval.sh
  # Linux unshare -rn CLI smoke (byte-identical + optional strace).
  run_stage "test-unshare-smoke" sh scripts/test-unshare-smoke.sh
fi

# Embedding model path no-network proof (verifies ONNX Runtime telemetry stays
# disabled). Runs when model and runtime are present; skips otherwise.
run_stage "ort-no-network" sh scripts/ort-no-network.sh
# Synthetic X11/Wayland AT-SPI walker proof. Opt-in only, never on by default.
if [ "${FATFISH_LINUX_PROOF:-}" = 1 ]; then
  run_stage "linux-capture-proof" sh scripts/linux-capture-proof.sh
fi

total_dt="$(($(date +%s) - check_t0))"
printf 'check: ok (total %ss)\n' "$total_dt"
