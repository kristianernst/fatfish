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

mkdir -p target/sqlcipher-test
[ -f "$tarball" ] || curl -fsSL --retry 3 -o "$tarball" "$url"
[ "$(shasum -a 256 "$tarball" | cut -d ' ' -f 1)" = "$expected" ] || {
  echo "BLOCKED: SQLCipher source checksum mismatch" >&2
  exit 2
}
work=$(mktemp -d "${TMPDIR:-/tmp}/vendor-sqlcipher.XXXXXX")
trap 'rm -rf "$work"' EXIT
tar xzf "$tarball" -C "$work"
source=$work/sqlcipher-$version
(cd "$source" && ./configure --disable-tcl > configure.log && make sqlite3.c > build.log)
[ "$(shasum -a 256 "$source/sqlite3.c" | cut -d ' ' -f 1)" = "$amalgamation" ] || {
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
