#!/bin/sh
# Download a prebuilt fatfish release, check its sha256, and install it.
# No Rust or compiler needed. Usage:
#   curl -fsSL https://github.com/kristianernst/fatfish/releases/latest/download/install-release.sh | sh
#   FATFISH_VERSION      release tag to install (default: the latest release)
#   FATFISH_BIN_DIR      where the binaries go (default: ~/.local/bin)
#   FATFISH_RELEASE_URL  base URL holding the release files instead of GitHub
# Prebuilt for Linux x86_64 and macOS arm64; elsewhere, build from source.
# The sha256 comes from the same release, so it catches a broken download,
# not a tampered release.
set -eu
die() {
  echo "install: $*" >&2
  exit 1
}
case "$(uname -s)/$(uname -m)" in
  Linux/x86_64) target=linux-x86_64 ;;
  Darwin/arm64) target=macos-arm64 ;;
  *) die "no prebuilt fatfish for $(uname -s) $(uname -m). Build from source: https://github.com/kristianernst/fatfish#install" ;;
esac
releases=https://github.com/kristianernst/fatfish/releases
if [ -n "${FATFISH_VERSION:-}" ]; then
  base="$releases/download/$FATFISH_VERSION"
else
  base="$releases/latest/download"
fi
base="${FATFISH_RELEASE_URL:-$base}"
name="fatfish-$target"
command -v curl >/dev/null 2>&1 || die "curl not found"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/install-release.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
trap 'exit 130' INT TERM
echo "install: downloading $base/$name.tar.gz" >&2
curl -fsSL --proto-redir =https -o "$tmp/$name.tar.gz" "$base/$name.tar.gz" ||
  die "download failed: $base/$name.tar.gz"
curl -fsSL --proto-redir =https -o "$tmp/$name.tar.gz.sha256" "$base/$name.tar.gz.sha256" ||
  die "download failed: $base/$name.tar.gz.sha256"
want="$(sed -n 's/^\([0-9a-f]\{64\}\) .*/\1/p' "$tmp/$name.tar.gz.sha256" | sed -n 1p)"
[ -n "$want" ] || die "$name.tar.gz.sha256 has no sha256"
if command -v sha256sum >/dev/null 2>&1; then
  have="$(sha256sum "$tmp/$name.tar.gz")"
else
  have="$(shasum -a 256 "$tmp/$name.tar.gz")"
fi
[ "${have%% *}" = "$want" ] || die "sha256 mismatch for $name.tar.gz; nothing installed"
tar -xzf "$tmp/$name.tar.gz" -C "$tmp" || die "could not unpack $name.tar.gz"
sh "$tmp/$name/install.sh" "$tmp/$name"
