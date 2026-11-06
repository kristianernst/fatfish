#!/bin/sh
# FAT-5: the embedding model path makes no network call. ONNX Runtime 1.31
# has its own telemetry (1DS, mobile.events.data.microsoft.com) that
# with_telemetry(false) does not stop; ORT_DISABLE_TELEMETRY=1 does, and
# fatfish sets it itself (docs/scope.md). This proves it on the real model:
# init, embed --backfill, the background embed --backfill child that ingest
# starts, and search all run under unshare -rn with scripts/netshim/netshim.c
# preloaded, ORT_DISABLE_TELEMETRY removed from the environment, and HOME and
# XDG_CACHE_HOME in a temp dir. It fails on any socket(), connect() or name
# lookup, if ONNX Runtime was not loaded at all, or if ONNX Runtime's
# telemetry queue (Microsoft/DeveloperTools/.onnxruntime) was written.
# Skips (exit 0) when the model, the runtime, unshare or user namespaces are
# missing, so check.sh stays green without them.
#   FATFISH_MODEL_DIR  EmbeddingGemma 2 files (tokenizer.json, onnx/...);
#                      default .cache/embeddinggemma-2 in this repo
#   FATFISH_ORT_LIB    the pinned libonnxruntime.so (scripts/vendor-ort.sh);
#                      default .cache/onnxruntime/libonnxruntime.so
#   FATFISH_BIN        a prebuilt fatfish to test instead of cargo build
# Usage: sh scripts/ort-no-network.sh
set -eu
cd "$(dirname "$0")/.."

skip() {
  echo "ort-no-network: skip ($1)"
  exit 0
}

if [ "$(uname -s)" != Linux ]; then
  skip "not Linux"
fi
model=${FATFISH_MODEL_DIR:-$PWD/.cache/embeddinggemma-2}
lib=${FATFISH_ORT_LIB:-$PWD/.cache/onnxruntime/libonnxruntime.so}
for f in tokenizer.json onnx/model_quantized.onnx onnx/model_quantized.onnx_data; do
  if [ ! -f "$model/$f" ]; then
    skip "no embedding model at $model; set FATFISH_MODEL_DIR to run the model-path proof"
  fi
done
if [ ! -f "$lib" ]; then
  skip "no ONNX Runtime at $lib; set FATFISH_ORT_LIB to run the model-path proof"
fi
if ! command -v unshare >/dev/null 2>&1; then
  skip "unshare is not installed (util-linux)"
fi
if ! unshare -rn true >/dev/null 2>&1; then
  skip "user namespaces unavailable"
fi
for tool in cc pgrep; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "ort-no-network: $tool is required when the model is present" >&2
    exit 2
  fi
done

