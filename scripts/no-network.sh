#!/bin/sh
# No-network source guard (BRA-220). fatfish is local-only: what it captures
# never leaves the machine over the network. deny.toml bans the network
# crates; this guard covers what crate bans cannot see, in the Rust sources
# (everything rg finds as Rust, minus target/ and vendor/):
#   - std::net / tokio::net / TcpStream / TcpListener / UdpSocket /
#     ToSocketAddrs, anywhere;
#   - Command::new of curl, wget, nc, ssh or scp (bare name or a path ending
#     in it), which would bypass the crate bans by shelling out.
# One exception: src/owner_ui/html.rs may use std::net::TcpListener (the
# owner UI spike server; it binds 127.0.0.1 only). Nothing else there.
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
  echo "no-network: rg (ripgrep) not found." >&2
  exit 2
fi

allow=src/owner_ui/html.rs
fails=0

# scan WHAT RG-ARGS...: run rg over the Rust sources; any match is a failure.
scan() {
  what="$1"
  shift
  status=0
  out="$(rg --no-heading --line-number --color never --type rust \
    --glob '!/target/' --glob '!/vendor/' "$@")" || status=$?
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

net='\b(std::net|tokio::net|TcpStream|TcpListener|UdpSocket|ToSocketAddrs)\b'
scan "socket API outside $allow" --glob "!/$allow" -e "$net" .
if [ -f "$allow" ]; then
  # In the allowlisted file: TcpListener only. List every socket token
  # (std::net::TcpListener as one token), then drop the TcpListener ones;
  # whatever is left (UdpSocket, std::net::IpAddr, std::net::*, ...) fails.
  out="$(rg --line-number --only-matching --color never \
    -e "\bstd::net::TcpListener\b|$net" "$allow" |
    rg -v '^[0-9]+:(std::net::)?TcpListener$')" || true
  if [ -n "$out" ]; then
    echo "no-network: FAIL socket API other than TcpListener in $allow" >&2
    printf '%s\n' "$out" | while IFS= read -r line; do echo "  $allow:$line" >&2; done
    fails=$((fails + 1))
  fi
fi
# Command::new("curl"), Command::new("/usr/bin/curl"), r"..", across lines.
scan "network tool via Command::new" --multiline \
  -e 'Command::new\(\s*r?#*"(?:[^"]*/)?(?:curl|wget|nc|ssh|scp)(?:\.exe)?"' .

if [ "$fails" -ne 0 ]; then
  echo "no-network: $fails check(s) failed (BRA-220: fatfish never uses the network)." >&2
  exit 1
fi
echo "no-network: ok"
