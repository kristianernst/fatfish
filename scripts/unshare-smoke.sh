#!/bin/sh
# BRA-220(c): runtime no-network smoke for the shipped fatfish CLI on Linux.
# Under unshare -rn (no network namespace), CLI output must be byte-identical
# to a normal run. Optional strace asserts no non-loopback / non-AF_UNIX
# connect(). Darwin and other OSes skip (exit 0) so check.sh stays green.
# Usage: sh scripts/unshare-smoke.sh
set -eu
cd "$(dirname "$0")/.."

if [ "$(uname -s)" != Linux ]; then
  echo "unshare-smoke: skip (not Linux)"
  exit 0
fi

if ! command -v unshare >/dev/null 2>&1; then
  echo "unshare-smoke: unshare is required on Linux (util-linux)." >&2
  exit 2
fi

# Prefer an explicit target dir so this never races another agent's target/.
target_dir="${CARGO_TARGET_DIR:-/workspace/target-lars-220c}"
export CARGO_TARGET_DIR="$target_dir"
export PATH="${HOME}/.cargo/bin:${PATH}"

echo "unshare-smoke: cargo build --locked --bin fatfish (CARGO_TARGET_DIR=$CARGO_TARGET_DIR)"
cargo build --locked --bin fatfish
bin="$CARGO_TARGET_DIR/debug/fatfish"
if [ ! -x "$bin" ]; then
  echo "unshare-smoke: missing built binary: $bin" >&2
  exit 2
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# Capture stdout+stderr+exit for CMD. Writes $1.out $1.err $1.ec
run_capture() {
  name="$1"
  shift
  set +e
  "$@" >"$tmp/$name.out" 2>"$tmp/$name.err"
  ec=$?
  set -e
  printf '%s\n' "$ec" >"$tmp/$name.ec"
}

# Compare plain vs unshare -rn for one CLI invocation (remaining args).
cmp_unshare() {
  label="$1"
  shift
  run_capture "plain-$label" "$bin" "$@"
  run_capture "ns-$label" unshare -rn "$bin" "$@"
  if ! cmp -s "$tmp/plain-$label.out" "$tmp/ns-$label.out"; then
    echo "unshare-smoke: FAIL stdout differs for: fatfish $*" >&2
    diff -u "$tmp/plain-$label.out" "$tmp/ns-$label.out" >&2 || true
    exit 1
  fi
  if ! cmp -s "$tmp/plain-$label.err" "$tmp/ns-$label.err"; then
    echo "unshare-smoke: FAIL stderr differs for: fatfish $*" >&2
    diff -u "$tmp/plain-$label.err" "$tmp/ns-$label.err" >&2 || true
    exit 1
  fi
  if ! cmp -s "$tmp/plain-$label.ec" "$tmp/ns-$label.ec"; then
    echo "unshare-smoke: FAIL exit differs for: fatfish $* (plain=$(cat "$tmp/plain-$label.ec") unshare=$(cat "$tmp/ns-$label.ec"))" >&2
    exit 1
  fi
  echo "unshare-smoke: identical: fatfish $*"
}

# Deterministic, no-journal commands.
cmp_unshare version version --json
cmp_unshare help --help
cmp_unshare status-help status --help

# Optional strace: no connect to non-loopback / non-AF_UNIX.
if command -v strace >/dev/null 2>&1; then
  strace_log="$tmp/strace.log"
  # connectat is not available on every strace; connect covers AF_INET(6)/UNIX.
  set +e
  strace -f -e trace=connect -o "$strace_log" unshare -rn "$bin" version --json \
    >"$tmp/strace.out" 2>"$tmp/strace.err"
  st=$?
  set -e
  if [ "$st" -ne 0 ]; then
    echo "unshare-smoke: FAIL strace+unshare fatfish version --json exited $st" >&2
    sed 's/^/  stderr: /' "$tmp/strace.err" >&2
    exit 1
  fi
  # Every connect(...) line must be AF_UNIX or IPv4/IPv6 loopback.
  bad=0
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      *connect\(*) ;;
      *) continue ;;
    esac
    case "$line" in
      *sa_family=AF_UNIX*) continue ;;
      *127.0.0.1*) continue ;;
      *::1*) continue ;;
    esac
    echo "unshare-smoke: FAIL non-loopback / non-AF_UNIX connect under unshare -rn:" >&2
    echo "  $line" >&2
    bad=1
  done <"$strace_log"
  if [ "$bad" -ne 0 ]; then
    exit 1
  fi
  connects=0
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      *connect\(*) connects=$((connects + 1)) ;;
    esac
  done <"$strace_log"
  echo "unshare-smoke: strace connect lines=$connects (all loopback/AF_UNIX or none)"
else
  echo "unshare-smoke: strace not found; skipped connect check"
fi

echo "unshare-smoke: ok"
