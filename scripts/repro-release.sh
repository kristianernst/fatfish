#!/bin/sh
# BRA-203: build the release binaries twice from clean checkouts and compare
# sha256. Exit 0 when fatfish (and fatfish-walker on Linux) match; exit 1 with
# the differing files listed. Not part of check.sh: a cold pair of builds is
# several minutes.
#
# Usage: sh scripts/repro-release.sh
# Env:
#   REPRO_WORKDIR  scratch dir (default: $TMPDIR/fatfish-repro-$$)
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

workdir="${REPRO_WORKDIR:-${TMPDIR:-/tmp}/fatfish-repro-$$}"
# One absolute target dir for both builds so OpenSSL ENGINESDIR/MODULESDIR match.
target_dir="$workdir/target"
out_dir="$workdir/out"
rm -rf "$workdir"
mkdir -p "$workdir" "$out_dir"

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
