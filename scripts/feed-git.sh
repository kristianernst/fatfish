#!/bin/sh
# Feed the current repo's commits from the last 30 days into fatfish as
# feeder git (BRA-189): one ingest line per commit, with the full message
# as text, the commit sha as ref, the repo folder name as locator and the
# committer date, in UTC, as captured (BRA-238). Oldest commits go first, so
# recent lists the newest commit first.
# Merge commits are skipped. Options go to fatfish ingest (--json,
# --home DIR, --wait SECS). A re-run stores nothing new: every line comes
# back as a dup. If git log can't read the history, nothing from that
# log is stored. The script records a git coverage gap and exits with
# git's error. A busy journal prints one line on stderr and the script
# still exits with git's error. A later run that only finds duplicates
# stores nothing new, so that gap stays open. Each batch is read in full
# before any of it is sent, so a git that fails partway stores nothing
# cut short.
# A tab in a message is escaped as \t in the JSON string, the way a newline
# is escaped as \n, so the stored message keeps the tab (BRA-243).
# A batch over 8 MiB is refused whole (batch_too_large, ingest exit 1) and
# nothing in it is stored. feed-git then resends that batch in chunks of
# 100 commits, oldest first, the same order as the batch. A chunk that is
# still too large is skipped: stderr gets one line
# `feed-git: N commits not stored: chunk still over 8 MiB` (N is how many
# commits were in that chunk), nothing in the chunk is stored, and feed-git
# goes on to the next chunk and later batches. The script exits 1. The
# refused call itself is not printed. Any other ingest failure is unchanged:
# exit 1 is remembered and the script goes on; any other code exits then.
# fatfish still prints text on a terminal and JSON into a pipe.
# Usage: cd <repo> && sh feed-git.sh [ingest options]
set -eu
export LC_ALL=C
since=30.days.ago
top=$(git rev-parse --show-toplevel)
repo=$(basename "$top" | tr -d '\001-\037\177' | sed 's/[\\"]/\\&/g')
total=$(git rev-list --count --no-merges --since="$since" HEAD)
# Before any mktemp. Empty names are skipped, so rm is a no-op until one exists.
buf=
gaperr=
batch=
chunk=
out=
err=
trap 'rm -f ${buf:+"$buf"} ${gaperr:+"$gaperr"} ${batch:+"$batch"} ${chunk:+"$chunk"} ${out:+"$out"} ${err:+"$err"}' EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
buf=$(mktemp "${TMPDIR:-/tmp}/feed-git.XXXXXX")
gaperr=$(mktemp "${TMPDIR:-/tmp}/feed-git.XXXXXX")
batch=$(mktemp "${TMPDIR:-/tmp}/feed-git.XXXXXX")
chunk=$(mktemp "${TMPDIR:-/tmp}/feed-git.XXXXXX")
out=$(mktemp "${TMPDIR:-/tmp}/feed-git.XXXXXX")
err=$(mktemp "${TMPDIR:-/tmp}/feed-git.XXXXXX")
rs=$(printf '\036')
tab=$(printf '\t')
left=$total
code=0

# Ingest the JSON lines in $1 with the script's fatfish options. Sets
# ingest_code and too_big. A batch_too_large refusal is not printed.
send() {
  _file=$1
  shift
  _json=0
  for _arg in "$@"; do
    [ "$_arg" = --json ] && _json=1
  done
  ingest_code=0
  too_big=0
  : >"$out"
  : >"$err"
  # A terminal gets fatfish's text straight through, unless --json asked
  # for the JSON lines. A pipe is captured so a refusal can be dropped.
  if [ -t 1 ] && [ "$_json" -eq 0 ]; then
    fatfish ingest "$@" <"$_file" 2>"$err" || ingest_code=$?
  else
    fatfish ingest "$@" <"$_file" >"$out" 2>"$err" || ingest_code=$?
  fi
  if grep -F -q 'Nothing stored: over 500 lines or 8 MiB' "$err" \
    || grep -F -q '"code":"batch_too_large"' "$out"
  then
    too_big=1
    return 0
  fi
  if [ ! -t 1 ] || [ "$_json" -eq 1 ]; then
    cat "$out"
  fi
  cat "$err" >&2
}

# fatfish ingest takes at most 500 lines per call: the oldest 500 left, each time.
while :; do
  skip=0
  [ "$left" -le 500 ] || skip=$((left - 500))
  TZ=UTC0 git -c log.showSignature=false log -z --no-merges --since="$since" \
    --reverse --skip="$skip" --max-count=$((left - skip)) \
    --date='format-local:%Y-%m-%dT%H:%M:%SZ' --format='%H %cd %B' >"$buf" || {
    git_status=$?
    printf '%s\n' '{"v":1,"feeder":"git","gap":true}' |
      fatfish ingest "$@" >/dev/null 2>"$gaperr" || {
      if [ $? -eq 3 ]; then
        echo "Gap not recorded: the journal is busy. fatfish status won't show this failure." >&2
      else
        cat "$gaperr" >&2
      fi
    }
    exit "$git_status"
  }
  # Literal tab: sed '\t' is not portable in a pattern. \ and " are escaped
  # first, so the \ added for \n and \t is not escaped again.
  tr -d '\001-\010\013-\037' <"$buf" | tr '\n\000' "$rs\n" |
    sed -e 's/[\\"]/\\&/g' -e "s/$rs*\$//" -e "s/$rs/\\\\n/g" -e "s/$tab/\\\\t/g" |
    while IFS= read -r line; do
      rest="${line#* }"
      printf '{"v":1,"feeder":"git","text":"%s","ref":"%s","locator":"%s","captured":"%s"}\n' \
        "${rest#* }" "${line%% *}" "$repo" "${rest%% *}"
    done >"$batch"
  send "$batch" "$@"
  if [ "$too_big" -eq 1 ]; then
    start=1
    while :; do
      sed -n "${start},$((start + 99))p" "$batch" >"$chunk"
      [ -s "$chunk" ] || break
      send "$chunk" "$@"
      if [ "$too_big" -eq 1 ]; then
        n=$(wc -l <"$chunk")
        n=${n##* }
        printf 'feed-git: %s commits not stored: chunk still over 8 MiB\n' "$n" >&2
        code=1
      elif [ "$ingest_code" -ne 0 ]; then
        code=$ingest_code
        [ "$code" -eq 1 ] || exit "$code"
      fi
      start=$((start + 100))
    done
  elif [ "$ingest_code" -ne 0 ]; then
    code=$ingest_code
    [ "$code" -eq 1 ] || exit "$code"
  fi
  left=$skip
  [ "$left" -gt 0 ] || break
done
exit "$code"