tmp=$(mktemp -d "${TMPDIR:-/tmp}/ort-no-network.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

# The shim is built here, from the repo source, every run.
cc -Wall -Wextra -Werror -shared -fPIC -o "$tmp/netshim.so" scripts/netshim/netshim.c -ldl

# The shim must see a lookup and a socket, or a clean log proves nothing.
unshare -rn env LD_PRELOAD="$tmp/netshim.so" NETSHIM_LOG="$tmp/control.log" \
  python3 -c 'import socket
try:
    socket.getaddrinfo("fatfish.invalid", 443)
except OSError:
    pass
socket.socket(socket.AF_INET6).close()'
if ! grep -q 'getaddrinfo host=fatfish.invalid' "$tmp/control.log" 2>/dev/null \
  || ! grep -q 'socket domain=10' "$tmp/control.log"; then
  echo "ort-no-network: FAIL the shim did not log a known lookup and socket" >&2
  exit 1
fi
echo "ort-no-network: shim control ok (logged a lookup and a socket)"

if [ -n "${FATFISH_BIN:-}" ]; then
  bin=$FATFISH_BIN
else
  if [ -z "${CARGO_TARGET_DIR:-}" ]; then
    CARGO_TARGET_DIR="$PWD/target"
  fi
  export CARGO_TARGET_DIR
  echo "ort-no-network: cargo build --locked --bin fatfish"
  cargo build --locked --bin fatfish
  bin="$CARGO_TARGET_DIR/debug/fatfish"
fi

log="$tmp/net.log"
cat >"$tmp/run.sh" <<'RUN'
set -eu
f() { "$BIN" --home "$FH" "$@"; }
f init >/dev/null
f source enable notes >/dev/null
i=0
while [ $i -lt "$ITEMS" ]; do
  printf '{"v":1,"feeder":"note","text":"synthetic note %s about the stripe webhook retry and the queue worker","ref":"r%s"}\n' $i $i
  i=$((i + 1))
done | f ingest --json >/dev/null
f embed --install-model "$MODEL" >/dev/null
f embed --install-runtime "$LIB" >/dev/null
# init + embed: the foreground backfill loads the model. It must live past
# ONNX Runtime's first upload attempt (about 11 s after load on 1.31), or a
# clean log would not show the uploader was off.
start=$(date +%s)
f embed --backfill >"$OUT/backfill1.out"
echo $(($(date +%s) - start)) >"$OUT/backfill1.secs"
# The background child: this ingest starts embed --backfill on its own.
printf '{"v":1,"feeder":"note","text":"synthetic note about the background child","ref":"child"}\n' \
  | f ingest --json >/dev/null
n=0
while pgrep -f -- "embed --backfill --home $FH" >/dev/null 2>&1; do
  n=$((n + 1))
  if [ $n -gt 600 ]; then
    echo "ort-no-network: background embed --backfill did not finish" >&2
    exit 1
  fi
  sleep 0.2
done
f embed --backfill >"$OUT/backfill2.out"
f search stripe webhook --limit 3 --json >"$OUT/search.out"
RUN

# One run in a fresh home. ORT_DISABLE_TELEMETRY is removed: fatfish must
# set it itself.
run() {
  rm -rf "$tmp/home" "$tmp/xdg" "$tmp/fh" "$log"
  mkdir -p "$tmp/home" "$tmp/xdg"
  set +e
  unshare -rn env -u ORT_DISABLE_TELEMETRY -u FATFISH_ORT_LIB \
    HOME="$tmp/home" XDG_CACHE_HOME="$tmp/xdg" ITEMS="$1" \
    BIN="$bin" FH="$tmp/fh" MODEL="$model" LIB="$lib" OUT="$tmp" \
    LD_PRELOAD="$tmp/netshim.so" NETSHIM_LOG="$log" \
    sh "$tmp/run.sh"
  ec=$?
  set -e
  if [ "$ec" -ne 0 ]; then
    echo "ort-no-network: FAIL the model run exited $ec" >&2
    exit 1
  fi
}
items=120
run "$items"
# A fast (release) build can finish before the uploader's first try: once
# more with the 500-line ingest maximum.
if [ "$(cat "$tmp/backfill1.secs")" -lt 15 ]; then
  items=500
  run "$items"
fi
secs=$(cat "$tmp/backfill1.secs")

touch "$log"
net=$(grep -cE '^pid=[0-9]+ (socket|connect|getaddrinfo|gethostbyname)' "$log" || true)
loads=$(grep -E '^pid=[0-9]+ load ' "$log" | cut -d' ' -f1 | sort -u | wc -l | tr -d ' ')
echo "ort-no-network: processes that loaded ONNX Runtime: $loads"
echo "ort-no-network: socket/connect/lookup calls: $net"
echo "ort-no-network: foreground backfill of $items notes: $(cat "$tmp/backfill1.out") in ${secs}s"
echo "ort-no-network: after the background child: $(cat "$tmp/backfill2.out")"
fail=0
if [ "$net" -ne 0 ]; then
  echo "ort-no-network: FAIL network calls under unshare -rn:" >&2
  grep -E '^pid=[0-9]+ (socket|connect|getaddrinfo|gethostbyname)' "$log" | sort | uniq -c >&2
  fail=1
fi
# Foreground backfill, the background child and search each load it.
if [ "$loads" -lt 3 ]; then
  echo "ort-no-network: FAIL ONNX Runtime loaded in $loads processes, want 3" >&2
  fail=1
fi
case "$(cat "$tmp/backfill1.out")" in
  "Embedded 0 items."* | "") echo "ort-no-network: FAIL the foreground backfill embedded nothing" >&2; fail=1 ;;
esac
if [ "$secs" -lt 15 ]; then
  echo "ort-no-network: WARNING the foreground backfill took ${secs}s, under ONNX Runtime's ~11 s upload timer; the queue check below still covers telemetry" >&2
fi
if [ "$(cat "$tmp/backfill2.out")" != "Embedded 0 items." ]; then
  echo "ort-no-network: FAIL the background child left items unembedded" >&2
  fail=1
fi
for q in "$tmp/home/.cache/Microsoft" "$tmp/xdg/Microsoft"; do
  if [ -e "$q" ]; then
    echo "ort-no-network: FAIL ONNX Runtime wrote its telemetry queue:" >&2
    find "$q" >&2
    fail=1
  fi
done
if [ "$fail" -ne 0 ]; then
  exit 1
fi
echo "ort-no-network: ok"
