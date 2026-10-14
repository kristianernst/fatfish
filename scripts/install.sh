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
built="${CARGO_TARGET_DIR:-target}/release/fatfish"
[ -x "$built" ] || die "build finished but $built is missing"
walker=""
if [ "$os" = Linux ]; then
  cargo build --release --locked -p fatfish-walker
  walker="${CARGO_TARGET_DIR:-target}/release/fatfish-walker"
  [ -x "$walker" ] || die "build finished but $walker is missing"
fi

bindir="${FATFISH_BIN_DIR:-$HOME/.local/bin}"
mkdir -p "$bindir"
# Copy to a temp file in the same dir, check the copy, and only then rename
# it over the old binary, so a build that fails the check never replaces a
# working install. Never overwrite in place: macOS can SIGKILL a signed
# Mach-O changed under it. The EXIT trap removes the temp file on any failure;
# the INT/TERM trap makes dash run it on an interrupt too.
keep="$bindir/fatfish left unchanged"
tmp="$(mktemp "$bindir/.fatfish.XXXXXX")"
trap 'rm -f "$tmp"' EXIT
trap 'exit 130' INT TERM
cp "$built" "$tmp" || die "copy failed; $keep"
chmod 755 "$tmp" || die "copy failed; $keep"
[ -s "$tmp" ] && [ -x "$tmp" ] || die "copy failed; $keep"

# An empty --version is a broken build (the silent Mac binary): fail.
# A build from before --version existed rejects it as usage (exit 64); for
# that one case only, ask the version command instead.
ask=--version
status=0
version="$("$tmp" --version 2>/dev/null)" || status=$?
if [ "$status" -eq 64 ]; then
  ask=version
  status=0
  version="$("$tmp" version)" || status=$?
fi
[ "$status" -eq 0 ] || die "the new build's $ask exited $status; $keep"
[ -n "$version" ] || die "the new build's $ask printed nothing; $keep"
# stdout is a pipe here, so the CLI answers in JSON (it has no flag to force
# text). Rebuild its terminal line, "fatfish 0.1.0 (bae07250)", with sed.
case "$version" in
  *"{"*)
    v="$(printf '%s\n' "$version" | sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' | sed -n 1p)"
    sha="$(printf '%s\n' "$version" | sed -n 's/.*"git_sha": *"\([^"]\{1,8\}\)[^"]*".*/\1/p' | sed -n 1p)"
    [ -n "$v" ] || die "the new build's $ask printed JSON with no version; $keep"
    if [ -n "$sha" ]; then
      version="fatfish $v ($sha)"
    else
      version="fatfish $v"
    fi
    ;;
esac
mv -f "$tmp" "$bindir/fatfish" || die "could not rename $tmp; $keep"
echo "Installed $bindir/fatfish: $version"

# fatfish capture-window runs the fatfish-walker beside it. Same temp file,
# check and rename as above.
if [ -n "$walker" ]; then
  keep="$bindir/fatfish-walker left unchanged"
  tmp="$(mktemp "$bindir/.fatfish-walker.XXXXXX")"
  cp "$walker" "$tmp" && chmod 755 "$tmp" || die "copy failed; $keep"
  "$tmp" --help >/dev/null 2>&1 || die "the new fatfish-walker --help failed; $keep"
  mv -f "$tmp" "$bindir/fatfish-walker" || die "could not rename $tmp; $keep"
  echo "Installed $bindir/fatfish-walker"
fi

# PATH hint, only when no PATH entry is the install dir. Compare without
# trailing slashes and with symlinks resolved (pwd -P), so ~/.local/bin/ or a
# symlink to it counts as on PATH.
canon() {
  c="$1"
  while :; do
    case "$c" in
      / | "") break ;;
      */) c="${c%/}" ;;
      *) break ;;
    esac
  done
  if [ -d "$c" ]; then
    r="$(CDPATH='' cd "$c" 2>/dev/null && pwd -P)" && c="$r"
  fi
  printf '%s\n' "$c"
}
want="$(canon "$bindir")"
onpath=no
oldifs="$IFS"
IFS=:
set -f
for p in $PATH; do
  [ -n "$p" ] && [ "$(canon "$p")" = "$want" ] && onpath=yes && break
done
set +f
IFS="$oldifs"
if [ "$onpath" = no ]; then
  [ -n "${FATFISH_BIN_DIR:-}" ] && show="$bindir" || show='$HOME/.local/bin'
  if [ "$os" = Darwin ]; then
    where="~/.zshrc (zsh is the macOS default) or your shell's rc file (~/.bash_profile, ~/.profile)"
  else
    where="~/.profile or your shell's rc file (~/.bashrc, ~/.zshrc)"
  fi
  echo "$bindir is not on your PATH. Add this line to $where, then open a new terminal:"
  echo "  export PATH=\"$show:\$PATH\""
fi
