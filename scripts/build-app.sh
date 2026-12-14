#!/bin/sh
# Build fatfish.app, the native SwiftUI app in native/FatfishApp (macOS 26, Swift 6, no WebKit).
# It runs the installed ~/.local/bin/fatfish (scripts/install.sh) for its data. Needs Xcode and
# XcodeGen (brew install xcodegen). No Apple account: it is signed with a "fatfish" code-signing
# certificate from the login keychain when there is one, so macOS keeps its Accessibility
# permission across rebuilds, and ad-hoc otherwise (permission resets per build).
# Usage: sh scripts/build-app.sh [app path]   (default target/native/fatfish.app)
set -eu
cd "$(dirname "$0")/.."
app=${1:-target/native/fatfish.app}
command -v xcodegen >/dev/null 2>&1 || { echo "BLOCKED: XcodeGen is required: brew install xcodegen" >&2; exit 2; }
xcodebuild -version >/dev/null 2>&1 || { echo "BLOCKED: Full Xcode is required to build fatfish.app" >&2; exit 2; }
build=$PWD/target/native/FatfishApp
mkdir -p "$build"
(cd native/FatfishApp && xcodegen generate --quiet --use-cache --cache-path "$build/xcodegen.cache")
xcodebuild -project native/FatfishApp/FatfishApp.xcodeproj -scheme FatfishApp -configuration Release \
  -destination "platform=macOS,arch=$(uname -m)" -derivedDataPath "$build/derived" \
  CONFIGURATION_BUILD_DIR="$build" -quiet build
swift build --package-path native/FatfishApp --scratch-path "$build/interview" \
  --configuration release --product fatfish-interview
rm -rf "$app"
mkdir -p "$(dirname "$app")"
ditto "$build/fatfish.app" "$app"
# Strip local symbols before signing; the dSYM stays in target/native/FatfishApp/ for crash logs.
strip -x "$app/Contents/MacOS/fatfish"
mkdir -p "$app/Contents/Helpers"
helper="$app/Contents/Helpers/fatfish-interview"
install -m 755 "$build/interview/release/fatfish-interview" "$helper"
strip -x "$helper"
# The microphone, for /onboard. Signing again drops entitlements unless they are named.
entitlements=native/FatfishApp/fatfish.entitlements
identity=${FATFISH_CODESIGN_IDENTITY:-}
if [ -n "$identity" ]; then
  codesign --force --sign "$identity" --options runtime --timestamp=none "$helper"
  codesign --force --sign "$identity" --options runtime --timestamp=none --entitlements "$entitlements" "$app"
else
  identity=-
  fatfish_hash="$(security find-identity -p codesigning 2>/dev/null |
    grep -F '"fatfish"' |
    grep -vE 'CSSMERR_TP_CERT_EXPIRED|CSSMERR_TP_CERT_REVOKED' |
    sed -n 's/^[[:space:]]*[0-9][0-9]*)[[:space:]]*\([0-9A-Fa-f]\{40\}\)[[:space:]].*/\1/p' |
    sed -n 1p)"
  if [ -n "$fatfish_hash" ]; then
    if codesign --force --sign "$fatfish_hash" --options runtime --timestamp=none "$helper" 2>/dev/null &&
       codesign --force --sign "$fatfish_hash" --options runtime --timestamp=none --entitlements "$entitlements" "$app" 2>/dev/null; then
      identity=fatfish
    fi
  fi
  if [ "$identity" = - ]; then
    codesign --force --sign - --options runtime --timestamp=none "$helper"
    codesign --force --sign - --options runtime --timestamp=none --entitlements "$entitlements" "$app"
  fi
fi
codesign --verify --strict "$helper"
codesign --verify --strict "$app"
if otool -L "$app/Contents/MacOS/fatfish" | grep -qi webkit; then
  echo "fatfish.app must not link WebKit" >&2
  exit 1
fi
printf '%s\n' "Built $app (identity=$identity)"
