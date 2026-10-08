#!/bin/sh
# Offline test of scripts/supply-chain.sh tool lookup (BRA-215). Fake
# cargo / cargo-deny / cargo-audit log which copy ran; no network, no
# real tools. Usage: sh scripts/test-supply-chain.sh [path/to/supply-chain.sh]
set -eu
cd "$(dirname "$0")/.."
script="${1:-scripts/supply-chain.sh}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
log="$tmp/log"
fails=0

# fake DIR NAME...: each NAME prints "NAME fake", logs
# "NAME@DIR CARGO=$CARGO" and exits 0.
fake() {
  dir="$1"
  shift
  mkdir -p "$dir"
  for name in "$@"; do
    printf '#!/bin/sh\necho "%s fake"\necho "%s@%s CARGO=${CARGO:-}" >>"%s"\n' \
      "$name" "$name" "$dir" "$log" >"$dir/$name"
    chmod +x "$dir/$name"
  done
}

# run CASE: run the script with fake HOME and PATH; FATFISH_CARGO_TOOLS from env.
run() {
  : >"$log"
  if ! env HOME="$tmp/home" PATH="$tmp/path:/usr/bin:/bin" \
    sh "$script" >"$tmp/out" 2>"$tmp/err"; then
    echo "FAIL $1: script exited non-zero" >&2
    sed 's/^/  err: /' "$tmp/err" >&2
    fails=$((fails + 1))
  fi
}

# expect CASE PATTERN FILE: FILE must contain a line matching PATTERN.
expect() {
  if grep -q -- "$2" "$3"; then
    echo "ok   $1: $2"
  else
    echo "FAIL $1: no '$2' in $(basename "$3")" >&2
    sed 's/^/  log: /' "$log" >&2
    fails=$((fails + 1))
  fi
}

home_bin="$tmp/home/.cargo/bin"
fake "$home_bin" cargo cargo-deny cargo-audit
fake "$tmp/path" cargo cargo-deny cargo-audit
# The override dir also carries a cargo: it must not shadow rustup's.
fake "$tmp/override" cargo cargo-deny cargo-audit

# 1. FATFISH_CARGO_TOOLS beats ~/.cargo/bin and PATH for the tools;
#    cargo stays ~/.cargo/bin's.
FATFISH_CARGO_TOOLS="$tmp/override" run override
expect override "^cargo-deny@$tmp/override CARGO=$home_bin/cargo\$" "$log"
expect override "^cargo-audit@$tmp/override CARGO=$home_bin/cargo\$" "$log"
# The version line names the binary that ran.
expect override "^supply-chain: cargo-deny fake ($tmp/override/cargo-deny)\$" "$tmp/out"
expect override "^supply-chain: cargo-audit fake ($tmp/override/cargo-audit)\$" "$tmp/out"

# 2. Unset: ~/.cargo/bin beats PATH.
unset FATFISH_CARGO_TOOLS
run default
expect default "^cargo-deny@$home_bin " "$log"
expect default "^cargo-audit@$home_bin " "$log"

# 3. No cargo-audit anywhere: WARNING on stderr, still exit 0.
rm "$home_bin/cargo-audit" "$tmp/path/cargo-audit" "$tmp/override/cargo-audit"
FATFISH_CARGO_TOOLS="$tmp/override" run no-audit
expect no-audit "^WARNING: supply-chain: cargo-audit not found" "$tmp/err"
if grep -q "cargo-audit not found" "$tmp/out"; then
  echo "FAIL no-audit: skip note on stdout" >&2
  fails=$((fails + 1))
fi

if [ "$fails" -ne 0 ]; then
  echo "test-supply-chain: $fails failure(s)" >&2
  exit 1
fi
echo "test-supply-chain: ok"
