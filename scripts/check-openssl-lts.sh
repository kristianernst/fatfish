#!/bin/sh
# BRA-211: openssl-src must stay on the OpenSSL 3.5 LTS line (crate 300.5.x =
# OpenSSL 3.5.x). SQLCipher crypto via openssl-sys vendored only; not TLS.
# Offline: reads Cargo.lock only. check.sh and supply-chain.sh both run this.
set -eu
cd "$(dirname "$0")/.."

lock="${1:-Cargo.lock}"
if [ ! -f "$lock" ]; then
  echo "openssl-lts: $lock not found" >&2
  exit 2
fi

# First "version = ..." line after name = "openssl-src" in that package stanza.
version="$(
  sed -n '/^name = "openssl-src"$/,/^\[/{
    /^version = "/{
      s/^version = "\([^"]*\)"/\1/
      p
      q
    }
  }' "$lock"
)"

if [ -z "$version" ]; then
  echo "openssl-lts: openssl-src not found in $lock (BRA-211)" >&2
  exit 1
fi

case "$version" in
  300.5.*)
    ;;
  *)
    echo "openssl-lts: openssl-src $version is not the OpenSSL 3.5 LTS line (need 300.5.x; BRA-211)" >&2
    exit 1
    ;;
esac

echo "openssl-lts: ok openssl-src $version (OpenSSL 3.5 LTS)"
