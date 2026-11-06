#!/bin/sh
# BRA-220(c): runtime no-network smoke for the shipped fatfish CLI on Linux.
# Under unshare -rn (no network namespace), CLI output must be byte-identical
# to a normal run. strace asserts every connect() is AF_UNIX or exact loopback
# (sin_addr 127.0.0.1 / sin6_addr ::1). Missing strace warns and skips that
# check. If user namespaces are unavailable, exit before comparing output.
# Darwin and other OSes skip (exit 0) so check.sh stays green.
# Usage: sh scripts/unshare-smoke.sh
#        sh scripts/unshare-smoke.sh --check-connect   # strace lines on stdin
set -eu
cd "$(dirname "$0")/.."

# 0 when this connect() line is AF_UNIX or exact loopback. The address is the
# quoted sin_addr / sin6_addr value strace parsed, not a substring of the line.
connect_line_allowed() {
  line=$1
  case "$line" in
    *sa_family=AF_UNIX*) return 0 ;;
  esac
  v4=$(printf '%s\n' "$line" | sed -n 's/.*sin_addr=inet_addr("\([^"]*\)").*/\1/p')
  if [ -n "$v4" ]; then
    if [ "$v4" = "127.0.0.1" ]; then
      return 0
    fi
    return 1
  fi
  v6=$(printf '%s\n' "$line" | sed -n 's/.*inet_pton(AF_INET6, "\([^"]*\)", &sin6_addr).*/\1/p')
  if [ -n "$v6" ]; then
    if [ "$v6" = "::1" ]; then
      return 0
    fi
    return 1
  fi
  return 1
}

if [ "${1:-}" = "--check-connect" ]; then
  bad=0
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      *connect\(*) ;;
      *) continue ;;
    esac
    if ! connect_line_allowed "$line"; then
      bad=1
    fi
  done
  exit "$bad"
fi

if [ "$(uname -s)" != Linux ]; then
  echo "unshare-smoke: skip (not Linux)"
  exit 0
fi

if ! command -v unshare >/dev/null 2>&1; then
  echo "unshare-smoke: unshare is required on Linux (util-linux)." >&2
  exit 2
fi

if ! unshare -rn true >/dev/null 2>&1; then
  echo "unshare-smoke: user namespaces unavailable" >&2
  exit 2
fi

# CARGO_TARGET_DIR when set; otherwise cargo's target/ in this repo.
if [ -z "${CARGO_TARGET_DIR:-}" ]; then
  CARGO_TARGET_DIR="$PWD/target"
fi
export CARGO_TARGET_DIR
export PATH="${HOME}/.cargo/bin:${PATH}"

echo "unshare-smoke: cargo build --locked --bin fatfish (CARGO_TARGET_DIR=$CARGO_TARGET_DIR)"
cargo build --locked --bin fatfish
bin="$CARGO_TARGET_DIR/debug/fatfish"
if [ ! -x "$bin" ]; then
  echo "unshare-smoke: missing built binary: $bin" >&2
  exit 2
fi

tmp="$(mktemp -d "${TMPDIR:-/tmp}/unshare-smoke.XXXXXX")"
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
  # Every connect(...) line must be AF_UNIX or exact 127.0.0.1 / ::1.
  bad=0
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      *connect\(*) ;;
      *) continue ;;
    esac
    if ! connect_line_allowed "$line"; then
      echo "unshare-smoke: FAIL non-loopback / non-AF_UNIX connect under unshare -rn:" >&2
      echo "  $line" >&2
      bad=1
    fi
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
  echo "unshare-smoke: WARNING: connect check skipped because strace isn't installed" >&2
fi

echo "unshare-smoke: ok"
