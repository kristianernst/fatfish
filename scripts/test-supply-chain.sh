#!/bin/sh
# Offline test of scripts/supply-chain.sh tool lookup (BRA-215) and of the
# no-network guard it runs first (BRA-220). Fake cargo / cargo-deny /
# cargo-audit log which copy ran; no network, no real cargo tools (the guard
# needs rg). Usage: sh scripts/test-supply-chain.sh [path/to/supply-chain.sh]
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
# supply-chain.sh runs the no-network guard, which needs the real rg; the
# runs' PATH is fake, so link it in (rg may live outside /usr/bin, e.g. macOS).
if ! rg_bin="$(command -v rg)"; then
  echo "test-supply-chain: rg (ripgrep) not found; the no-network guard needs it." >&2
  exit 2
fi
ln -s "$rg_bin" "$tmp/path/rg"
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
# The no-network guard ran (on this repo) and passed.
expect override "^no-network: ok\$" "$tmp/out"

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
ln -s "$rg_bin" "$tmp/nocargo/rg"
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

# 6. no-network guard (BRA-220) on throwaway trees. guard CASE WANT FILE
#    TEXT: put TEXT in FILE of a fresh tree (src/owner_ui/html.rs always
#    holds the allowed listener) and expect exit WANT.
guard_script="$(dirname "$script")/no-network.sh"
guard() {
  rm -rf "$tmp/tree"
  mkdir -p "$tmp/tree/src/owner_ui"
  printf 'use std::net::TcpListener;\nfn f() { TcpListener::bind(("127.0.0.1", 0)); }\n' \
    >"$tmp/tree/src/owner_ui/html.rs"
  mkdir -p "$(dirname "$tmp/tree/$3")"
  printf '%s\n' "$4" >>"$tmp/tree/$3"
  status=0
  sh "$guard_script" "$tmp/tree" >"$tmp/out" 2>"$tmp/err" || status=$?
  if [ "$status" -eq "$2" ]; then
    echo "ok   guard-$1: exit $2"
  else
    echo "FAIL guard-$1: exit $status, want $2" >&2
    sed 's/^/  err: /' "$tmp/err" >&2
    fails=$((fails + 1))
  fi
}
guard clean 0 src/lib.rs 'fn main() { std::process::Command::new("cc"); }'
guard target 0 target/x.rs 'use std::net::TcpStream;'
guard vendor 0 vendor/x.rs 'use std::net::TcpStream;'
guard tcp-stream 1 src/lib.rs 'fn f() { std::net::TcpStream::connect("10.0.0.1:80"); }'
guard udp 1 tests/t.rs 'use std::net::UdpSocket;'
guard to-socket-addrs 1 build.rs 'use std::net::ToSocketAddrs;'
guard tokio-net 1 src/lib.rs 'use tokio::net::TcpStream;'
guard listener-elsewhere 1 src/x.rs 'use std::net::TcpListener;'
guard allowlist-other 1 src/owner_ui/html.rs 'use std::net::UdpSocket;'
guard allowlist-ipaddr 1 src/owner_ui/html.rs 'use std::net::IpAddr;'
for tool in curl wget nc ssh scp; do
  guard "cmd-$tool" 1 src/lib.rs "fn f() { Command::new(\"$tool\"); }"
done
guard cmd-path 1 src/lib.rs 'fn f() { Command::new("/usr/bin/curl"); }'
guard cmd-multiline 1 src/lib.rs "$(printf 'fn f() {\n    Command::new(\n        "wget",\n    );\n}')"
guard cmd-ncat 0 src/lib.rs 'fn f() { Command::new("ncat-not-nc"); }'
# The guard runs before cargo-deny: a hit stops supply-chain.sh there.
mkdir -p "$tmp/repo/scripts" "$tmp/repo/src"
cp "$script" "$tmp/repo/scripts/supply-chain.sh"
cp "$guard_script" "$tmp/repo/scripts/no-network.sh"
echo 'fn f() { Command::new("curl"); }' >"$tmp/repo/src/lib.rs"
: >"$log"
if (env HOME="$run_home" PATH="$run_path" FATFISH_CARGO_TOOLS="$tmp/override" \
  sh "$tmp/repo/scripts/supply-chain.sh") >"$tmp/out" 2>"$tmp/err"; then
  echo "FAIL guard-gate: supply-chain.sh exited 0 with a guard hit" >&2
  fails=$((fails + 1))
elif [ -s "$log" ]; then
  echo "FAIL guard-gate: cargo tools ran after a guard hit" >&2
  fails=$((fails + 1))
else
  echo "ok   guard-gate: supply-chain.sh stops at the guard"
fi

if [ "$fails" -ne 0 ]; then
  echo "test-supply-chain: $fails failure(s)" >&2
  exit 1
fi
echo "test-supply-chain: ok"
