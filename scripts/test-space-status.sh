#!/bin/sh
# JS status-path test (scripts/test-space-status.mjs), run by scripts/check.sh.
# Node is not a check.sh prerequisite, so skip without it like the ORT check does.
set -eu
cd "$(dirname "$0")/.."
if ! command -v node >/dev/null 2>&1; then
  echo "test-space-status: node not found, skipping JS status test"
  exit 0
fi
node scripts/test-space-status.mjs
