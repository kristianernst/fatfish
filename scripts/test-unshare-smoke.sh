#!/bin/sh
# Offline-ish harness for scripts/unshare-smoke.sh (BRA-220c).
# Checks: parse (sh -n / dash -n), exact loopback connect lines, non-Linux
# skip, missing-unshare fail-closed, user-namespace probe, strace-missing
# warning, and on real Linux runs the smoke once.
# Usage: sh scripts/test-unshare-smoke.sh
set -eu
cd "$(dirname "$0")/.."
script="$PWD/scripts/unshare-smoke.sh"
fails=0

ok() { echo "ok   $1"; }
fail() {
  echo "FAIL $1" >&2
  fails=$((fails + 1))
}

# 1. Parse.
if sh -n "$script"; then
  ok "sh -n unshare-smoke.sh"
else
  fail "sh -n unshare-smoke.sh"
fi
if command -v dash >/dev/null 2>&1; then
  if dash -n "$script"; then
    ok "dash -n unshare-smoke.sh"
  else
    fail "dash -n unshare-smoke.sh"
  fi
else
  echo "note: dash not found; skipped dash -n"
fi
if sh -n scripts/test-unshare-smoke.sh; then
  ok "sh -n test-unshare-smoke.sh"
else
  fail "sh -n test-unshare-smoke.sh"
fi

# Exact sin_addr / sin6_addr. Substring ::1 / 127.0.0.1 must not pass.
classify() {
  expect=$1
  label=$2
  line=$3
  if printf '%s\n' "$line" | sh "$script" --check-connect >/dev/null 2>&1; then
    ec=0
  else
    ec=$?
  fi
  if [ "$expect" = allow ] && [ "$ec" -eq 0 ]; then
    ok "connect allow $label"
  elif [ "$expect" = reject ] && [ "$ec" -ne 0 ]; then
    ok "connect reject $label"
  else
    fail "connect $expect $label (exit=$ec)"
  fi
}
classify allow '127.0.0.1' 'connect(5, {sa_family=AF_INET, sin_port=htons(9), sin_addr=inet_addr("127.0.0.1")}, 16) = 0'
classify allow '::1' 'connect(5, {sa_family=AF_INET6, sin6_port=htons(9), sin6_flowinfo=htonl(0), inet_pton(AF_INET6, "::1", &sin6_addr), sin6_scope_id=0}, 28) = 0'
classify allow 'AF_UNIX' 'connect(5, {sa_family=AF_UNIX, sun_path="/tmp/nope.sock"}, 17) = -1 ENOENT (No such file or directory)'
classify reject '127.0.0.10' 'connect(5, {sa_family=AF_INET, sin_port=htons(9), sin_addr=inet_addr("127.0.0.10")}, 16) = -1 ECONNREFUSED (Connection refused)'
classify reject '::1111' 'connect(5, {sa_family=AF_INET6, sin6_port=htons(9), sin6_flowinfo=htonl(0), inet_pton(AF_INET6, "::1111", &sin6_addr), sin6_scope_id=0}, 28) = -1 ENETUNREACH (Network is unreachable)'
classify reject 'fe80::1' 'connect(5, {sa_family=AF_INET6, sin6_port=htons(9), sin6_flowinfo=htonl(0), inet_pton(AF_INET6, "fe80::1", &sin6_addr), sin6_scope_id=if_nametoindex("enp0s3")}, 28) = -1 ETIMEDOUT (Connection timed out)'
classify reject '2606:4700:4700::1111' 'connect(5, {sa_family=AF_INET6, sin6_port=htons(9), sin6_flowinfo=htonl(0), inet_pton(AF_INET6, "2606:4700:4700::1111", &sin6_addr), sin6_scope_id=0}, 28) = -1 ENETUNREACH (Network is unreachable)'

tmp="$(mktemp -d "${TMPDIR:-/tmp}/test-unshare-smoke.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

# 2. Non-Linux: fake uname → skip exit 0.
mkdir -p "$tmp/bin"
cat >"$tmp/bin/uname" <<'U'
#!/bin/sh
echo Darwin
U
chmod +x "$tmp/bin/uname"
cat >"$tmp/bin/cargo" <<'C'
#!/bin/sh
echo "cargo should not run on Darwin skip" >&2
exit 99
C
chmod +x "$tmp/bin/cargo"
out="$tmp/darwin.out"
err="$tmp/darwin.err"
set +e
env PATH="$tmp/bin:/usr/bin:/bin" HOME="$tmp/home" \
  sh "$script" >"$out" 2>"$err"
ec=$?
set -e
if [ "$ec" -eq 0 ] && grep -q '^unshare-smoke: skip (not Linux)$' "$out"; then
  ok "non-Linux skip"
else
  fail "non-Linux skip (exit=$ec)"
  sed 's/^/  out: /' "$out" >&2
  sed 's/^/  err: /' "$err" >&2
fi

