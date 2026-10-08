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
# One exception: src/owner_ui/html.rs may use std::net::TcpListener (the
# owner UI spike server), and every bind( there must be to 127.0.0.1.
# Nothing else there.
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
fi
# A string literal whose first word is a network tool (optionally a path
# ending in it): "curl", "/usr/bin/curl -s ..", r#"wget"#. "ncat-not-nc" is
# fine. Lexical: a closing quote followed by one of these names also hits.
scan "network tool in a string literal" \
  -e '"\s*(?:[^"\s]*/)?(?:curl|wget|nc|ssh|scp)(?:\.exe)?(?:[\s"\\]|$)' .

if [ "$fails" -ne 0 ]; then
  echo "no-network: $fails check(s) failed (BRA-220: fatfish never uses the network)." >&2
  exit 1
fi
echo "no-network: ok"
