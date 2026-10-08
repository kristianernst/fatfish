#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
identity=${1:--}
profile=${2:-}
info=${3:-native/Info.plist}
app=${4:-target/native/FatFishProbe.app}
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
# Rust's stripped proc-macro dylibs fail on macOS 27: rust-lang/rust#157750.
# Cargo.toml's [lib] is rlib-only; the staticlib Swift links is built only here (BRA-213).
CARGO_PROFILE_RELEASE_STRIP=${CARGO_PROFILE_RELEASE_STRIP:-none} \
  SDKROOT="$sdk" MACOSX_DEPLOYMENT_TARGET=14.0 \
  cargo rustc --locked --release --lib --crate-type staticlib
# Where cargo just wrote the staticlib. A relative CARGO_TARGET_DIR is relative to the
# repo root, which is cargo's cwd here (cd above), and the swiftc call below runs there too.
staticlib="${CARGO_TARGET_DIR:-target}/release/libfatfish_spikes.a"
mkdir -p "$app/Contents/MacOS"
cp "$info" "$app/Contents/Info.plist"
rm -f "$app/Contents/embedded.provisionprofile"
if [ "$app" = target/native/FatFishProbe.app ]; then prefix=; else prefix="$(basename "$app" .app)-"; fi
if [ -n "$profile" ]; then
  [ "$identity" != - ] || { echo "BLOCKED: profile requires a certificate identity" >&2; exit 2; }
  security cms -D -i "$profile" > "target/native/${prefix}profile.plist"
  python3 scripts/probe-entitlements.py "target/native/${prefix}profile.plist" "$identity" \
    "$info" "target/native/${prefix}entitlements.plist"
  cp "$profile" "$app/Contents/embedded.provisionprofile"
fi
xcrun swiftc -sdk "$sdk" -target "$swift_target" -swift-version 5 \
  -module-cache-path target/swift-cache -parse-as-library -warnings-as-errors \
  -import-objc-header native/Probe.h native/Probe.swift native/Owner.swift \
  "$staticlib" -framework AppKit -framework ScreenCaptureKit \
  -framework Security -framework CoreFoundation -framework LocalAuthentication -framework IOKit -o "$app/Contents/MacOS/FatFishProbe"
if [ -n "$profile" ]; then
  codesign --force --sign "$identity" --options runtime --timestamp=none \
    --entitlements "target/native/${prefix}entitlements.plist" "$app"
else
  codesign --force --sign "$identity" --options runtime --timestamp=none "$app"
fi
codesign --verify --strict --verbose=2 "$app"
codesign -d --verbose=4 "$app" 2> "target/native/${prefix}signature.txt"
otool -L "$app/Contents/MacOS/FatFishProbe" > "target/native/${prefix}libraries.txt"
shasum -a 256 "$app/Contents/MacOS/FatFishProbe" > "target/native/${prefix}executable.sha256"
printf '%s\n' "Built $app (identity=$identity). Run the signed fixture; a successful build alone does not pass native gates."
