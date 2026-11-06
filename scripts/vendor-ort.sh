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
tmp=$(mktemp -d "${TMPDIR:-/tmp}/vendor-ort.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
# macOS has shasum; Linux has sha256sum.
if command -v sha256sum >/dev/null 2>&1; then
    sha256_check() { sha256sum -c -; }
else
    sha256_check() { shasum -a 256 -c -; }
fi

fetch() {
    name=$1
    url=$2
    pin=$3
    inner=$4
    out=$5
    outpin=$6
    curl -fsSL -o "$tmp/$name.tgz" "$url"
    echo "$pin  $tmp/$name.tgz" | sha256_check
    tar -xzf "$tmp/$name.tgz" -C "$tmp"
    cp -L "$tmp/$inner" "$dest/$out"
    echo "$outpin  $dest/$out" | sha256_check
}

fetch linux \
    https://github.com/microsoft/onnxruntime/releases/download/v1.31.0/onnxruntime-linux-x64-1.31.0.tgz \
    cc5c72baf5ae5c8238a6841f0897227be2d02826b9cf98eaf02fdefaeeb03a57 \
    onnxruntime-linux-x64-1.31.0/lib/libonnxruntime.so.1.31.0 \
    libonnxruntime.so \
    469849977cb60744ea160927e1a3a0643fd4c55c0aff743251c6d293402e334e
fetch osx \
    https://github.com/microsoft/onnxruntime/releases/download/v1.31.0/onnxruntime-osx-arm64-1.31.0.tgz \
    1031b36dd3bdaa8d976a6130d9cf2a05e9be320b93ae804f8427b91dc3432afc \
    onnxruntime-osx-arm64-1.31.0/lib/libonnxruntime.1.31.0.dylib \
    libonnxruntime.dylib \
    2a50a63e7f41f8d4d551d3ee47248df3864f6540109fce8ad520ca3b51af4b70
