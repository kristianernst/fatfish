#!/bin/sh
# BRA-203: build the release binaries twice from clean checkouts and compare
# sha256. Exit 0 when fatfish (and fatfish-walker on Linux) match; exit 1 with
# the differing files listed. Not part of check.sh: a cold pair of builds is
# several minutes.
#
# Usage: sh scripts/repro-release.sh
# Env:
#   REPRO_WORKDIR  scratch dir. Default: a mktemp dir this script owns and
#                  removes on exit. If set: must not exist, or be an empty
#                  directory (refuses exit 2 otherwise; never rm -rf a
#                  user-supplied non-empty path). Target dir is always
#                  $REPRO_WORKDIR/target (not separately user-settable).
#   CARGO_HOME     shared registry (default: ~/.cargo); remapped in flags
set -eu
cd "$(dirname "$0")/.."
root="$PWD"
commit="$(git rev-parse HEAD)"

case "$(uname -s)/$(uname -m)" in
  Linux/x86_64) bins="fatfish fatfish-walker" ;;
  Darwin/arm64)
    echo "repro-release: macOS arm64 is not checked here (no Mac runner in this lane)." >&2
    echo "repro-release: refusing rather than claiming a match. See docs/design/reproducible-release.md." >&2
    exit 2
    ;;
  *)
    echo "repro-release: no release target for $(uname -s) $(uname -m)" >&2
    exit 2
    ;;
esac

# Workdir: prefer a script-owned mktemp. Never rm -rf a user-supplied path.
workdir_owned=0
if [ -n "${REPRO_WORKDIR:-}" ]; then
  workdir="$REPRO_WORKDIR"
  if [ -e "$workdir" ]; then
    if [ ! -d "$workdir" ]; then
      echo "repro-release: REPRO_WORKDIR exists and is not a directory: $workdir" >&2
      exit 2
    fi
    # Any entry (including hidden) means non-empty: refuse.
    if [ -n "$(ls -A "$workdir" 2>/dev/null || true)" ]; then
      echo "repro-release: REPRO_WORKDIR is not empty: $workdir (refusing to delete its contents)" >&2
      exit 2
    fi
  else
    mkdir -p "$workdir"
  fi
else
  workdir="$(mktemp -d "${TMPDIR:-/tmp}/fatfish-repro.XXXXXX")"
  workdir_owned=1
fi

# One absolute target dir for both builds so OpenSSL ENGINESDIR/MODULESDIR match.
# Always under workdir (not a separate user knobs), so the workdir guard covers it.
target_dir="$workdir/target"
out_dir="$workdir/out"
mkdir -p "$out_dir"

cleanup() {
  if [ "$workdir_owned" -eq 1 ]; then
    rm -rf "$workdir"
  else
    # User-supplied empty dir: only remove what this script created.
    rm -rf "$workdir/tree-a" "$workdir/tree-b" "$workdir/target" "$workdir/out"
  fi
}
trap cleanup EXIT

echo "repro-release: commit $commit"
echo "repro-release: workdir $workdir"
start_ts="$(date +%s)"

# Two clean trees at different paths, same commit. Prefer a local reference
# clone so vendor/ and history are cheap.
clone_one() {
  dest="$1"
  git clone --quiet --reference "$root" --dissociate "$root" "$dest"
  git -C "$dest" checkout --quiet "$commit"
}

clone_one "$workdir/tree-a"
clone_one "$workdir/tree-b"

build_one() {
  tree="$1"
  label="$2"
  rm -rf "$target_dir"
  mkdir -p "$target_dir"
  (
    cd "$tree"
    export CARGO_TARGET_DIR="$target_dir"
    # Fresh flags per tree so the checkout remap points at this tree's path.
    # shellcheck disable=SC1091
    . "$root/scripts/repro-release-flags.sh"
    echo "repro-release: build $label at $(date -u +%Y-%m-%dT%H:%M:%SZ) SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH"
    cargo build --release --locked --bin fatfish
    case "$bins" in
      *fatfish-walker*) cargo build --release --locked -p fatfish-walker ;;
    esac
  )
  for b in $bins; do
    cp -a "$target_dir/release/$b" "$out_dir/$label-$b"
  done
}

build_one "$workdir/tree-a" a
# Wall clock moves between builds so a leaked __DATE__/__TIME__ would show up.
sleep 2
build_one "$workdir/tree-b" b

sha_cmd="sha256sum"
command -v sha256sum >/dev/null 2>&1 || sha_cmd="shasum -a 256"

fail=0
echo "repro-release: hashes"
for b in $bins; do
  ha="$($sha_cmd <"$out_dir/a-$b" | awk '{print $1}')"
  hb="$($sha_cmd <"$out_dir/b-$b" | awk '{print $1}')"
  echo "  $b a=$ha"
  echo "  $b b=$hb"
  if [ "$ha" = "$hb" ]; then
    echo "  $b: match"
  else
    echo "  $b: DIFFER" >&2
    fail=1
  fi
done

end_ts="$(date +%s)"
echo "repro-release: elapsed $((end_ts - start_ts))s"

if [ "$fail" -ne 0 ]; then
  echo "repro-release: binaries differ. See docs/design/reproducible-release.md." >&2
  exit 1
fi
echo "repro-release: ok"
exit 0
