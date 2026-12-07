# Local embeddings: getting the model

Search and context rank by FTS5 bm25 until two optional pieces are installed:
the EmbeddingGemma 2 text model and the ONNX Runtime library. With both
installed, `fatfish` fuses bm25 with local dense retrieval (256-dim symmetric
`int8` vectors stored inside the encrypted SQLCipher journal; see
[design/hybrid-search.md](design/hybrid-search.md)).

## Who fetches what

`fatfish` never downloads anything. You fetch both pieces yourself, and
`fatfish` checks each file against a sha256 pin compiled into the binary before
copying it under its home (`<home>/models/embeddinggemma-2` and
`<home>/models/onnxruntime`). Any file that misses its pin is refused.

| Piece | From | Fetch with | Install with |
|---|---|---|---|
| EmbeddingGemma 2, int8 text model (`tokenizer.json`, `onnx/model_quantized.onnx`, `onnx/model_quantized.onnx_data`, ~330 MB) | `huggingface.co/onnx-community/embeddinggemma-2-ONNX`, rev `daa72c51243991dfcaf9f9137d2c573d8f7790c0` | `sh scripts/fetch-model.sh DEST` | `fatfish embed --install-model DEST` |
| ONNX Runtime 1.31.0 (`libonnxruntime.so` on Linux x64, `libonnxruntime.dylib` on macOS arm64) | NuGet `Microsoft.ML.OnnxRuntime 1.31.0` | `sh scripts/vendor-ort.sh DEST` | `fatfish embed --install-runtime DEST/libonnxruntime.dylib` (or `.so` on Linux) |

The model pins are `MODEL_FILES` in `src/journal/hybrid.rs`; the runtime pins
are `RUNTIME_PINS` in `src/journal/hybrid.rs` and `vendor/onnxruntime/PIN`. Both
fetch scripts verify the same pins using `sha256sum` or `shasum -a 256` before
`fatfish` sees the files. Neither script is run by `fatfish`, `install.sh`, or
`check.sh`. EmbeddingGemma 2 is Apache 2.0.

## After install

- `fatfish embed --backfill` encodes text payloads that have no vector yet. It
  is safe to repeat and holds `models/embed.lock` so concurrent backfills do not
  overlap.
- `ingest`, `capture`, and `feed-git` start `embed --backfill` in the background
  once both pieces are installed; capture never waits on inference.
- `fatfish embed --worker` runs a keyless Unix-socket embedding worker that
  keeps the model warm across back-to-back queries and exits after idle timeout
  so steady-state idle RSS returns to 0 MB.
- Measured on Apple Silicon (Mac Studio, single intra-op thread): ~177 ms p50
  query latency (`v2`, 240 docs), 256-dim `int8` vs `f32` mean cosine error
  `0.000803` (`mrr_delta = 0.00000`). Calibration numbers live in
  [design/search-eval.md](design/search-eval.md).

## ONNX Runtime telemetry

ONNX Runtime 1.31.0 ships Microsoft 1DS telemetry that `with_telemetry(false)`
alone does not stop; setting `ORT_DISABLE_TELEMETRY=1` before runtime startup
does.

- The `fatfish` binary sets `ORT_DISABLE_TELEMETRY=1` as the first statement of
  `main` (while single-threaded) and passes it to detached `embed --backfill`
  children.
- `gemma::init_runtime` refuses to load the library unless
  `ORT_DISABLE_TELEMETRY=1` is present, so any library caller that omits it
  falls back to bm25 rather than sending telemetry.
- On Linux, `scripts/ort-no-network.sh` (run by `scripts/check.sh` when model
  and runtime are present) verifies zero socket/connect/DNS calls and no
  telemetry queue under `unshare -rn` + `LD_PRELOAD` netshim.
