#!/bin/sh
# Offline test of scripts/supply-chain.sh tool lookup (BRA-215). Fake
# cargo / cargo-deny / cargo-audit log which copy ran; no network, no
# real tools. Usage: sh scripts/test-supply-chain.sh [path/to/supply-chain.sh]
set -eu
cd "$(dirname "$0")/.."
script="${1:-scripts/supply-chain.sh}"
case "$script" in /*) ;; *) script="$PWD/$script" ;; esac
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
log="$tmp/log"
fails=0

# fake DIR NAME...: each NAME prints "NAME fake $*", logs
# "NAME@DIR CARGO=$CARGO args=$*" (CARGO=<unset> if unset) and exits 0.
fake() {
  dir="$1"
  shift
  mkdir -p "$dir"
  for name in "$@"; do
    printf '#!/bin/sh\necho "%s fake $*"\necho "%s@%s CARGO=${CARGO-<unset>} args=$*" >>"%s"\n' \
      "$name" "$name" "$dir" "$log" >"$dir/$name"
    chmod +x "$dir/$name"
  done
}

# run CASE [DIR]: run the script from DIR (default: repo root) with fake
# HOME and PATH ($run_home, $run_path); FATFISH_CARGO_TOOLS, CARGO from env.
run_home="$tmp/home"
run_path="$tmp/path:/usr/bin:/bin"
run() {
  : >"$log"
  if ! (cd "${2:-.}" && env HOME="$run_home" PATH="$run_path" \
    sh "$script") >"$tmp/out" 2>"$tmp/err"; then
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

# Cases set CARGO themselves; never inherit the caller's.
unset CARGO
home_bin="$tmp/home/.cargo/bin"
fake "$home_bin" cargo cargo-deny cargo-audit
fake "$tmp/path" cargo cargo-deny cargo-audit
# The override dir also carries a cargo: it must not shadow rustup's.
fake "$tmp/override" cargo cargo-deny cargo-audit

# The checks themselves (not the --version calls) must run from the right copy.
deny_args="args=deny --locked check advisories bans licenses sources\$"
audit_args="args=audit --deny warnings\$"

# 1. FATFISH_CARGO_TOOLS beats ~/.cargo/bin and PATH for the tools;
#    cargo stays ~/.cargo/bin's.
FATFISH_CARGO_TOOLS="$tmp/override" run override
expect override "^cargo-deny@$tmp/override CARGO=$home_bin/cargo $deny_args" "$log"
expect override "^cargo-audit@$tmp/override CARGO=$home_bin/cargo $audit_args" "$log"
# The version line names the binary that ran.
expect override "^supply-chain: cargo-deny fake --version ($tmp/override/cargo-deny)\$" "$tmp/out"
expect override "^supply-chain: cargo-audit fake --version ($tmp/override/cargo-audit)\$" "$tmp/out"

# 2. Unset: ~/.cargo/bin beats PATH.
unset FATFISH_CARGO_TOOLS
run default
expect default "^cargo-deny@$home_bin .* $deny_args" "$log"
expect default "^cargo-audit@$home_bin .* $audit_args" "$log"

# 3. A relative FATFISH_CARGO_TOOLS is taken from the caller's cwd.
FATFISH_CARGO_TOOLS=override run relative "$tmp"
expect relative "^cargo-deny@$tmp/override .* $deny_args" "$log"
expect relative "^cargo-audit@$tmp/override .* $audit_args" "$log"
# From /, the resolved path is /tmp/..., not //tmp/....
FATFISH_CARGO_TOOLS="${tmp#/}/override" run relative-root /
expect relative-root "^supply-chain: cargo-deny fake --version ($tmp/override/cargo-deny)\$" "$tmp/out"
expect relative-root "^supply-chain: cargo-audit fake --version ($tmp/override/cargo-audit)\$" "$tmp/out"
unset FATFISH_CARGO_TOOLS

# 4. No cargo anywhere (no ~/.cargo/bin, PATH without /usr/bin): CARGO is
#    left as the caller had it, never exported empty. The override dir's
#    cargo is not used.
mkdir -p "$tmp/nocargo"
for tool in sh dirname sed; do
  ln -s "$(command -v "$tool")" "$tmp/nocargo/$tool"
done
run_home="$tmp/nohome"
run_path="$tmp/nocargo"
if PATH="$run_path" command -v cargo >/dev/null 2>&1; then
  echo "FAIL no-cargo: cargo on $run_path" >&2
  fails=$((fails + 1))
fi
export FATFISH_CARGO_TOOLS="$tmp/override"
run no-cargo
expect no-cargo "^cargo-deny@$tmp/override CARGO=<unset> $deny_args" "$log"
expect no-cargo "^cargo-audit@$tmp/override CARGO=<unset> $audit_args" "$log"
export CARGO=/inherited/cargo
run no-cargo-inherited
expect no-cargo-inherited "^cargo-deny@$tmp/override CARGO=/inherited/cargo $deny_args" "$log"
expect no-cargo-inherited "^cargo-audit@$tmp/override CARGO=/inherited/cargo $audit_args" "$log"
unset CARGO FATFISH_CARGO_TOOLS
run_home="$tmp/home"
run_path="$tmp/path:/usr/bin:/bin"

# 5. No cargo-audit anywhere: WARNING on stderr, still exit 0.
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
