#!/bin/sh
# Linux CA entrypoint for BRA-59 class fake_acquisition only.
# Reuses FakeAdapter owner / enrolled-app / journal / policy / fixtures.
# Never live_ax, physical, or personal_authz.
set -eu
cd "$(dirname "$0")/.."

if [ "${FATFISH_LIVE_AX-}" = 1 ]; then
  echo "BLOCKED: linux fake lane refuses FATFISH_LIVE_AX (run_class=fake_acquisition cannot set live_ax). Unset it." >&2
  exit 2
fi
unset FATFISH_LIVE_AX FATFISH_LIVE_AX_PID FATFISH_LIVE_AX_WINDOW FATFISH_LIVE_AX_START

case "$(uname -s)" in
  Linux)
    if [ ! -f /usr/include/openssl/ssl.h ]; then
      echo "BLOCKED: missing libssl-dev (SQLCipher test fixture). Exact fix: sudo DEBIAN_FRONTEND=noninteractive apt-get install -y libssl-dev" >&2
      exit 2
    fi
    ;;
  Darwin)
    echo "linux-fake-lane: Darwin host still run_class=fake_acquisition; live_ax stays BRA-61/64." >&2
    ;;
  *)
    echo "BLOCKED: linux fake lane is Linux/Darwin only (no Windows/platform rewrite)." >&2
    exit 2
    ;;
esac

sh scripts/build-sqlcipher-test.sh
export FATFISH_SQLCIPHER_TEST_MANIFEST="$(pwd)/target/sqlcipher-test/manifest.json"

log=$(mktemp)
trap 'rm -f "$log"' EXIT
run() {
  tmp=$(mktemp)
  set +e
  "$@" >"$tmp" 2>&1
  status=$?
  set -e
  cat "$tmp"
  cat "$tmp" >>"$log"
  rm -f "$tmp"
  [ "$status" = 0 ] || exit "$status"
}

run env -u FATFISH_LIVE_AX cargo test --locked --lib owner -- --nocapture
run env -u FATFISH_LIVE_AX cargo test --locked --lib runtime::enrolled_app -- --nocapture
run env -u FATFISH_LIVE_AX cargo test --locked --lib journal::tests::test_inspector -- --nocapture
run env -u FATFISH_LIVE_AX cargo test --locked --test policy_contract -- --nocapture
run env -u FATFISH_LIVE_AX cargo run --locked -- fixtures

python3 -B scripts/linux_fake_lane_reports.py --self-test
python3 -B scripts/linux_fake_lane_reports.py "$log"
