#!/bin/sh
# Supply-chain gate: cargo-deny (deny.toml: advisories, bans, licenses,
# sources), then cargo-audit (RustSec) when installed. BRA-209 / BRA-210.
#
# Not part of check.sh: it fetches the RustSec advisory DB (network) and
# needs tools that check.sh does not.
#
# Install (versions used for the BRA-209 audit):
#   cargo install --locked cargo-deny@0.20.2 cargo-audit@0.22.2
# or into a separate root, then point FATFISH_CARGO_TOOLS at its bin/:
#   cargo install --locked --root /path/tools cargo-deny@0.20.2 cargo-audit@0.22.2
#
# Tool lookup: $FATFISH_CARGO_TOOLS, /workspace/lars-cargo-tools/bin,
# ~/.cargo/bin, then PATH. cargo-deny is required; cargo-audit is skipped
# with a note if it is missing.
# Exit: 0 clean (warnings allowed, e.g. duplicates); non-zero on any
# advisory, license, source or ban error, or if cargo-deny is missing.
set -eu
cd "$(dirname "$0")/.."

for dir in "${FATFISH_CARGO_TOOLS:-}" /workspace/lars-cargo-tools/bin "$HOME/.cargo/bin"; do
  if [ -n "$dir" ] && [ -d "$dir" ]; then
    PATH="$dir:$PATH"
  fi
done
# rustup's cargo must win over an older distro cargo (see CONTRIBUTING).
PATH="$HOME/.cargo/bin:$PATH"
export PATH

if ! command -v cargo-deny >/dev/null 2>&1; then
  echo "supply-chain: cargo-deny not found." >&2
  echo "  cargo install --locked cargo-deny@0.20.2 cargo-audit@0.22.2" >&2
  echo "  (or set FATFISH_CARGO_TOOLS to a directory containing cargo-deny)" >&2
  exit 2
fi

echo "supply-chain: $(cargo-deny --version)"
cargo deny --locked check advisories bans licenses sources

if command -v cargo-audit >/dev/null 2>&1; then
  echo "supply-chain: $(cargo-audit --version 2>/dev/null | sed 's/^cargo-audit-audit/cargo-audit/')"
  cargo audit --deny warnings
else
  echo "supply-chain: cargo-audit not found; skipped (cargo-deny already covered advisories)."
fi
echo "supply-chain: ok"
