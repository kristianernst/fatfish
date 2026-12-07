#!/bin/sh
# Self-test for scripts/check-docs-and-hygiene.sh (offline, synthetic fixtures).
set -eu
cd "$(dirname "$0")/.."

guard="$PWD/scripts/check-docs-and-hygiene.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

expect_ok() {
  name="$1"
  dir="$2"
  if sh "$guard" "$dir" >/dev/null 2>&1; then
    echo "ok   $name: exit 0"
  else
    echo "FAIL $name: expected exit 0" >&2
    exit 1
  fi
}

expect_fail() {
  name="$1"
  dir="$2"
  if sh "$guard" "$dir" >/dev/null 2>&1; then
    echo "FAIL $name: expected exit 1, got 0" >&2
    exit 1
  else
    echo "ok   $name: exit 1"
  fi
}

# Clean fixture passes.
mkdir -p "$tmp/clean/src" "$tmp/clean/tests" "$tmp/clean/native/FatfishApp/App"
printf 'pub fn ok() {}\n' >"$tmp/clean/src/lib.rs"
printf 'See [lib](src/lib.rs) and `src/lib.rs`.\n' >"$tmp/clean/README.md"
printf 'import SwiftUI\n' >"$tmp/clean/native/FatfishApp/App/View.swift"
expect_ok "clean-fixture" "$tmp/clean"

# Legacy ticket tag fails.
cp -R "$tmp/clean" "$tmp/legacy-ticket"
printf '// FAT-99 leftover\n' >>"$tmp/legacy-ticket/src/lib.rs"
expect_fail "legacy-ticket" "$tmp/legacy-ticket"

# Legacy crate name fails.
cp -R "$tmp/clean" "$tmp/legacy-crate"
printf 'fatfish-spikes\n' >>"$tmp/legacy-crate/README.md"
expect_fail "legacy-crate" "$tmp/legacy-crate"

# Dead backticked repo path fails.
cp -R "$tmp/clean" "$tmp/dead-path"
printf 'See `src/missing.rs`.\n' >>"$tmp/dead-path/README.md"
expect_fail "dead-repo-path" "$tmp/dead-path"

# Broken relative link fails.
cp -R "$tmp/clean" "$tmp/broken-link"
printf 'See [gone](docs/gone.md).\n' >>"$tmp/broken-link/README.md"
expect_fail "broken-md-link" "$tmp/broken-link"

# Keychain call in tests fails.
cp -R "$tmp/clean" "$tmp/keychain-test"
printf 'let _ = SecItemCopyMatching();\n' >"$tmp/keychain-test/tests/bad.rs"
expect_fail "keychain-in-tests" "$tmp/keychain-test"

# Network / WebKit import in Swift app fails.
cp -R "$tmp/clean" "$tmp/swift-net"
printf 'import WebKit\nlet _ = URLSession.shared\n' >"$tmp/swift-net/native/FatfishApp/App/Bad.swift"
expect_fail "swift-net-webkit" "$tmp/swift-net"

# URLSession outside ReleaseUpdater.swift fails; isolated ReleaseUpdater.swift passes unless it touches journal/HTTP.
cp -R "$tmp/clean" "$tmp/swift-urlsession"
printf 'let _ = URLSession.shared\n' >"$tmp/swift-urlsession/native/FatfishApp/App/Sneaky.swift"
expect_fail "swift-urlsession-outside-updater" "$tmp/swift-urlsession"

cp -R "$tmp/clean" "$tmp/swift-updater"
mkdir -p "$tmp/swift-updater/native/FatfishApp/Sources/FatfishAppKit"
printf 'import Foundation\nlet _ = URLSession.shared\n' >"$tmp/swift-updater/native/FatfishApp/Sources/FatfishAppKit/ReleaseUpdater.swift"
expect_ok "swift-urlsession-in-updater" "$tmp/swift-updater"
printf 'let url = "http://example.com"\n' >>"$tmp/swift-updater/native/FatfishApp/Sources/FatfishAppKit/ReleaseUpdater.swift"
expect_fail "swift-updater-plain-http" "$tmp/swift-updater"

# Swallowed serde_json::to_value serialization error fails.
cp -R "$tmp/clean" "$tmp/swallow-json"
printf 'let _ = serde_json::to_value(x).unwrap_or(Value::Null);\n' >>"$tmp/swallow-json/src/lib.rs"
expect_fail "swallow-json-error" "$tmp/swallow-json"

# Headless NSMenu.performActionForItem without NSApplication.shared fails, and passes with it.
cp -R "$tmp/clean" "$tmp/flaky-menu"
mkdir -p "$tmp/flaky-menu/native/FatfishApp/Tests/AppKitTests"
printf 'menu.performActionForItem(at: 0)\n' >"$tmp/flaky-menu/native/FatfishApp/Tests/AppKitTests/MenuTests.swift"
expect_fail "headless-menu-no-nsapp" "$tmp/flaky-menu"
printf '_ = NSApplication.shared\nmenu.performActionForItem(at: 0)\n' >"$tmp/flaky-menu/native/FatfishApp/Tests/AppKitTests/MenuTests.swift"
expect_ok "headless-menu-with-nsapp" "$tmp/flaky-menu"

# Real repo passes.
expect_ok "real-repo" "$PWD"
echo "test-hygiene: ok"
