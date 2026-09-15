#!/bin/sh
# Build the pinned SQLCipher Community source for synthetic SP-03 probes.
# This is the build recipe; native/sqlcipher-build.json is the acceptance pin.
# The result is a probe artifact, not a reviewed release library.
set -eu
cd "$(dirname "$0")/.."

pin() {
  sed -n "s/.*\"$1\"[[:space:]]*:[[:space:]]*\"\([^\"]*\)\".*/\1/p" native/sqlcipher-build.json | head -1
}
version=$(pin candidate_version)
url=$(pin tarball_url)
expected=$(pin tarball_sha256)
test -n "$version" && test -n "$url" && test -n "$expected" || {
  echo "BLOCKED: incomplete source pin in native/sqlcipher-build.json" >&2
  exit 2
}

case "$(uname -s)" in
  Darwin)
    crypto=-DSQLCIPHER_CRYPTO_CC
    ldflags="-framework Security -framework CoreFoundation"
    library=libsqlite3.dylib
    ;;
  Linux)
    crypto=-DSQLCIPHER_CRYPTO_OPENSSL
    # Static, so the artifact hash covers the crypto provider. A dynamic
    # libcrypto would let a different OpenSSL build pass the same pin.
    ldflags=-l:libcrypto.a
    library=libsqlite3.so
    ;;
  *)
    echo "BLOCKED: unsupported host $(uname -s)" >&2
    exit 2
    ;;
esac

out=$(pwd)/target/sqlcipher
tarball=$out/sqlcipher-$version.tar.gz
source=$out/sqlcipher-$version
mkdir -p "$out"
[ -f "$tarball" ] || curl -fsSL --retry 3 -o "$tarball" "$url"
actual=$(shasum -a 256 "$tarball" | cut -d ' ' -f 1)
[ "$actual" = "$expected" ] || {
  echo "BLOCKED: tarball sha256 $actual does not match the pinned $expected" >&2
  echo "Verify the pinned commit from git before changing the pin." >&2
  exit 2
}

rm -rf "$source"
tar xzf "$tarball" -C "$out"
cd "$source"
# TEMP_STORE=3, OMIT_LOAD_EXTENSION and FTS5 are spec section 13 requirements.
./configure --with-tempstore=always --fts5 --disable-load-extension \
  --disable-static --disable-tcl \
  CFLAGS="-O2 $crypto -DSQLITE_HAS_CODEC -DSQLITE_EXTRA_INIT=sqlcipher_extra_init -DSQLITE_EXTRA_SHUTDOWN=sqlcipher_extra_shutdown" \
  LDFLAGS="$ldflags" > configure.log
make -j"$(getconf _NPROCESSORS_ONLN)" > build.log

if [ "$(uname -s)" = Darwin ] && [ "$#" -gt 0 ]; then
  codesign --force --sign "$1" --identifier org.fatfish.m1.sqlcipher \
    --options runtime --timestamp=none "$source/$library"
  codesign --verify --strict "$source/$library"
fi

printf '%s\n' "Built $source/$library. Record this hash under artifacts in the pin:"
shasum -a 256 "$source/$library"
printf '%s\n' "Then: cargo run --locked -- sqlcipher-inspect $source/$library"
