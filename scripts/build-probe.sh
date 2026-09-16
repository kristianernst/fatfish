#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
identity=${1:--}
profile=${2:-}
sdk=${FATFISH_SDK:-/Applications/Xcode.app/Contents/Developer/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk}
test -d "$sdk" || { echo "BLOCKED: set FATFISH_SDK to a valid macOS SDK" >&2; exit 2; }
mkdir -p target/swift-cache target/native
# Match Swift link arch to the host Rust staticlib (macos-14 GH runners are arm64;
# local Intel boxes are x86_64). Hardcoding arm64 breaks mismatched hosts.
host_arch=$(uname -m)
case "$host_arch" in
  arm64|aarch64) swift_target=arm64-apple-macosx14.0 ;;
  x86_64) swift_target=x86_64-apple-macosx14.0 ;;
  *) echo "BLOCKED: unsupported host arch $host_arch" >&2; exit 2 ;;
esac
SDKROOT="$sdk" MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --locked --release
app=target/native/FatFishProbe.app
mkdir -p "$app/Contents/MacOS"
cp native/Info.plist "$app/Contents/Info.plist"
rm -f "$app/Contents/embedded.provisionprofile"
if [ -n "$profile" ]; then
  [ "$identity" != - ] || { echo "BLOCKED: profile requires a certificate identity" >&2; exit 2; }
  security cms -D -i "$profile" > target/native/profile.plist
  python3 scripts/probe-entitlements.py target/native/profile.plist "$identity" \
    native/Info.plist target/native/entitlements.plist
  cp "$profile" "$app/Contents/embedded.provisionprofile"
fi
xcrun swiftc -sdk "$sdk" -target "$swift_target" -swift-version 5 \
  -module-cache-path target/swift-cache -parse-as-library -warnings-as-errors \
  -import-objc-header native/Probe.h native/Probe.swift \
  target/release/libfatfish_spikes.a -framework AppKit -framework ScreenCaptureKit \
  -framework Security -framework LocalAuthentication -o "$app/Contents/MacOS/FatFishProbe"
if [ -n "$profile" ]; then
  codesign --force --sign "$identity" --options runtime --timestamp=none \
    --entitlements target/native/entitlements.plist "$app"
else
  codesign --force --sign "$identity" --options runtime --timestamp=none "$app"
fi
codesign --verify --strict --verbose=2 "$app"
codesign -d --verbose=4 "$app" 2> target/native/signature.txt
otool -L "$app/Contents/MacOS/FatFishProbe" > target/native/libraries.txt
shasum -a 256 "$app/Contents/MacOS/FatFishProbe" > target/native/executable.sha256
printf '%s\n' "Built $app (identity=$identity). Run the signed fixture; a successful build alone does not pass native gates."
