#!/bin/sh
# Supply-chain check: the no-network source guard (scripts/no-network.sh,
# BRA-220), then cargo-deny (deny.toml: advisories, bans incl. the network
# crate bans, licenses, sources), then cargo-audit (RustSec) when installed.
# BRA-209 / BRA-210.
#
# Not part of check.sh: it fetches the RustSec advisory DB (network) and
# needs cargo-deny (and cargo-audit when installed). No workflow runs it.
# scripts/test-supply-chain.sh tests the tool lookup offline; check.sh runs that.
#
# Install (versions used for the BRA-209 audit):
#   cargo install --locked cargo-deny@0.20.2 cargo-audit@0.22.2
# or into a separate root, then point FATFISH_CARGO_TOOLS at its bin/:
#   cargo install --locked --root /path/tools cargo-deny@0.20.2 cargo-audit@0.22.2
#   FATFISH_CARGO_TOOLS=/path/tools/bin sh scripts/supply-chain.sh
#
# Tool lookup (cargo-deny, cargo-audit), first hit wins:
#   $FATFISH_CARGO_TOOLS, then ~/.cargo/bin, then PATH.
# A relative FATFISH_CARGO_TOOLS is taken from the directory you run in.
# There is no built-in tools dir; set FATFISH_CARGO_TOOLS for one.
# `cargo` itself is rustup's (~/.cargo/bin first in PATH); a cargo in
# $FATFISH_CARGO_TOOLS is never used. The tools run by absolute path, so
# cargo's own subcommand search cannot pick a different copy.
# cargo-deny is required; cargo-audit is skipped with a WARNING if missing.
# Exit: 0 clean (warnings allowed, e.g. duplicates); non-zero on a
# no-network guard hit, any advisory, license, source or ban error, or if
# cargo-deny is missing.
set -eu

# Resolve a relative FATFISH_CARGO_TOOLS from the caller's cwd, before the cd.
# ${PWD%/}: run from / gives /x, not //x.
tools_dir="${FATFISH_CARGO_TOOLS:-}"
case "$tools_dir" in
  "" | /*) ;;
  *) tools_dir="${PWD%/}/$tools_dir" ;;
esac
cd "$(dirname "$0")/.."

# Offline and cheap, so it runs first; needs rg. Fails before any cargo-deny.
sh scripts/no-network.sh
# BRA-211: openssl-src on OpenSSL 3.5 LTS (offline lock check).
sh scripts/check-openssl-lts.sh

# rustup's cargo must win over an older distro cargo (see CONTRIBUTING).
PATH="$HOME/.cargo/bin:$PATH"
export PATH
# No cargo found: leave CARGO alone rather than export it empty.
if cargo_bin="$(command -v cargo)"; then
  CARGO="$cargo_bin"
  export CARGO
fi

if [ -n "$tools_dir" ] && [ ! -d "$tools_dir" ]; then
  echo "WARNING: supply-chain: FATFISH_CARGO_TOOLS=$tools_dir is not a directory; ignored." >&2
  tools_dir=
fi

# find_tool NAME: print the path of the first executable NAME in lookup order.
find_tool() {
  for dir in "$tools_dir" "$HOME/.cargo/bin"; do
    if [ -n "$dir" ] && [ -f "$dir/$1" ] && [ -x "$dir/$1" ]; then
      echo "$dir/$1"
      return 0
    fi
  done
  command -v "$1" 2>/dev/null
}

if ! deny="$(find_tool cargo-deny)"; then
  echo "supply-chain: cargo-deny not found." >&2
  echo "  cargo install --locked cargo-deny@0.20.2 cargo-audit@0.22.2" >&2
  echo "  (or set FATFISH_CARGO_TOOLS to a directory containing cargo-deny)" >&2
  exit 2
fi

echo "supply-chain: $("$deny" --version) ($deny)"
# Same argv cargo would pass for `cargo deny ...`.
"$deny" deny --locked check advisories bans licenses sources

if audit="$(find_tool cargo-audit)"; then
  echo "supply-chain: $("$audit" --version 2>/dev/null | sed 's/^cargo-audit-audit/cargo-audit/') ($audit)"
  "$audit" audit --deny warnings
else
  echo "WARNING: supply-chain: cargo-audit not found; skipped (cargo-deny already covered advisories)." >&2
fi
echo "supply-chain: ok"
