#!/bin/sh
# Feed the current directory's repo. Prefer `fatfish feed-git <repo>`,
# which works from any directory. Options (--json, --home, --wait) pass through.
set -eu
exec fatfish feed-git "$@" .
