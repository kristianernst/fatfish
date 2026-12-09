#!/bin/sh
# Download the pinned EmbeddingGemma 2 files into DEST and check their
# sha256 against MODEL_FILES in src/journal/install.rs. Does not write into
# the repo. fatfish does not run this script and does not download a model:
# you run it, then `fatfish embed --install-model DEST` checks the pins again
# and copies the files under the fatfish home. About 330 MB.
# Source: huggingface.co/onnx-community/embeddinggemma-2-ONNX at a fixed
# revision (the text model, int8). License: Apache 2.0.
# Usage: sh scripts/fetch-model.sh DEST
set -eu
if [ $# -ne 1 ]; then
    echo "usage: sh scripts/fetch-model.sh DEST" >&2
    exit 64
fi
dest=$1
base=https://huggingface.co/onnx-community/embeddinggemma-2-ONNX/resolve/daa72c51243991dfcaf9f9137d2c573d8f7790c0
mkdir -p "$dest/onnx"
current_part=""
cleanup() {
    if [ -n "$current_part" ]; then
        rm -f "$current_part"
    fi
}
trap cleanup EXIT
trap 'cleanup; exit 130' INT
trap 'cleanup; exit 143' TERM

check_sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        printf '%s  %s\n' "$1" "$2" | sha256sum -c -
    else
        printf '%s  %s\n' "$1" "$2" | shasum -a 256 -c -
    fi
}

fetch() {
    name=$1
    pin=$2
    current_part="$dest/$name.part"
    curl -fsSL --proto '=https' -o "$current_part" "$base/$name"
    check_sha256 "$pin" "$current_part"
    mv "$current_part" "$dest/$name"
    current_part=""
}

fetch tokenizer.json 4d777ef5bdc1aa36227abdfb77c3e49e7b9c892d16e1b6bda41c393504828be4
fetch onnx/model_quantized.onnx d06edd601f851c633a2519304cbeb8dc6170d7ceb61b436625c17fb9b6e74953
fetch onnx/model_quantized.onnx_data 278a7ff1248c3618e4bd11a607fc54f7bdc7778854230f3956d3f86bd9db4f3b
