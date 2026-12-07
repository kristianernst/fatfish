#!/bin/sh
# Install fatfish binaries from DIR for this user. scripts/install.sh runs it
# after a build; a prebuilt release ships it as install.sh beside the binaries.
# Usage: sh install-bin.sh [DIR]   (default: this script's directory)
#   FATFISH_BIN_DIR  where the binaries go (default: ~/.local/bin)
#   FATFISH_APP_DIR  where macOS fatfish.app goes (default: ~/Applications)
# Installs fatfish, on Linux fatfish-walker beside it for
# fatfish capture-window, and on macOS fatfish.app into ~/Applications when
# DIR has it, and nothing else: no sudo, no shell-rc edits, and it never
# touches the key, the journal, or ~/.config/fatfish / ~/.local/share/fatfish.
# A binary that fails the version check leaves the installed one as it was.
set -eu
die() {
  echo "install: $*" >&2
  exit 1
}
dir="${1:-$(dirname "$0")}"
os="$(uname -s)"
built="$dir/fatfish"
[ -x "$built" ] || die "$built is missing"
walker=""
if [ "$os" = Linux ]; then
  walker="$dir/fatfish-walker"
  [ -x "$walker" ] || die "$walker is missing"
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

# A macOS release carries the window app. Copy it beside the old one, then
# swap, so a failed copy leaves the old app in place.
if [ -d "$dir/fatfish.app" ]; then
  apps="${FATFISH_APP_DIR:-$HOME/Applications}"
  mkdir -p "$apps"
  rm -rf "$apps/.fatfish.app.new"
  cp -R "$dir/fatfish.app" "$apps/.fatfish.app.new" || die "copy failed; $apps/fatfish.app left unchanged"
  rm -rf "$apps/fatfish.app"
  mv "$apps/.fatfish.app.new" "$apps/fatfish.app"
  # Register real app bundles with LaunchServices so Spotlight, Launchpad, and the Dock icon refresh right away.
  if [ -x "$apps/fatfish.app/Contents/MacOS/fatfish" ]; then
    lsreg="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
    [ -x "$lsreg" ] && "$lsreg" -f "$apps/fatfish.app" >/dev/null 2>&1 || true
  fi
  echo "Installed $apps/fatfish.app"
fi

# A first install says what comes next. Only the key file's presence is checked,
# never its contents. FATFISH_HOME puts it elsewhere, so then nothing is said.
if [ -z "${FATFISH_HOME:-}" ]; then
  case "${XDG_CONFIG_HOME:-}" in
    /*) config="$XDG_CONFIG_HOME" ;;
    *) config="$HOME/.config" ;;
  esac
  if [ ! -e "$config/fatfish/agents.key" ]; then
    if [ -d "$dir/fatfish.app" ]; then
      [ -n "${FATFISH_APP_DIR:-}" ] && app_show="$apps/fatfish.app" || app_show="~/Applications/fatfish.app"
      echo "Next: open $app_show to set up your encrypted journal (or run fatfish init)."
      echo "It shows in the Dock (right-click -> Options -> Keep in Dock to pin it) and stays in the menu bar."
    else
      echo "Next: run fatfish init to set up your encrypted journal on this machine."
    fi
  fi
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
