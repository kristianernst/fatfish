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

python3 -B - "$log" <<'PY'
import json, sys

required = {
    "OWNER_CONTROLS_PASS",
    "ENROLLED_APP_E2E_PASS",
    "SYNTHETIC_JOURNAL_PASS",
}
banned_class = {"live_ax", "physical", "personal_authz", "signed_fixture"}
seen = set()
for raw in open(sys.argv[1], encoding="utf-8", errors="replace"):
    line = raw.strip()
    if not line.startswith("{"):
        continue
    try:
        obj = json.loads(line)
    except json.JSONDecodeError:
        continue
    if not isinstance(obj, dict):
        continue
    run_class = obj.get("run_class")
    if run_class in banned_class:
        sys.exit(f"BLOCKED: linux fake lane saw run_class={run_class}")
    if obj.get("live_ax") is True:
        sys.exit("BLOCKED: linux fake lane saw live_ax=true")
    if obj.get("live_screencapture") is True:
        sys.exit("BLOCKED: linux fake lane saw live_screencapture=true")
    if obj.get("content_type") == "personal":
        sys.exit("BLOCKED: linux fake lane saw content_type=personal")
    status = obj.get("status")
    if status not in required:
        continue
    if obj.get("live_ax") is not False:
        sys.exit(f"BLOCKED: {status} missing live_ax=false")
    if obj.get("live_screencapture") is not False:
        sys.exit(f"BLOCKED: {status} missing live_screencapture=false")
    if obj.get("capture_enabled") is not False:
        sys.exit(f"BLOCKED: {status} missing capture_enabled=false")
    if run_class != "fake_acquisition":
        sys.exit(f"BLOCKED: {status} run_class={run_class!r} (need fake_acquisition)")
    if obj.get("acquisition_type") != "fake":
        sys.exit(f"BLOCKED: {status} acquisition_type is not fake")
    if obj.get("content_type") != "synthetic":
        sys.exit(f"BLOCKED: {status} content_type is not synthetic")
    if obj.get("release_approved") is not False:
        sys.exit(f"BLOCKED: {status} missing release_approved=false")
    seen.add(status)
missing = required - seen
if missing:
    sys.exit("BLOCKED: linux fake lane missing PASS reports: " + ", ".join(sorted(missing)))
print(
    "linux_fake_lane: PASS run_class=fake_acquisition "
    "acquisition_type=fake content_type=synthetic "
    "live_ax=false live_screencapture=false capture_enabled=false "
    "release_approved=false explicit_skips=live_ax,signed_fixture,physical,personal_authz"
)
PY
