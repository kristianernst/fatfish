#!/bin/sh
# Regenerate vendor/sqlcipher-<pin>/{sqlite3.c,LICENSE.md} from the pinned tarball.
# --check regenerates into a temp dir and exits 2 unless the vendored files match.
set -eu
cd "$(dirname "$0")/.."

pin() {
  python3 -c 'import json,sys; v=json.load(open("native/sqlcipher-build.json"))
for k in sys.argv[1:]: v=v[k]
print(v)' "$@"
}
version=$(pin candidate_version)
url=$(pin tarball_url)
expected=$(pin tarball_sha256)
amalgamation=$(pin linked amalgamation_sha256)
vendor=vendor/sqlcipher-$version
tarball=target/sqlcipher-test/sqlcipher-$version.tar.gz

sha256_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d ' ' -f 1
  else
    shasum -a 256 "$1" | cut -d ' ' -f 1
  fi
}

mkdir -p target/sqlcipher-test
[ -f "$tarball" ] || curl -fsSL --proto '=https' --retry 3 -o "$tarball" "$url"
[ "$(sha256_file "$tarball")" = "$expected" ] || {
  echo "BLOCKED: SQLCipher source checksum mismatch" >&2
  exit 2
}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'rm -rf "$work"; exit 130' INT
trap 'rm -rf "$work"; exit 143' TERM
tar xzf "$tarball" -C "$work"
source=$work/sqlcipher-$version
(cd "$source" && ./configure --disable-tcl > configure.log && make sqlite3.c > build.log)
[ "$(sha256_file "$source/sqlite3.c")" = "$amalgamation" ] || {
  echo "BLOCKED: generated sqlite3.c does not match linked.amalgamation_sha256" >&2
  exit 2
}

if [ "${1:-}" = --check ]; then
  for file in sqlite3.c LICENSE.md; do
    cmp -s "$source/$file" "$vendor/$file" || {
      echo "BLOCKED: $vendor/$file does not match the pinned source" >&2
      exit 2
    }
  done
  echo "Verified $vendor/sqlite3.c sha256 $amalgamation"
else
  mkdir -p "$vendor"
  cp "$source/sqlite3.c" "$source/LICENSE.md" "$vendor/"
  echo "Vendored $vendor/sqlite3.c sha256 $amalgamation"
fi
