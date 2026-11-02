# Local embeddings: getting the model

Search and context rank by bm25 until two optional pieces are installed: the
EmbeddingGemma 2 text model and the ONNX Runtime library. With both, they
fuse bm25 with cosine similarity (see [design/hybrid-search.md](design/hybrid-search.md)).

## Who fetches what

fatfish never downloads anything. You fetch both pieces yourself, and fatfish
checks each file against a sha256 pin compiled into the binary before it copies
it under its home (`<home>/models/embeddinggemma-2` and
`<home>/models/onnxruntime`). A file that doesn't match its pin is refused.

| Piece | From | Fetch with | Install with |
|---|---|---|---|
| EmbeddingGemma 2, int8 text model: `tokenizer.json`, `onnx/model_quantized.onnx`, `onnx/model_quantized.onnx_data` (~330 MB) | huggingface.co/onnx-community/embeddinggemma-2-ONNX, revision `daa72c51243991dfcaf9f9137d2c573d8f7790c0` | `sh scripts/fetch-model.sh DEST` | `fatfish embed --install-model DEST` |
| ONNX Runtime 1.31.0: `libonnxruntime.so` (Linux x64) or `libonnxruntime.dylib` (macOS arm64) | github.com/microsoft/onnxruntime release v1.31.0 tarballs | `sh scripts/vendor-ort.sh DEST` | `fatfish embed --install-runtime DEST/libonnxruntime.so` |

The model pins are `MODEL_FILES` in `src/journal/hybrid.rs`; the runtime pins
are in `vendor/onnxruntime/PIN`. Both scripts check the same pins, so a bad
download fails before fatfish sees it. Neither script is run by fatfish, by
`install.sh` or by `check.sh`. The model is Apache 2.0.

## After install

- `fatfish embed --backfill` embeds what is already stored. It is safe to
  repeat, and it holds `models/embed.lock` so two runs don't overlap.
- `ingest`, `capture` and `feed-git` start `embed --backfill` in the
  background once both pieces are installed. Capture never waits on it.
- Cost on an 8-vCPU Linux x86_64 box, one thread: ~1 s to load the model, then
  ~235 ms per item or query, short or long. 3051 short items took 573 s to
  backfill. Each `search` or `context` call loads the model again, so a
  hybrid query takes ~1.2 to 1.4 s against ~5 to 55 ms for bm25 only. Numbers:
  [design/search-quality.md](design/search-quality.md).

## Known issue: ONNX Runtime telemetry

The pinned ONNX Runtime 1.31.0 Linux library has Microsoft's 1DS telemetry
built in, and `with_telemetry(false)` in `gemma.rs` does not stop it. Found
with an `LD_PRELOAD` shim that logs `socket`, `connect` and `getaddrinfo`,
inside `unshare -rn` (no network), over init, install, ingest, backfill,
search and context:

- A background `fatfish embed --backfill` called `socket(AF_INET6)` and
  `getaddrinfo("mobile.events.data.microsoft.com", "443")` twice, all from
  inside `libonnxruntime.so`. fatfish's own code made no such call.
- Each process that loads the runtime queues a `ProcessInfo` event (OS name and
  version, a hashed device id) in `~/.cache/Microsoft/DeveloperTools/.onnxruntime/onnxruntime.db`,
  next to a `deviceid` file. That is outside the fatfish home, and neither
  `fatfish forget` nor the uninstall steps remove it.
- With `ORT_DISABLE_TELEMETRY=1` set, none of those calls happened and nothing
  new was queued.

`scripts/no-network.sh` stays green: it scans fatfish's Rust sources, not a
vendored library. `scripts/bench-quality.py` sets `ORT_DISABLE_TELEMETRY=1`
for every child. Until fatfish sets it itself, set it in your shell before
you install the runtime.