# 3. Linux without unshare: fail closed (curated PATH; /bin is merged usr/bin).
if [ "$(uname -s)" = Linux ]; then
  mkdir -p "$tmp/path"
  # Link only the builtins the early checks need; deliberately omit unshare.
  for c in sh uname mktemp rm mkdir cat printf cmp diff sed grep; do
    p="$(command -v "$c")" || continue
    ln -sf "$p" "$tmp/path/$c"
  done
  out="$tmp/miss.out"
  err="$tmp/miss.err"
  set +e
  env PATH="$tmp/path" HOME="$tmp/home" \
    sh "$script" >"$out" 2>"$err"
  ec=$?
  set -e
  if [ "$ec" -ne 0 ] && grep -q 'unshare is required' "$err"; then
    ok "missing-unshare fail-closed"
  else
    fail "missing-unshare fail-closed (exit=$ec)"
    sed 's/^/  out: /' "$out" >&2
    sed 's/^/  err: /' "$err" >&2
  fi

  # unshare exists, but user namespaces do not: say so, do not compare stdout.
  mkdir -p "$tmp/nsfail"
  ln -sf "$(command -v sh)" "$tmp/nsfail/sh"
  ln -sf "$(command -v uname)" "$tmp/nsfail/uname"
  cat >"$tmp/nsfail/unshare" <<'U'
#!/bin/sh
echo "unshare: Operation not permitted" >&2
exit 1
U
  chmod +x "$tmp/nsfail/unshare"
  out="$tmp/ns.out"
  err="$tmp/ns.err"
  set +e
  env PATH="$tmp/nsfail" HOME="$tmp/home" \
    sh "$script" >"$out" 2>"$err"
  ec=$?
  set -e
  if [ "$ec" -eq 2 ] && grep -q 'user namespaces unavailable' "$err" \
    && ! grep -q 'stdout differs' "$err"; then
    ok "user namespaces unavailable"
  else
    fail "user namespaces unavailable (exit=$ec)"
    sed 's/^/  out: /' "$out" >&2
    sed 's/^/  err: /' "$err" >&2
  fi

  # No strace on PATH: the connect check must warn, not pass silently.
  mkdir -p "$tmp/nostrace"
  for c in sh uname mktemp rm mkdir cat printf cmp diff sed grep chmod; do
    p="$(command -v "$c")" || continue
    ln -sf "$p" "$tmp/nostrace/$c"
  done
  cat >"$tmp/nostrace/unshare" <<'U'
#!/bin/sh
shift
"$@"
exit $?
U
  chmod +x "$tmp/nostrace/unshare"
  cat >"$tmp/nostrace/cargo" <<'C'
#!/bin/sh
mkdir -p "$CARGO_TARGET_DIR/debug"
cat >"$CARGO_TARGET_DIR/debug/fatfish" <<'F'
#!/bin/sh
echo ok
F
chmod +x "$CARGO_TARGET_DIR/debug/fatfish"
C
  chmod +x "$tmp/nostrace/cargo"
  out="$tmp/nostrace.out"
  err="$tmp/nostrace.err"
  set +e
  env PATH="$tmp/nostrace" HOME="$tmp/home" CARGO_TARGET_DIR="$tmp/nostrace-target" \
    sh "$script" >"$out" 2>"$err"
  ec=$?
  set -e
  if [ "$ec" -eq 0 ] && grep -q '^unshare-smoke: ok$' "$out" \
    && grep -q "connect check skipped because strace isn't installed" "$err"; then
    ok "strace-missing warns"
  else
    fail "strace-missing warns (exit=$ec)"
    sed 's/^/  out: /' "$out" >&2
    sed 's/^/  err: /' "$err" >&2
  fi

  # 4. Real Linux smoke (builds fatfish once). Honor CARGO_TARGET_DIR; the
  # script's own default is this repo's target/ when that variable is unset.
  export PATH="${HOME}/.cargo/bin:${PATH}"
  out="$tmp/real.out"
  err="$tmp/real.err"
  set +e
  sh "$script" >"$out" 2>"$err"
  ec=$?
  set -e
  if [ "$ec" -eq 0 ] && grep -q '^unshare-smoke: ok$' "$out"; then
    ok "linux unshare-smoke"
    grep '^unshare-smoke: identical:' "$out" || true
    grep '^unshare-smoke: strace' "$out" || true
    grep 'WARNING:' "$err" || true
    if [ -z "${CARGO_TARGET_DIR:-}" ]; then
      if grep -q "CARGO_TARGET_DIR=$PWD/target)" "$out"; then
        ok "default target dir is repo target/"
      else
        fail "default target dir is repo target/"
        grep 'CARGO_TARGET_DIR=' "$out" >&2 || true
      fi
    elif grep -q "CARGO_TARGET_DIR=$CARGO_TARGET_DIR)" "$out"; then
      ok "target dir honors CARGO_TARGET_DIR"
    else
      fail "target dir honors CARGO_TARGET_DIR"
      grep 'CARGO_TARGET_DIR=' "$out" >&2 || true
    fi
  else
    fail "linux unshare-smoke (exit=$ec)"
    sed 's/^/  out: /' "$out" >&2
    sed 's/^/  err: /' "$err" >&2
  fi
else
  echo "note: not Linux; skipped missing-unshare + real smoke"
fi

if [ "$fails" -ne 0 ]; then
  echo "test-unshare-smoke: $fails failure(s)" >&2
  exit 1
fi
echo "test-unshare-smoke: ok"
