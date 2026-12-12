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
app_new=""
ent_tmp=""
tmp="$(mktemp "$bindir/.fatfish.XXXXXX")"
trap 'rm -f "$tmp"; [ -n "$ent_tmp" ] && rm -f "$ent_tmp"; [ -n "$app_new" ] && rm -rf "$app_new"' EXIT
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

# Print the first matching 40-hex SHA-1 identity hash from `security find-identity` so codesign
# never fails with "ambiguous" when expired and valid certificates share a common name.
#   hash "<40-hex>"         matches an exact leaf SHA-1 hash (case-insensitive), not expired/revoked.
#   exact "<name>"          matches exact quoted CN; allows CSSMERR_TP_NOT_TRUSTED (self-signed local certs).
#   valid-prefix "<prefix>" matches trusted, non-expired, non-revoked identities with that CN prefix.
find_signing_identity_hash() {
  mode="$1"
  pattern="$2"
  case "$mode" in
    hash)
      security find-identity -p codesigning 2>/dev/null |
        grep -vE 'CSSMERR_TP_CERT_EXPIRED|CSSMERR_TP_CERT_REVOKED' |
        grep -i "$pattern" |
        sed -n 's/^[[:space:]]*[0-9][0-9]*)[[:space:]]*\([0-9A-Fa-f]\{40\}\)[[:space:]].*/\1/p' |
        sed -n 1p
      ;;
    exact)
      security find-identity -p codesigning 2>/dev/null |
        grep -F "\"$pattern\"" |
        grep -vE 'CSSMERR_TP_CERT_EXPIRED|CSSMERR_TP_CERT_REVOKED' |
        sed -n 's/^[[:space:]]*[0-9][0-9]*)[[:space:]]*\([0-9A-Fa-f]\{40\}\)[[:space:]].*/\1/p' |
        sed -n 1p
      ;;
    valid-prefix)
      security find-identity -v -p codesigning 2>/dev/null |
        grep -F "\"$pattern" |
        grep -vE 'CSSMERR_TP_CERT_EXPIRED|CSSMERR_TP_CERT_REVOKED|CSSMERR_TP_NOT_TRUSTED' |
        sed -n 's/^[[:space:]]*[0-9][0-9]*)[[:space:]]*\([0-9A-Fa-f]\{40\}\)[[:space:]].*/\1/p' |
        sed -n 1p
      ;;
  esac
}

