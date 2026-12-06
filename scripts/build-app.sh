#!/bin/sh
# Build fatfish.app, the macOS window over ui/space/app.html. It runs the installed
# ~/.local/bin/fatfish (scripts/install.sh) for its data. No Apple account: it is signed with a
# "fatfish" code-signing certificate from the login keychain when there is one, so macOS keeps
# its Accessibility permission across rebuilds, and ad-hoc otherwise (permission resets per build).
# Usage: sh scripts/build-app.sh [app path]   (default target/native/fatfish.app)
set -eu
cd "$(dirname "$0")/.."
app=${1:-target/native/fatfish.app}
sdk=${FATFISH_SDK:-/Applications/Xcode.app/Contents/Developer/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk}
test -d "$sdk" || { echo "BLOCKED: set FATFISH_SDK to a valid macOS SDK" >&2; exit 2; }
case "$(uname -m)" in
  arm64|aarch64) swift_target=arm64-apple-macosx14.0 ;;
  x86_64) swift_target=x86_64-apple-macosx14.0 ;;
  *) echo "BLOCKED: unsupported host arch $(uname -m)" >&2; exit 2 ;;
esac
rm -rf "$app"
mkdir -p target/swift-cache "$app/Contents/MacOS" "$app/Contents/Resources/ui/icons" "$app/Contents/Resources/ui/fixtures"
cp native/App-Info.plist "$app/Contents/Info.plist"
cp native/AppIcon.icns native/MenuBarIcon.png native/MenuBarIcon@2x.png "$app/Contents/Resources/"
cp ui/space/app.html ui/space/app.js ui/space/app-frame.js ui/space/*.css "$app/Contents/Resources/ui/"
cp ui/space/icons/*.svg ui/space/icons/*.png "$app/Contents/Resources/ui/icons/"
cp ui/space/fixtures/status-empty.txt "$app/Contents/Resources/ui/fixtures/"
xcrun swiftc -sdk "$sdk" -target "$swift_target" -swift-version 5 \
  -module-cache-path target/swift-cache -parse-as-library -warnings-as-errors \
  native/App.swift native/AppshotCapture.swift \
  -framework AppKit -framework WebKit -framework ScreenCaptureKit \
  -framework Vision -framework ImageIO -framework UniformTypeIdentifiers \
  -framework CoreGraphics -o "$app/Contents/MacOS/fatfish"
identity=-
security find-identity -p codesigning 2>/dev/null | grep -q '"fatfish"' && identity=fatfish
codesign --force --sign "$identity" --options runtime --timestamp=none "$app"
codesign --verify --strict "$app"
printf '%s\n' "Built $app (identity=$identity)"
