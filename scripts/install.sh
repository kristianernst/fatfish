#!/bin/sh
# Build fatfish from this checkout and install it for this user (BRA-235).
# Usage: sh scripts/install.sh
#   FATFISH_BIN_DIR  where the binary goes (default: ~/.local/bin)
#   CARGO_TARGET_DIR honoured when locating the built binary
# Installs the fatfish binary, and on Linux fatfish-walker beside it for
# fatfish capture-window, and nothing else: no sudo, no
# shell-rc edits, and it never touches the key, the journal, or
# ~/.config/fatfish / ~/.local/share/fatfish. Rerun it to upgrade. A build
# that fails the version check leaves the installed binary as it was.
# scripts/install-bin.sh does the install step.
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
# Check the Rust version before building: a distro cargo older than the pin
# fails deep in the build (exit 101). rustc runs from the repo root (cd
# above), so under rustup it honours rust-toolchain.toml.
pin="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' rust-toolchain.toml 2>/dev/null || :)"
fix="Install rustup (https://rustup.rs) and run: rustup toolchain install ${pin:-<the rust-toolchain.toml channel>}"
# older A B: true if dotted version A is older than B.
older() {
  a="$1"
  b="$2"
  while [ -n "$a$b" ]; do
    x="${a%%.*}"
    y="${b%%.*}"
    case "$a" in *.*) a="${a#*.}" ;; *) a="" ;; esac
    case "$b" in *.*) b="${b#*.}" ;; *) b="" ;; esac
    [ "${x:-0}" -lt "${y:-0}" ] && return 0
    [ "${x:-0}" -gt "${y:-0}" ] && return 1
  done
  return 1
}
command -v rustc >/dev/null 2>&1 || die "rustc not found. $fix"
have="$(rustc --version)" || die "rustc --version failed. $fix"
found="$(printf '%s\n' "$have" | sed -n 's/^rustc \([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\).*/\1/p' | sed -n 1p)"
case "$pin" in
  *[!0-9.]* | "" | .* | *. | *..*) ;; # not a version number (e.g. stable): no check
  *)
    if [ -z "$found" ]; then
      echo "install: warning: cannot read a version from '$have'; this repo needs Rust $pin (rust-toolchain.toml). The build may fail." >&2
    elif older "$found" "$pin"; then
      die "Rust $found is older than the required $pin (rust-toolchain.toml). $fix"
    fi
    ;;
esac

if [ "$os" = Darwin ]; then
  xcode-select -p >/dev/null 2>&1 ||
    die "no C compiler. Run: xcode-select --install, then rerun"
else
  missing=""
  for tool in cc make perl; do
    command -v "$tool" >/dev/null 2>&1 || missing="$missing $tool"
  done
  [ -z "$missing" ] ||
    die "missing:$missing (needed to build the vendored OpenSSL). Debian/Ubuntu: sudo apt install build-essential perl"
fi

echo "install: building fatfish (the first build takes a few minutes)" >&2
cargo build --release --locked --bin fatfish
if [ "$os" = Linux ]; then
  cargo build --release --locked -p fatfish-walker
fi
exec sh scripts/install-bin.sh "${CARGO_TARGET_DIR:-target}/release"
