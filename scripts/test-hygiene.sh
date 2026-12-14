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

cp -R "$tmp/clean" "$tmp/interview"
interview="$tmp/interview/native/FatfishApp/Interview"
mkdir -p "$interview"
printf '%s\n' 'let session = URLSession.shared' 'let host = "https://api.openai.com/v1"' >"$interview/OpenAITransport.swift"
printf '%s\n' 'let url = "http://127.0.0.1:\(port)/auth/callback"' >"$interview/SignIn.swift"
expect_ok "interview-fixed-origins" "$tmp/interview"
for line in 'import FatfishCore' 'import ScreenCaptureKit' 'let q = SecItemCopyMatching' \
    'let c = URLSession.shared' 'let c = socket(0,0,0)' 'let path = "hot.db"'; do
  printf '%s\n' "$line" >"$interview/Other.swift"
  expect_fail "interview isolation ($line)" "$tmp/interview"
done
rm "$interview/Other.swift"
printf '%s\n' 'let host = "https://api.openai.com.evil.example/v1"' >>"$interview/OpenAITransport.swift"
expect_fail "interview-rejects-other-hosts" "$tmp/interview"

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

# Version-sync guard: synced versions pass, 0.0.0 sentinel in AppModel.swift passes, any drift fails.
cp -R "$tmp/clean" "$tmp/ver-ok"
mkdir -p "$tmp/ver-ok/walker" \
  "$tmp/ver-ok/plugins/fatfish/.claude-plugin" \
  "$tmp/ver-ok/plugins/fatfish/.codex-plugin"
printf '[package]\nname = "fatfish"\nversion = "0.2.4"\n' >"$tmp/ver-ok/Cargo.toml"
printf '[package]\nname = "fatfish-walker"\nversion = "0.2.4"\n' >"$tmp/ver-ok/walker/Cargo.toml"
printf 'settings:\n  base:\n    MARKETING_VERSION: "0.2.4"\n' >"$tmp/ver-ok/native/FatfishApp/project.yml"
printf '{"name":"fatfish","version":"0.2.4"}\n' >"$tmp/ver-ok/plugins/fatfish/.claude-plugin/plugin.json"
printf '{"name":"fatfish","version":"0.2.4"}\n' >"$tmp/ver-ok/plugins/fatfish/.codex-plugin/plugin.json"
printf 'let raw = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.2.4"\nlet v = AppVersion(parsing: raw) ?? AppVersion(major: 0, minor: 2, patch: 4)!\n' \
  >"$tmp/ver-ok/native/FatfishApp/App/AppModel.swift"
expect_ok "version-sync-ok" "$tmp/ver-ok"

cp -R "$tmp/ver-ok" "$tmp/ver-sentinel"
printf 'let raw = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.0.0"\nlet v = AppVersion(parsing: raw) ?? AppVersion(major: 0, minor: 0, patch: 0)!\n' \
  >"$tmp/ver-sentinel/native/FatfishApp/App/AppModel.swift"
expect_ok "version-sync-appmodel-zero-sentinel" "$tmp/ver-sentinel"

cp -R "$tmp/ver-ok" "$tmp/ver-alpha"
for f in Cargo.toml walker/Cargo.toml plugins/fatfish/.claude-plugin/plugin.json plugins/fatfish/.codex-plugin/plugin.json; do
  sed 's/0\.2\.4/0.2.4-alpha.1/g' "$tmp/ver-ok/$f" >"$tmp/ver-alpha/$f"
done
printf 'let raw = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.0.0"\n' \
  >"$tmp/ver-alpha/native/FatfishApp/App/AppModel.swift"
expect_fail "missing-app-alpha" "$tmp/ver-alpha"
printf '    FatfishPrerelease: "alpha.1"\n' >>"$tmp/ver-alpha/native/FatfishApp/project.yml"
expect_ok "version-alpha" "$tmp/ver-alpha"
printf '    FatfishPrerelease: "alpha.2"\n' >>"$tmp/ver-alpha/native/FatfishApp/project.yml"
expect_fail "double-app-alpha" "$tmp/ver-alpha"

cp -R "$tmp/ver-ok" "$tmp/ver-drift-walker"
printf '[package]\nname = "fatfish-walker"\nversion = "0.2.3"\n' >"$tmp/ver-drift-walker/walker/Cargo.toml"
expect_fail "version-drift-walker" "$tmp/ver-drift-walker"

cp -R "$tmp/ver-ok" "$tmp/ver-drift-project"
printf 'settings:\n  base:\n    MARKETING_VERSION: "0.2.3"\n' >"$tmp/ver-drift-project/native/FatfishApp/project.yml"
expect_fail "version-drift-project-yml" "$tmp/ver-drift-project"

cp -R "$tmp/ver-ok" "$tmp/ver-drift-claude-plugin"
printf '{"name":"fatfish","version":"0.2.3"}\n' >"$tmp/ver-drift-claude-plugin/plugins/fatfish/.claude-plugin/plugin.json"
expect_fail "version-drift-claude-plugin" "$tmp/ver-drift-claude-plugin"

cp -R "$tmp/ver-ok" "$tmp/ver-drift-codex-plugin"
printf '{"name":"fatfish","version":"0.2.3"}\n' >"$tmp/ver-drift-codex-plugin/plugins/fatfish/.codex-plugin/plugin.json"
expect_fail "version-drift-codex-plugin" "$tmp/ver-drift-codex-plugin"

cp -R "$tmp/ver-ok" "$tmp/ver-drift-appmodel-str"
printf 'let raw = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.2.3"\n' \
  >"$tmp/ver-drift-appmodel-str/native/FatfishApp/App/AppModel.swift"
expect_fail "version-drift-appmodel-string" "$tmp/ver-drift-appmodel-str"

cp -R "$tmp/ver-ok" "$tmp/ver-drift-appmodel-ctor"
printf 'let v = AppVersion(major: 0, minor: 2, patch: 3)!\n' \
  >"$tmp/ver-drift-appmodel-ctor/native/FatfishApp/App/AppModel.swift"
expect_fail "version-drift-appmodel-ctor" "$tmp/ver-drift-appmodel-ctor"

# Real repo passes.
expect_ok "real-repo" "$PWD"
echo "test-hygiene: ok"
