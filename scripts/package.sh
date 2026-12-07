#!/bin/sh
# Build a prebuilt fatfish release for this machine into dist/.
# Usage: sh scripts/package.sh
# Writes dist/fatfish-TARGET.tar.gz, its .sha256, and install-release.sh.
# TARGET is linux-x86_64 or macos-arm64: build each on that kind of machine
# and upload both to one GitHub release (scripts/install-release.sh fetches
# them from there). The tarball holds fatfish, install.sh
# (scripts/install-bin.sh) and LICENSE, plus fatfish-walker on Linux and
# fatfish.app on macOS.
set -eu
cd "$(dirname "$0")/.."
case "$(uname -s)/$(uname -m)" in
  Linux/x86_64) target=linux-x86_64 ;;
  Darwin/arm64) target=macos-arm64 ;;
  *) echo "package: no release target for $(uname -s) $(uname -m)" >&2; exit 2 ;;
esac
name="fatfish-$target"
stage="dist/$name"
rm -rf "$stage" "dist/$name.tar.gz" "dist/$name.tar.gz.sha256"
mkdir -p "$stage"
# BRA-203: deterministic release flags (SOURCE_DATE_EPOCH + path remaps).
# shellcheck disable=SC1091
. "$PWD/scripts/repro-release-flags.sh"
cargo build --release --locked --bin fatfish
cp "${CARGO_TARGET_DIR:-target}/release/fatfish" "$stage/"
if [ "$target" = linux-x86_64 ]; then
  cargo build --release --locked -p fatfish-walker
  cp "${CARGO_TARGET_DIR:-target}/release/fatfish-walker" "$stage/"
  # The oldest glibc this build runs on: the newest symbol version it needs.
  glibc="$(objdump -T "$stage/fatfish" "$stage/fatfish-walker" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1)"
  echo "package: needs $glibc or newer"
else
  # Ship an ad-hoc signed app so release tarballs do not embed a builder's local self-signed cert.
  FATFISH_CODESIGN_IDENTITY=- sh scripts/build-app.sh "$stage/fatfish.app"
fi
cp scripts/install-bin.sh "$stage/install.sh"
cp LICENSE "$stage/"
tar -czf "dist/$name.tar.gz" -C dist "$name"
rm -rf "$stage"
if command -v sha256sum >/dev/null 2>&1; then
  (cd dist && sha256sum "$name.tar.gz" >"$name.tar.gz.sha256")
else
  (cd dist && shasum -a 256 "$name.tar.gz" >"$name.tar.gz.sha256")
fi
cp scripts/install-release.sh dist/
echo "package: wrote dist/$name.tar.gz"
cat "dist/$name.tar.gz.sha256"
