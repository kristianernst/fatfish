#!/bin/sh
# Build GlassGallery.app, the Liquid Glass gallery over synthetic data. No Apple account: Xcode
# signs it ad-hoc, then it is re-signed with a "fatfish" code-signing certificate from the login
# keychain when there is one, as scripts/build-app.sh does, so macOS can keep a permission across
# rebuilds (SPIKE.md). FATFISH_GALLERY_IDENTITY=- keeps the ad-hoc signature.
# App/OrbShaders.metal needs Xcode's Metal toolchain: xcodebuild -downloadComponent MetalToolchain.
# Usage: sh native/GlassGallery/build.sh   (app at native/GlassGallery/build/GlassGallery.app)
set -eu
cd "$(dirname "$0")"
xcodegen generate --quiet
xcodebuild -project GlassGallery.xcodeproj -scheme GlassGallery -configuration Release \
  -destination "platform=macOS,arch=$(uname -m)" -derivedDataPath build/derived \
  CONFIGURATION_BUILD_DIR="$PWD/build" -quiet build
app=build/GlassGallery.app
identity=${FATFISH_GALLERY_IDENTITY:-}
if [ -z "$identity" ]; then
  identity=-
  security find-identity -p codesigning 2>/dev/null | grep -q '"fatfish"' && identity=fatfish
fi
codesign --force --sign "$identity" --options runtime --timestamp=none "$app"
codesign --verify --strict "$app"
printf '%s\n' "Built native/GlassGallery/$app (identity=$identity)"
