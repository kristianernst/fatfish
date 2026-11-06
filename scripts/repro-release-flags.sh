# BRA-203: env for a bit-reproducible release build on this machine.
# Sourced by scripts/package.sh and scripts/repro-release.sh. Not a standalone
# script. Sets SOURCE_DATE_EPOCH from HEAD's committer time, and remaps the
# checkout, CARGO_HOME, and CARGO_TARGET_DIR out of Rust panic paths via
# RUSTFLAGS. OpenSSL's "built on" string also follows SOURCE_DATE_EPOCH.
#
# Do not put checkout-specific -ffile-prefix-map into CFLAGS: OpenSSL records
# the full compiler command in libcrypto ("compiler: cc ..."), so tree-a vs
# tree-b remaps would themselves become a hash diff.
#
# OpenSSL still embeds ENGINESDIR/MODULESDIR as absolute paths under
# CARGO_TARGET_DIR (Configure --prefix). Two builds only match when that
# absolute target dir is the same; scripts/repro-release.sh uses one fixed
# target dir for both runs. See docs/design/reproducible-release.md.
#
# Expected callers: already `cd` to the repo root; `set -eu` is fine.

# Commit time in UTC seconds. A preset SOURCE_DATE_EPOCH wins and needs no git.
# Outside a checkout, fail clearly rather than falling back to wall-clock time
# (that would break reproducibility under package.sh's set -e).
if [ -z "${SOURCE_DATE_EPOCH:-}" ]; then
  if _epoch="$(git log -1 --pretty=%ct 2>/dev/null)" && [ -n "$_epoch" ]; then
    SOURCE_DATE_EPOCH="$_epoch"
    export SOURCE_DATE_EPOCH
  else
    echo "package: set SOURCE_DATE_EPOCH or run inside a git checkout" >&2
    unset _epoch
    exit 2
  fi
  unset _epoch
fi

_cargo_home="${CARGO_HOME:-${HOME}/.cargo}"
_target_dir="${CARGO_TARGET_DIR:-$PWD/target}"
# Resolve to absolute paths so remaps match what rustc records.
_root="$PWD"
case "$_cargo_home" in
  /*) ;;
  *) _cargo_home="$PWD/$_cargo_home" ;;
esac
case "$_target_dir" in
  /*) ;;
  *) _target_dir="$PWD/$_target_dir" ;;
esac

# Remap absolute prefixes out of DWARF / panic locations. Keep values stable
# across checkouts so two trees compare equal.
_repro_rustflags="--remap-path-prefix=${_root}=/fatfish"
_repro_rustflags="${_repro_rustflags} --remap-path-prefix=${_cargo_home}=/cargo-home"
_repro_rustflags="${_repro_rustflags} --remap-path-prefix=${_target_dir}=/target"

# Append, don't clobber a caller's RUSTFLAGS.
if [ -n "${RUSTFLAGS:-}" ]; then
  RUSTFLAGS="${RUSTFLAGS} ${_repro_rustflags}"
else
  RUSTFLAGS="${_repro_rustflags}"
fi
export RUSTFLAGS

unset _cargo_home _target_dir _root _repro_rustflags
