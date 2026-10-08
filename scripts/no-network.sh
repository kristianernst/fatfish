#!/bin/sh
# No-network source guard (BRA-220). fatfish is local-only: what it captures
# never leaves the machine over the network. deny.toml bans the network
# crates; this guard covers what crate bans cannot see, in the Rust sources
# (everything rg finds as Rust, minus target/ and vendor/):
#   - std::net / tokio::net / TcpStream / TcpListener / UdpSocket /
#     ToSocketAddrs / libc::{socket,connect,sendto,getaddrinfo} / AF_INET(6),
#     anywhere;
#   - any string literal whose first word is curl, wget, nc, ssh or scp (bare
#     name or a path ending in it): Command::new("curl"), let t = "curl",
#     "sh" "-c" "curl ..." would bypass the crate bans by shelling out.
#   - include!/include_str!/include_bytes! (BRA-223): they pull in files the
#     Rust scan does not see. include! (code) of anything but a "*.rs"
#     literal fails. include_str!/include_bytes! must name a "path" literal
#     whose file does not contain the word curl, wget, nc, ssh or scp.
# One exception: src/owner_ui/html.rs may use std::net::TcpListener (the
# owner UI spike server), every bind there must be called directly as
# bind( (no fn pointer, turbofish or space), and every bind( must be to
# 127.0.0.1. Nothing else there.
#
# rg runs with --no-ignore --hidden --no-config: no .ignore / .rgignore /
# .gitignore / rg config can hide a file.
#
# The match is lexical, so a comment naming one of these also fails: reword
# it. To allow a new socket use, open a ticket and get a ruling first.
#
# Offline; needs only sh and rg. Run first by scripts/check.sh and by
# scripts/supply-chain.sh.
# Usage: sh scripts/no-network.sh [repo-root]   (default: this repo)
# Exit: 0 clean, 1 on any hit, 2 if rg is missing or fails.
set -eu
if [ $# -gt 0 ]; then
  cd "$1"
else
  cd "$(dirname "$0")/.."
fi
if ! command -v rg >/dev/null 2>&1; then
  echo "no-network: ripgrep (rg) is required: brew install ripgrep / apt install ripgrep" >&2
  exit 2
fi

allow=src/owner_ui/html.rs
fails=0

# scan WHAT RG-ARGS...: run rg over the Rust sources; any match is a failure.
scan() {
  what="$1"
  shift
  status=0
  out="$(rg --no-config --no-ignore --hidden --no-heading --line-number \
    --color never --type rust --glob '!/target/' --glob '!/vendor/' "$@")" ||
    status=$?
  case "$status" in
    0)
      echo "no-network: FAIL $what" >&2
      printf '%s\n' "$out" | while IFS= read -r line; do echo "  $line" >&2; done
      fails=$((fails + 1))
      ;;
    1) ;;
    *)
      echo "no-network: rg failed (exit $status) on: $what" >&2
      exit 2
      ;;
  esac
}

# allowed WHAT OK-RE RG-ARGS...: rg -o RG-ARGS over $allow; each match
# (LINE:TEXT) must match OK-RE, else a failure. rg exit 1 is "no match".
allowed() {
  what="$1"
  ok="$2"
  shift 2
  status=0
  out="$(rg --no-config --line-number --only-matching --color never "$@" \
    "$allow")" || status=$?
  case "$status" in
    0) ;;
    1) return 0 ;;
    *)
      echo "no-network: rg failed (exit $status) on: $what" >&2
      exit 2
      ;;
  esac
  status=0
  out="$(printf '%s\n' "$out" | rg --no-config -v -e "$ok")" || status=$?
  case "$status" in
    0)
      echo "no-network: FAIL $what" >&2
      printf '%s\n' "$out" | while IFS= read -r line; do echo "  $allow:$line" >&2; done
      fails=$((fails + 1))
      ;;
    1) ;;
    *)
      echo "no-network: rg failed (exit $status) on: $what" >&2
      exit 2
      ;;
  esac
}

