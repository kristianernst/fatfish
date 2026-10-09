#!/bin/sh
# Feed the current repo's commits from the last 30 days into fatfish as
# feeder git (BRA-189): one ingest line per commit, with the full message
# as text, the commit sha as ref and the repo folder name as locator.
# Merge commits are skipped. Options go to fatfish ingest (--json,
# --home DIR, --wait SECS). A re-run stores nothing new: every line comes
# back as a dup. If git can't read the history, nothing is stored and the
# script exits with git's error.
# Usage: cd <repo> && sh feed-git.sh [ingest options]
set -eu
export LC_ALL=C
since=30.days.ago
top=$(git rev-parse --show-toplevel)
repo=$(basename "$top" | sed 's/[\\"]/\\&/g')
total=$(git rev-list --count --no-merges --since="$since" HEAD)
rs=$(printf '\036')
skip=0
code=0
# fatfish ingest takes at most 500 lines per call.
while :; do
  git -c log.showSignature=false log -z --no-merges --since="$since" \
    --skip="$skip" --max-count=500 --format='%H %B' |
    tr -d '\001-\010\013-\037' | tr '\t\n\000' " $rs\n" |
    sed -e 's/[\\"]/\\&/g' -e "s/$rs*\$//" -e "s/$rs/\\\\n/g" |
    while IFS= read -r line; do
      printf '{"v":1,"feeder":"git","text":"%s","ref":"%s","locator":"%s"}\n' \
        "${line#* }" "${line%% *}" "$repo"
    done | fatfish ingest "$@" || {
    code=$?
    [ "$code" -eq 1 ] || exit "$code"
  }
  skip=$((skip + 500))
  [ "$skip" -lt "$total" ] || break
done
exit "$code"
