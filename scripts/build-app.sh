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
build=$PWD/target/native/FatfishApp
(cd native/FatfishApp && xcodegen generate --quiet)
xcodebuild -project native/FatfishApp/FatfishApp.xcodeproj -scheme FatfishApp -configuration Release \
  -destination "platform=macOS,arch=$(uname -m)" -derivedDataPath "$build/derived" \
  CONFIGURATION_BUILD_DIR="$build" -quiet build
rm -rf "$app"
mkdir -p "$(dirname "$app")"
cp -R "$build/fatfish.app" "$app"
identity=-
security find-identity -p codesigning 2>/dev/null | grep -q '"fatfish"' && identity=fatfish
codesign --force --sign "$identity" --options runtime --timestamp=none "$app"
codesign --verify --strict "$app"
if otool -L "$app/Contents/MacOS/fatfish" | grep -qi webkit; then
  echo "fatfish.app must not link WebKit" >&2
  exit 1
fi
printf '%s\n' "Built $app (identity=$identity)"