net='\b(std::net|tokio::net|TcpStream|TcpListener|UdpSocket|ToSocketAddrs|libc::(socket|connect|sendto|getaddrinfo)|AF_INET6?)\b'
scan "socket API outside $allow" --glob "!/$allow" -e "$net" .
if [ -f "$allow" ]; then
  # In the allowlisted file: TcpListener only. List every socket token
  # (std::net::TcpListener as one token), then drop the TcpListener ones;
  # whatever is left (UdpSocket, std::net::IpAddr, std::net::*, ...) fails.
  allowed "socket API other than TcpListener in $allow" \
    '^[0-9]+:(std::net::)?TcpListener$' -e "\bstd::net::TcpListener\b|$net"
  # Loopback only: each bind( up to its first ")" must start with
  # ("127.0.0.1", or "127.0.0.1:. ("0.0.0.0", 0), a variable, ... fail.
  allowed "bind to other than 127.0.0.1 in $allow" \
    '^[0-9]+:bind\(\(?"127\.0\.0\.1[":]' -e '\bbind\([^)]*'
  # So every bind must be a direct bind( call, or the check above misses it:
  # let b = TcpListener::bind; b(("0.0.0.0", p)), bind::<..>(..), bind (..).
  allowed "bind not called directly in $allow" '^[0-9]+:bind\($' -e '\bbind\b.?'
fi
# A string literal whose first word is a network tool (optionally a path
# ending in it): "curl", "/usr/bin/curl -s ..", r#"wget"#. "ncat-not-nc" is
# fine. Lexical: a closing quote followed by one of these names also hits.
scan "network tool in a string literal" \
  -e '"\s*(?:[^"\s]*/)?(?:curl|wget|nc|ssh|scp)(?:\.exe)?(?:[\s"\\]|$)' .

# include!/include_str!/include_bytes! (up to the first closing bracket) in
# the Rust sources. include! must be of a "*.rs" literal. include_str! and
# include_bytes! must be of a "path" literal (relative to the file using it)
# naming a file that does not contain a network tool's name as a word: that
# text is a string literal too, e.g. fed to sh -c.
status=0
incs="$(rg --no-config --no-ignore --hidden --no-heading --line-number \
  --only-matching --color never --type rust --glob '!/target/' \
  --glob '!/vendor/' -e '\binclude(_str|_bytes)?\s*!\s*[(\[{][^)\]}]*' .)" ||
  status=$?
case "$status" in
  0 | 1) ;;
  *)
    echo "no-network: rg failed (exit $status) on: include" >&2
    exit 2
    ;;
esac
bad=""
while IFS= read -r hit; do
  [ -n "$hit" ] || continue
  file="${hit%%:*}"
  call="${hit#*:*:}"
  path="$(printf '%s\n' "$call" |
    sed -n 's/^[^"]*[(\[{][[:space:]]*"\([^"]*\)"[[:space:]]*$/\1/p')"
  case "$path" in
    /*) target="$path" ;;
    *) target="$(dirname "$file")/$path" ;;
  esac
  ok=no
  case "$call" in
    include_*)
      if [ -n "$path" ] && [ -f "$target" ]; then
        status=0
        rg --no-config -q -w -e 'curl|wget|nc|ssh|scp' "$target" || status=$?
        case "$status" in
          0) ;;
          1) ok=yes ;;
          *)
            echo "no-network: rg failed (exit $status) on: $target" >&2
            exit 2
            ;;
        esac
      fi
      ;;
    *) case "$path" in *?.rs) ok=yes ;; esac ;;
  esac
  if [ "$ok" = no ]; then
    bad="$bad  $hit
"
  fi
done <<EOF
$incs
EOF
if [ -n "$bad" ]; then
  echo "no-network: FAIL include! of other than a \"*.rs\" literal, or include_str!/include_bytes! of a missing file or one naming a network tool" >&2
  printf '%s' "$bad" >&2
  fails=$((fails + 1))
fi

if [ "$fails" -ne 0 ]; then
  echo "no-network: $fails check(s) failed (BRA-220: fatfish never uses the network)." >&2
  exit 1
fi
echo "no-network: ok"
