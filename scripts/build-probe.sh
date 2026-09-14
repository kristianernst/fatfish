#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
identity=${1:--}
sdk=${FATFISH_SDK:-/Applications/Xcode.app/Contents/Developer/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk}
test -d "$sdk" || { echo "BLOCKED: set FATFISH_SDK to a valid macOS SDK" >&2; exit 2; }
mkdir -p target/swift-cache target/native
SDKROOT="$sdk" MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --locked --release
app=target/native/FatFishProbe.app
mkdir -p "$app/Contents/MacOS"
cp native/Info.plist "$app/Contents/Info.plist"
xcrun swiftc -sdk "$sdk" -target arm64-apple-macosx14.0 -swift-version 5 \
  -module-cache-path target/swift-cache -parse-as-library -warnings-as-errors \
  -import-objc-header native/Probe.h native/Probe.swift \
  target/release/libfatfish_spikes.a -framework AppKit -framework ScreenCaptureKit \
  -framework Security -framework LocalAuthentication -o "$app/Contents/MacOS/FatFishProbe"
codesign --force --sign "$identity" --options runtime --timestamp=none "$app"
codesign --verify --strict --verbose=2 "$app"
codesign -d --verbose=4 "$app" 2> target/native/signature.txt
otool -L "$app/Contents/MacOS/FatFishProbe" > target/native/libraries.txt
shasum -a 256 "$app/Contents/MacOS/FatFishProbe" > target/native/executable.sha256
printf '%s\n' "Built $app (identity=$identity). Ad-hoc signing is not permission/Keychain release evidence."