# Preserve or upgrade to a stable local code-signing identity (previous bundle leaf SHA-1,
# previous authority, local "fatfish" cert, or valid Developer ID / Apple Development cert)
# when installing an ad-hoc release bundle so macOS TCC keeps Accessibility, Screen Recording,
# and Microphone permissions across updates. Never overwrites a bundle that already carries a
# certificate signature. When FATFISH_REQUIRE_CODESIGN_PRESERVE=1 and the existing bundle was
# certificate-signed, fails closed rather than silently downgrading to ad-hoc.
preserve_macos_codesign() {
  [ "$os" = Darwin ] || return 0
  [ "${FATFISH_SKIP_CODESIGN:-0}" = 1 ] && return 0
  command -v codesign >/dev/null 2>&1 || return 0
  command -v security >/dev/null 2>&1 || return 0

  had_cert_sig=0
  prev_label=""
  sign_id="${FATFISH_CODESIGN_IDENTITY:-}"
  if [ -z "$sign_id" ]; then
    codesign -dvv "$app_new" 2>&1 | grep -q '^Signature=adhoc$' || return 0
    if [ -d "$app_dest" ]; then
      prev_leaf="$(codesign -dr - "$app_dest" 2>&1 | sed -n 's/.*certificate leaf = H"\([0-9A-Fa-f]\{40\}\)".*/\1/p' | sed -n 1p)"
      prev_auth="$(codesign -dvv "$app_dest" 2>&1 | sed -n 's/^Authority=//p' | sed -n 1p)"
      if [ -n "$prev_leaf" ] || [ -n "$prev_auth" ]; then
        had_cert_sig=1
        prev_label="${prev_auth:-$prev_leaf}"
      fi
      if [ -n "$prev_leaf" ]; then
        sign_id="$(find_signing_identity_hash hash "$prev_leaf")"
      fi
      if [ -z "$sign_id" ] && [ -n "$prev_auth" ]; then
        sign_id="$(find_signing_identity_hash exact "$prev_auth")"
      fi
    fi
    if [ -z "$sign_id" ] && [ -n "${FATFISH_PREV_AUTHORITY:-}" ]; then
      had_cert_sig=1
      prev_label="${prev_label:-$FATFISH_PREV_AUTHORITY}"
      sign_id="$(find_signing_identity_hash exact "$FATFISH_PREV_AUTHORITY")"
    fi
    if [ -z "$sign_id" ]; then
      sign_id="$(find_signing_identity_hash exact "fatfish")"
    fi
    if [ -z "$sign_id" ]; then
      sign_id="$(find_signing_identity_hash valid-prefix "Developer ID Application: ")"
    fi
    if [ -z "$sign_id" ]; then
      sign_id="$(find_signing_identity_hash valid-prefix "Apple Development: ")"
    fi
  fi
  if [ -z "$sign_id" ]; then
    if [ "${FATFISH_REQUIRE_CODESIGN_PRESERVE:-0}" = 1 ] && [ "$had_cert_sig" = 1 ]; then
      die "could not find signing certificate ($prev_label) to preserve macOS permissions; $app_dest left unchanged"
    fi
    return 0
  fi

  ent_tmp="$(mktemp "$apps/.fatfish-ent.XXXXXX")"
  sign_err=""
  if codesign -d --entitlements - --xml "$app_new" >"$ent_tmp" 2>/dev/null && grep -q '<plist' "$ent_tmp"; then
    if sign_err="$(codesign --force --sign "$sign_id" --options runtime --timestamp=none --entitlements "$ent_tmp" "$app_new" 2>&1)" &&
      codesign --verify --strict "$app_new" >/dev/null 2>&1; then
      rm -f "$ent_tmp"
      ent_tmp=""
      return 0
    fi
  else
    if sign_err="$(codesign --force --sign "$sign_id" --options runtime --timestamp=none "$app_new" 2>&1)" &&
      codesign --verify --strict "$app_new" >/dev/null 2>&1; then
      rm -f "$ent_tmp"
      ent_tmp=""
      return 0
    fi
  fi
  rm -f "$ent_tmp"
  ent_tmp=""
  if [ "${FATFISH_REQUIRE_CODESIGN_PRESERVE:-0}" = 1 ] && [ "$had_cert_sig" = 1 ]; then
    die "could not re-sign with $prev_label (unlock your login keychain and retry so macOS keeps permissions); $app_dest left unchanged"
  fi
  # Best-effort fallback for fresh installs / unlocked-free CLI runs: restore the intact bundle.
  rm -rf "$app_new"
  cp -R "$dir/fatfish.app" "$app_new" || die "copy failed; $app_dest left unchanged"
  command -v xattr >/dev/null 2>&1 && xattr -dr com.apple.quarantine "$app_new" >/dev/null 2>&1 || true
}

# A macOS release carries the window app. Copy it beside the old one, move the
# existing bundle to a sibling .old backup, swap the new bundle in, and roll back
# on failure so no crash/error leaves the user without fatfish.app.
if [ -d "$dir/fatfish.app" ]; then
  apps="${FATFISH_APP_DIR:-$HOME/Applications}"
  mkdir -p "$apps"
  app_dest="$apps/fatfish.app"
  app_new="$apps/.fatfish.app.new"
  app_old="$apps/.fatfish.app.old"
  rm -rf "$app_new" "$app_old"
  if ! cp -R "$dir/fatfish.app" "$app_new"; then
    rm -rf "$app_new"
    app_new=""
    die "copy failed; $app_dest left unchanged"
  fi
  # Strip any quarantine attribute so macOS App Translocation never moves the bundle away from TCC.
  command -v xattr >/dev/null 2>&1 && xattr -dr com.apple.quarantine "$app_new" >/dev/null 2>&1 || true
  preserve_macos_codesign
  if [ -e "$app_dest" ]; then
    if ! mv "$app_dest" "$app_old"; then
      rm -rf "$app_new"
      app_new=""
      die "could not stage backup; $app_dest left unchanged"
    fi
  fi
  if ! mv "$app_new" "$app_dest"; then
    if [ -e "$app_old" ]; then
      mv "$app_old" "$app_dest" 2>/dev/null || true
    fi
    rm -rf "$app_new"
    app_new=""
    die "could not replace $app_dest; restored previous version"
  fi
  app_new=""
  rm -rf "$app_old"
  # Register real app bundles with LaunchServices so Spotlight, Launchpad, and the Dock icon refresh right away.
  if [ -x "$app_dest/Contents/MacOS/fatfish" ]; then
    lsreg="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
    [ -x "$lsreg" ] && "$lsreg" -f "$app_dest" >/dev/null 2>&1 || true
  fi
  echo "Installed $app_dest"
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
