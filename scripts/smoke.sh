#!/bin/sh
# End-to-end smoke test of a fatfish binary in a throwaway home (BRA-235).
# Usage: sh scripts/smoke.sh path/to/fatfish
# Runs init, ingest (stdin JSON), recent, search, status --json, context,
# forget --dry-run, forget and a second init, each in its own process, and
# prints PASS/FAIL per step. Exits 1 on the first failure. Never touches the
# real HOME: everything lives under a mktemp dir, removed on exit, and the
# real fatfish dirs are listed before and after to prove it.
set -eu
[ $# -eq 1 ] || {
  echo "usage: sh scripts/smoke.sh path/to/fatfish" >&2
  exit 64
}
case "$1" in
  */*) bin="$(cd "$(dirname "$1")" && pwd -P)/$(basename "$1")" ;;
  *) bin="$(command -v "$1" || :)" ;;
esac
[ -n "$bin" ] && [ -x "$bin" ] || {
  echo "smoke: not an executable: $1" >&2
  exit 64
}

# The real dirs fatfish would use without --home / FATFISH_HOME.
real_config="${XDG_CONFIG_HOME:-$HOME/.config}/fatfish"
real_data="${XDG_DATA_HOME:-$HOME/.local/share}/fatfish"
snapshot() {
  for d in "$real_config" "$real_data"; do
    ls -laR "$d" 2>&1 || :
  done
}
before="$(snapshot)"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/fatfish-smoke.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
trap 'exit 130' INT TERM
tmp="$(cd "$tmp" && pwd -P)" # macOS: /var is a symlink to /private/var
ff="$tmp/ff"
export HOME="$tmp/home"
export XDG_CONFIG_HOME="$tmp/home/.config" XDG_DATA_HOME="$tmp/home/.local/share"
export XDG_STATE_HOME="$tmp/home/.local/state" XDG_CACHE_HOME="$tmp/home/.cache"
export FATFISH_HOME="$ff"
# Anything fatfish or a library puts in the runtime dir lands here too, not
# in the session's real /run/user/<uid>.
export XDG_RUNTIME_DIR="$tmp/run"
mkdir -p "$HOME"
mkdir -m 700 "$tmp/run"
for d in "$ff" "$XDG_CONFIG_HOME/fatfish" "$XDG_DATA_HOME/fatfish"; do
  case "$d" in
    "$real_config" | "$real_config"/* | "$real_data" | "$real_data"/*)
      echo "smoke: refusing to run: $d is the real fatfish dir" >&2
      exit 1
      ;;
  esac
done

out="$tmp/out"
err="$tmp/err"
fail() {
  echo "FAIL $step: $*"
  sed 's/^/  stdout: /' "$out"
  sed 's/^/  stderr: /' "$err"
  exit 1
}
# run STEP ARGS...: fatfish --home $ff ARGS, stdin from $tmp/in; exit 0 required.
# Each PASS line lists the commands it ran (--home $ff left out).
run() {
  step="$1"
  shift
  cmds="${cmds:+$cmds; }fatfish $*"
  status=0
  "$bin" --home "$ff" "$@" <"$tmp/in" >"$out" 2>"$err" || status=$?
  [ "$status" -eq 0 ] || fail "fatfish $* exited $status"
}
has() { grep -q -- "$1" "$out" || fail "${2:-output} lacks $1"; }
lacks() { ! grep -q -- "$1" "$out" || fail "output still has $1"; }
nonempty() { [ -s "$out" ] || fail "no output"; }
pass() {
  echo "PASS $step: $cmds"
  cmds=""
}

token="smokequokka$$"
cmds=""
: >"$tmp/in"
echo "smoke: $bin in $tmp"

run init init --json
has '"ok":true'
has '"capture_enabled":false'
pass

run "source enable notes" source enable notes
has '"state":"enabled"'
pass

printf '{"v":1,"feeder":"note","text":"fatfish smoke note %s","ref":"smoke-%s","locator":"fatfish-smoke"}\n' \
  "$token" "$token" >"$tmp/in"
run ingest ingest --json
cmds="$cmds < $(cat "$tmp/in")"
has '"status":"ok"'
: >"$tmp/in"
pass

run recent recent --json
has "$token"
id="$(sed -n 's/.*"id":"\([^"]*\)".*/\1/p' "$out" | head -n 1)"
[ -n "$id" ] || fail "no id in recent JSON"
pass

run search search "$token" --json
has "$token"
has "\"id\":\"$id\""
pass

run "status --json" status --json
nonempty
if command -v python3 >/dev/null 2>&1; then
  python3 -m json.tool "$out" >/dev/null 2>"$err" || fail "not valid JSON"
fi
pass

run context context "$token"
nonempty
has "$token"
pass

run "forget --dry-run" forget --id "$id" --dry-run --json
has '"dry_run":true'
has '"would_forget":1'
run "forget --dry-run" search "$token" --json
has "$token" "search after the dry run"
pass

run forget forget --id "$id" --json
has '"forgotten":1'
# Zero hits is exit 1. Stdout stays empty; the hint is on stderr.
step="search after forget"
cmds="${cmds:+$cmds; }fatfish search $token --json"
status=0
"$bin" --home "$ff" search "$token" --json <"$tmp/in" >"$out" 2>"$err" || status=$?
[ "$status" -eq 1 ] || fail "search after forget exited $status"
[ ! -s "$out" ] || fail "search after forget wrote stdout"
lacks "$token"
run forget recent --json
lacks "$token"
pass

run "init again" init --json
has '"status":"already_initialized"'
has '"recovered":false'
pass

[ "$(snapshot)" = "$before" ] || {
  echo "FAIL real HOME: $real_config or $real_data changed"
  exit 1
}
echo "PASS real HOME unchanged ($real_config, $real_data)"
echo "smoke: all steps passed"
