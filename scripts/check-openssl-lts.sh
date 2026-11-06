#!/bin/sh
# BRA-211: openssl-src must stay on the OpenSSL 3.5 LTS line (crate 300.5.x =
# OpenSSL 3.5.x). SQLCipher crypto via openssl-sys vendored only; not TLS.
# Offline: reads Cargo.lock only. check.sh and supply-chain.sh both run this.
# Every openssl-src package stanza is checked; more than one stanza fails
# (a second version must not hide behind the first).
set -eu
cd "$(dirname "$0")/.."

lock="${1:-Cargo.lock}"
if [ ! -f "$lock" ]; then
  echo "openssl-lts: $lock not found" >&2
  exit 2
fi

# Every "version = ..." that follows a name = "openssl-src" line in its stanza.
# Cargo.lock package blocks are [[package]] ... until the next [[.
versions="$(
  sed -n '/^name = "openssl-src"$/{
    n
    /^version = "/{
      s/^version = "\([^"]*\)"/\1/
      p
    }
  }' "$lock"
)"

if [ -z "$versions" ]; then
  echo "openssl-lts: openssl-src not found in $lock (BRA-211)" >&2
  exit 1
fi

count=0
bad=0
for version in $versions; do
  count=$((count + 1))
  case "$version" in
    300.5.*)
      ;;
    *)
      echo "openssl-lts: openssl-src $version is not the OpenSSL 3.5 LTS line (need 300.5.x; BRA-211)" >&2
      bad=1
      ;;
  esac
done

if [ "$count" -ne 1 ]; then
  echo "openssl-lts: expected exactly one openssl-src in $lock, found $count: $(echo $versions | tr '\n' ' ') (BRA-211)" >&2
  exit 1
fi

if [ "$bad" -ne 0 ]; then
  exit 1
fi

echo "openssl-lts: ok openssl-src $versions (OpenSSL 3.5 LTS)"
