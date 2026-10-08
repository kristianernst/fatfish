#!/bin/sh
# Build fatfish from this checkout and install it for this user (BRA-235).
# Usage: sh scripts/install.sh
#   FATFISH_BIN_DIR  where the binary goes (default: ~/.local/bin)
#   CARGO_TARGET_DIR honoured when locating the built binary
# Installs one file, the fatfish binary, and nothing else: no sudo, no
# shell-rc edits, and it never touches the key, the journal, or
# ~/.config/fatfish / ~/.local/share/fatfish. Rerun it to upgrade.
set -eu
cd "$(dirname "$0")/.."
die() {
  echo "install: $*" >&2
  exit 1
}

os="$(uname -s)"
case "$os" in
  Linux | Darwin) ;;
  *) die "fatfish builds on Linux and macOS only, not $os" ;;
esac

if ! command -v cargo >/dev/null 2>&1; then
  echo "install: cargo not found. Install Rust with rustup, then rerun:" >&2
  echo "  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
  exit 1
fi
# rustup reads rust-toolchain.toml; a plain cargo does not.
pin="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' rust-toolchain.toml)"
if ! command -v rustup >/dev/null 2>&1; then
  have="$(rustc --version 2>/dev/null || :)"
  case "$have" in
    "rustc $pin "*) ;;
    *) echo "install: warning: no rustup, and rustc is '${have:-missing}', not $pin (rust-toolchain.toml). The build may fail." >&2 ;;
  esac
fi

if [ "$os" = Darwin ]; then
  xcode-select -p >/dev/null 2>&1 ||
    die "no C compiler. Run: xcode-select --install, then rerun"
else
  missing=""
  for tool in cc make perl; do
    command -v "$tool" >/dev/null 2>&1 || missing="$missing $tool"
  done
  [ -z "$missing" ] ||
    die "missing:$missing (needed to build the vendored OpenSSL). Debian/Ubuntu: apt install build-essential perl"
fi

echo "install: building fatfish (the first build takes a few minutes)" >&2
cargo build --release --locked --bin fatfish
built="${CARGO_TARGET_DIR:-target}/release/fatfish"
[ -x "$built" ] || die "build finished but $built is missing"

bindir="${FATFISH_BIN_DIR:-$HOME/.local/bin}"
mkdir -p "$bindir"
# Copy to a temp file in the same dir, then rename over the old binary.
# Never overwrite in place: macOS can SIGKILL a signed Mach-O changed under it.
tmp="$(mktemp "$bindir/.fatfish.XXXXXX")"
trap 'rm -f "$tmp"' EXIT
cp "$built" "$tmp"
chmod 755 "$tmp"
mv -f "$tmp" "$bindir/fatfish"

# An empty --version is a broken build (the silent Mac binary): fail.
# A build from before --version existed rejects it as usage (exit 64); for
# that one case only, ask the version command instead.
ask=--version
status=0
version="$("$bindir/fatfish" --version 2>/dev/null)" || status=$?
if [ "$status" -eq 64 ]; then
  echo "install: this build has no --version yet; checking fatfish version" >&2
  ask=version
  status=0
  version="$("$bindir/fatfish" version)" || status=$?
fi
[ "$status" -eq 0 ] || die "$bindir/fatfish $ask exited $status"
[ -n "$version" ] || die "$bindir/fatfish $ask printed nothing"
echo "Installed $bindir/fatfish: $version"
case ":$PATH:" in
  *":$bindir:"*) ;;
  *) echo "$bindir is not on your PATH. Add it: export PATH=\"$bindir:\$PATH\"" ;;
esac
