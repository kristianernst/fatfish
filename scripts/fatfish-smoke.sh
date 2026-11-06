#!/bin/sh
# fatfish smoke (BRA-189), in the order George ruled on 2026-10-08: version,
# status before init, init, empty status, note, feed-git on a synthetic temp
# repo, live status, context, search, then forget (--id, --feeder note and
# --all, each dry run checked against the real forget). Everything lives in a
# temp dir with made-up content: it never reads your fatfish home or a real
# repo, and nothing touches the network. fatfish must be on PATH.
# Usage: PATH="<dir with fatfish>:$PATH" sh scripts/fatfish-smoke.sh
set -eu
feed="$(cd "$(dirname "$0")" && pwd)/feed-git.sh"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/fatfish-smoke.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
export FATFISH_HOME="$tmp/home" LC_ALL=C
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=Synthetic GIT_AUTHOR_EMAIL=synthetic@example.invalid
export GIT_COMMITTER_NAME=Synthetic GIT_COMMITTER_EMAIL=synthetic@example.invalid

fail() {
  echo "fatfish smoke: FAIL $*" >&2
  exit 1
}
# expect CODE CMD...: run CMD with stdout in $out; fail unless it exits CODE.
expect() {
  want=$1
  shift
  code=0
  out=$("$@" 2>"$tmp/err") || code=$?
  [ "$code" -eq "$want" ] || fail "$* exited $code, want $want: $out $(cat "$tmp/err")"
}
has() {
  case "$out" in *"$1"*) ;; *) fail "no $1 in: $out" ;; esac
}
# count KEY: the number after "KEY": in $out.
count() {
  printf '%s\n' "$out" | sed -n "s/.*\"$1\":\([0-9]*\).*/\1/p"
}
# forget N ARGS...: a dry run, then the real forget; both must count N items.
forget() {
  n=$1
  shift
  expect 0 fatfish forget "$@" --dry-run --json
  would="$(count would_forget) $(count would_forget_gaps)"
  [ "$1" = --all ] && set -- "$@" --yes
  expect 0 fatfish forget "$@" --json
  [ "$(count forgotten) $(count forgotten_gaps)" = "$would" ] ||
    fail "forget $* gave $out, the dry run said $would"
  [ "$would" = "$n 0" ] || fail "forget $* matched $would, want $n 0"
}

expect 0 fatfish version --json
has '"ok":true'
expect 2 fatfish status --json
has '"code":"not_initialized"'
expect 0 fatfish init --json
has '"ok":true'
expect 0 fatfish status --json
has '"continuity":null'
has '"sources":[]'

expect 0 fatfish source enable notes
expect 0 fatfish source enable git

expect 0 fatfish ingest --feeder note --ref smoke-release --locator smoke-repo \
  --text "Release checklist drafted: tag, notes, smoke run"
has '"status":"ok"'

repo="$tmp/smoke-repo"
git init -q "$repo"
for message in "Add release checklist to the docs" \
  "Fix flaky clock test: use a manual clock" "Rename the snippet helper"; do
  git -C "$repo" commit -q --allow-empty -m "$message"
done
sha=$(git -C "$repo" rev-parse HEAD~1)
short=$(git -C "$repo" rev-parse --short=7 HEAD~1)
expect 0 sh -c 'cd "$1" && sh "$2"' sh "$repo" "$feed"
[ "$(printf '%s\n' "$out" | grep -c '"status":"ok"')" -eq 3 ] || fail "feed-git: $out"
expect 0 sh -c 'cd "$1" && sh "$2"' sh "$repo" "$feed"
[ "$(printf '%s\n' "$out" | grep -c '"status":"dup"')" -eq 3 ] || fail "feed-git again: $out"

expect 0 fatfish status --json
has '"continuity":"healthy"'
has '"id":"git","label":"Git","state":"live","detail":"1 repo"'
has '"id":"note","label":"Notes","state":"live"'

expect 0 fatfish context "flaky clock test" --budget 800
has "fatfish context for: flaky clock test ("
has "- [git $short] Fix flaky clock test: use a manual clock"

expect 0 fatfish search flaky clock --json
has "\"feeder\":\"git\",\"ref\":\"$sha\",\"locator\":\"smoke-repo\""
id=$(printf '%s\n' "$out" | sed -n 's/^{"v":1,"id":"\([^"]*\)".*/\1/p')
[ -n "$id" ] || fail "no id in: $out"

forget 1 --id "$id"
forget 1 --feeder note
forget 2 --all
expect 0 fatfish recent --json
[ -z "$out" ] || fail "left after forget --all: $out"
echo "fatfish smoke: PASS"
