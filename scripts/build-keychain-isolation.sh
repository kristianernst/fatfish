#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
[ "$#" -eq 0 ] || { echo 'Usage: sh scripts/build-keychain-isolation.sh' >&2; exit 2; }
sdk=${FATFISH_SDK:-/Applications/Xcode.app/Contents/Developer/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk}
test -d "$sdk" || { echo 'BLOCKED: set FATFISH_SDK to a valid macOS SDK' >&2; exit 2; }
case "$(uname -m)" in
  arm64|aarch64) swift_target=arm64-apple-macosx14.0 ;;
  x86_64) swift_target=x86_64-apple-macosx14.0 ;;
  *) echo 'BLOCKED: unsupported host architecture' >&2; exit 2 ;;
esac
# A new directory preserves previous signed helpers and their evidence.
mkdir -p target/swift-cache
output=$(mktemp -d "$PWD/target/keychain-isolation.XXXXXX")
xcrun swiftc -sdk "$sdk" -target "$swift_target" -swift-version 5 \
  -module-cache-path target/swift-cache -parse-as-library -warnings-as-errors \
  native/KeychainIsolation.swift -framework Security -framework LocalAuthentication \
  -framework CryptoKit -o "$output/KeychainIsolation"
"$output/KeychainIsolation" self-test
python3 - "$output" <<'PY'
import plistlib
import shutil
import sys
from pathlib import Path

root = Path(sys.argv[1])
for role, identifier in (("Owner", "org.fatfish.m1.probe"), ("Tester", "org.fatfish.m1.isolation")):
    contents = root / f"{role}.app" / "Contents"
    (contents / "MacOS").mkdir(parents=True)
    shutil.copy2(root / "KeychainIsolation", contents / "MacOS" / "KeychainIsolation")
    (contents / "Info.plist").write_bytes(plistlib.dumps({
        "CFBundleIdentifier": identifier,
        "CFBundleName": f"fatfish disposable isolation {role.lower()}",
        "CFBundleExecutable": "KeychainIsolation",
        "CFBundlePackageType": "APPL",
        "CFBundleVersion": "1",
        "LSMinimumSystemVersion": "14.0",
        "LSUIElement": True,
    }))
PY
printf 'Built helper pair: %s\n' "$output"
printf '%s\n' 'Signing and native Keychain proof: NOT_RUN. Follow docs/test-plans/sp03-disposable-isolation.md.'
