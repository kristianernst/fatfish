#!/bin/sh
# Download ONNX Runtime 1.31.0 into DEST and check the pins in
# vendor/onnxruntime/PIN. Does not write into the repo. fatfish does
# not run this script and does not download a runtime.
# Usage: sh scripts/vendor-ort.sh DEST
set -eu
if [ $# -ne 1 ]; then
    echo "usage: sh scripts/vendor-ort.sh DEST" >&2
    exit 64
fi
dest=$1
mkdir -p "$dest"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
trap 'rm -rf "$tmp"; exit 130' INT
trap 'rm -rf "$tmp"; exit 143' TERM

check_sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        printf '%s  %s\n' "$1" "$2" | sha256sum -c -
    else
        printf '%s  %s\n' "$1" "$2" | shasum -a 256 -c -
    fi
}

# Microsoft's NuGet package. The GitHub release tarballs are gone.
curl -fsSL --proto '=https' -o "$tmp/ort.nupkg" \
    https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.31.0/microsoft.ml.onnxruntime.1.31.0.nupkg
check_sha256 7e35fdb4f5adb62f01e60798e2e5ed05108f5fbbe1cca03fbcc37903cf7c5e3b "$tmp/ort.nupkg"

take() {
    inner=$1
    out=$2
    pin=$3
    unzip -q -o "$tmp/ort.nupkg" "$inner" -d "$tmp"
    check_sha256 "$pin" "$tmp/$inner"
    cp "$tmp/$inner" "$dest/$out"
}

take runtimes/linux-x64/native/libonnxruntime.so libonnxruntime.so \
    469849977cb60744ea160927e1a3a0643fd4c55c0aff743251c6d293402e334e
take runtimes/osx-arm64/native/libonnxruntime.dylib libonnxruntime.dylib \
    83973572676032b4ba9418afed0b51f45599d35bb4e4628ca8ae1954c8362e31
