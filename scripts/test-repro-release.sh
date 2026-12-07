#!/bin/sh
# Offline tests for BRA-203 P3s: repro-release workdir refuse, and
# repro-release-flags outside a git checkout. Does not run the multi-minute
# release builds. Usage: sh scripts/test-repro-release.sh
set -eu
cd "$(dirname "$0")/.."
root="$PWD"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/test-repro-release.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
fails=0

ok() { echo "ok   $1"; }
fail() {
  echo "FAIL $1: $2" >&2
  fails=$((fails + 1))
}

# --- (a) non-empty REPRO_WORKDIR is refused; contents survive ---
keep="$tmp/user-workdir"
mkdir -p "$keep"
echo "do-not-delete" >"$keep/precious.txt"
set +e
REPRO_WORKDIR="$keep" sh "$root/scripts/repro-release.sh" >"$tmp/out-workdir" 2>"$tmp/err-workdir"
ec=$?
set -e
# macOS arm64 refuses before the workdir guard (no Mac repro lane yet).
refusal='REPRO_WORKDIR is not empty'
[ "$(uname -s)" = Darwin ] && refusal='macOS arm64 is not checked here'
if [ "$ec" -eq 2 ] && grep -q "$refusal" "$tmp/err-workdir"; then
  ok "workdir-refuse: exit 2 with clear message"
else
  fail "workdir-refuse" "expected exit 2 and not-empty message, got exit $ec"
  sed 's/^/  err: /' "$tmp/err-workdir" >&2
fi
if [ -f "$keep/precious.txt" ] && [ "$(cat "$keep/precious.txt")" = "do-not-delete" ]; then
  ok "workdir-refuse: contents survived"
else
  fail "workdir-refuse-survive" "precious.txt missing or changed under $keep"
  ls -la "$keep" >&2 || true
fi

# Empty user workdir is accepted by the guard (we stop before the long build
# by not running further here). Probe the guard only: script would continue
# into clones, so skip a live empty-dir run.

# --- (b) flags outside git: fail without SOURCE_DATE_EPOCH, pass with it ---
nogit="$tmp/nogit"
mkdir -p "$nogit"
# Match $PWD after cd: macOS TMPDIR ends in /, which leaves a // in $tmp.
nogit="$(cd "$nogit" && pwd)"
# Minimal cwd so remaps have a root; no .git.
unset SOURCE_DATE_EPOCH || true
set +e
(
  cd "$nogit"
  set -eu
  # shellcheck disable=SC1091
  . "$root/scripts/repro-release-flags.sh"
) >"$tmp/out-flags-fail" 2>"$tmp/err-flags-fail"
ec=$?
set -e
if [ "$ec" -eq 2 ] && grep -q 'package: set SOURCE_DATE_EPOCH or run inside a git checkout' "$tmp/err-flags-fail"; then
  ok "flags-nogit: exit 2 with package message"
else
  fail "flags-nogit" "expected exit 2 and package message, got exit $ec"
  sed 's/^/  err: /' "$tmp/err-flags-fail" >&2
fi

set +e
(
  cd "$nogit"
  set -eu
  SOURCE_DATE_EPOCH=1700000000
  export SOURCE_DATE_EPOCH
  # shellcheck disable=SC1091
  . "$root/scripts/repro-release-flags.sh"
  # Prove the epoch stuck and RUSTFLAGS got remaps without needing git.
  [ "$SOURCE_DATE_EPOCH" = "1700000000" ]
  case "$RUSTFLAGS" in
    *"--remap-path-prefix=${nogit}=/fatfish"*) ;;
    *) echo "RUSTFLAGS missing checkout remap: $RUSTFLAGS" >&2; exit 1 ;;
  esac
) >"$tmp/out-flags-ok" 2>"$tmp/err-flags-ok"
ec=$?
set -e
if [ "$ec" -eq 0 ]; then
  ok "flags-nogit-epoch: preset SOURCE_DATE_EPOCH works without git"
else
  fail "flags-nogit-epoch" "expected exit 0 with SOURCE_DATE_EPOCH set, got $ec"
  sed 's/^/  err: /' "$tmp/err-flags-ok" >&2
fi

if [ "$fails" -ne 0 ]; then
  echo "test-repro-release: $fails failure(s)" >&2
  exit 1
fi
echo "test-repro-release: ok"
exit 0
