#!/bin/sh
# Offline-ish harness for scripts/unshare-smoke.sh (BRA-220c).
# Checks: parse (sh -n / dash -n), non-Linux skip, missing-unshare fail-closed,
# and on real Linux runs the smoke once. Usage: sh scripts/test-unshare-smoke.sh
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

tmp="$(mktemp -d)"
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

  # 4. Real Linux smoke (builds fatfish once).
  export PATH="${HOME}/.cargo/bin:${PATH}"
  export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/workspace/target-lars-220c}"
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
