#!/bin/sh
# Feed the current repo's commits from the last 30 days into fatfish as
# feeder git (BRA-189): one ingest line per commit, with the full message
# as text, the commit sha as ref, the repo folder name as locator and the
# committer date, in UTC, as captured (BRA-238). Oldest commits go first, so
# recent lists the newest commit first.
# Merge commits are skipped. Options go to fatfish ingest (--json,
# --home DIR, --wait SECS). A re-run stores nothing new: every line comes
# back as a dup. If git can't read the history, nothing is stored and the
# script exits with git's error; each batch is read in full before any of
# it is sent, so a git that fails partway stores nothing cut short.
# A batch over 8 MiB is refused whole (batch_too_large, ingest exit 1): none
# of its commits are stored, later batches still go, and the script exits 1.
# Usage: cd <repo> && sh feed-git.sh [ingest options]
set -eu
export LC_ALL=C
since=30.days.ago
top=$(git rev-parse --show-toplevel)
repo=$(basename "$top" | tr -d '\001-\037\177' | sed 's/[\\"]/\\&/g')
total=$(git rev-list --count --no-merges --since="$since" HEAD)
buf=$(mktemp "${TMPDIR:-/tmp}/feed-git.XXXXXX")
trap 'rm -f "$buf"' EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
rs=$(printf '\036')
left=$total
code=0
# fatfish ingest takes at most 500 lines per call: the oldest 500 left, each time.
while :; do
  skip=0
  [ "$left" -le 500 ] || skip=$((left - 500))
  TZ=UTC0 git -c log.showSignature=false log -z --no-merges --since="$since" \
    --reverse --skip="$skip" --max-count=$((left - skip)) \
    --date='format-local:%Y-%m-%dT%H:%M:%SZ' --format='%H %cd %B' >"$buf" || exit $?
  tr -d '\001-\010\013-\037' <"$buf" | tr '\t\n\000' " $rs\n" |
    sed -e 's/[\\"]/\\&/g' -e "s/$rs*\$//" -e "s/$rs/\\\\n/g" |
    while IFS= read -r line; do
      rest="${line#* }"
      printf '{"v":1,"feeder":"git","text":"%s","ref":"%s","locator":"%s","captured":"%s"}\n' \
        "${rest#* }" "${line%% *}" "$repo" "${rest%% *}"
    done | fatfish ingest "$@" || {
    code=$?
    [ "$code" -eq 1 ] || exit "$code"
  }
  left=$skip
  [ "$left" -gt 0 ] || break
done
exit "$code"
