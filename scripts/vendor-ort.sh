#!/bin/sh
# Refresh vendor/onnxruntime/libonnxruntime.so.
# ONNX Runtime 1.22.0 is the ABI ort 2.0.0-rc.10 binds. Cargo does not run
# this script. The fatfish binary does not download a runtime; it loads
# FATFISH_ORT_LIB, else vendor/onnxruntime/libonnxruntime.so next to the
# source tree, else libonnxruntime.so beside the executable.
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
url=https://github.com/microsoft/onnxruntime/releases/download/v1.22.0/onnxruntime-linux-x64-1.22.0.tgz
pin=8344d55f93d5bc5021ce342db50f62079daf39aaafb5d311a451846228be49b3
libpin=3da6146e14e7b8aaec625dde11d6114c7457c87a5f93d744897da8781e35c673
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsSL -o "$tmp/ort.tgz" "$url"
echo "$pin  $tmp/ort.tgz" | sha256sum -c -
tar -xzf "$tmp/ort.tgz" -C "$tmp"
cp -L "$tmp"/onnxruntime-linux-x64-1.22.0/lib/libonnxruntime.so.1.22.0 \
  "$root/vendor/onnxruntime/libonnxruntime.so"
echo "$libpin  $root/vendor/onnxruntime/libonnxruntime.so" | sha256sum -c -
