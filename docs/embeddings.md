# Local embeddings and hybrid search

Search and `fatfish context` rank by FTS5 BM25 out of the box. Installing two optional local files enables hybrid retrieval: BM25 fused with local dense vectors (EmbeddingGemma 2, 256-dim symmetric `int8` vectors stored inside the encrypted SQLCipher journal).

## Fetching and installing the model

`fatfish` never downloads models or runtimes. You fetch both pieces yourself, and `fatfish` verifies every file against SHA-256 pins compiled into the binary before copying them under `<home>/models/embeddinggemma-2` and `<home>/models/onnxruntime`. Any file that fails verification is refused.

| Piece | Source | Fetch script | Install command |
|---|---|---|---|
| EmbeddingGemma 2 (`int8` text model: `tokenizer.json`, `onnx/model_quantized.onnx`, `onnx/model_quantized.onnx_data`, ~330 MB, Apache 2.0) | `huggingface.co/onnx-community/embeddinggemma-2-ONNX` @ `daa72c51243991dfcaf9f9137d2c573d8f7790c0` | `sh scripts/fetch-model.sh DEST` | `fatfish embed --install-model DEST` |
| ONNX Runtime 1.31.0 (`libonnxruntime.so` on Linux x86_64, `libonnxruntime.dylib` on macOS arm64) | NuGet `Microsoft.ML.OnnxRuntime 1.31.0` | `sh scripts/vendor-ort.sh DEST` | `fatfish embed --install-runtime DEST/libonnxruntime.dylib` (or `.so` on Linux) |

The model pins live in `MODEL_FILES` (`src/journal/hybrid.rs`) and runtime pins in `RUNTIME_PINS` (`src/journal/hybrid.rs`) and `vendor/onnxruntime/PIN`. Both helper scripts verify those same SHA-256 digests before `fatfish` sees the files. Neither script is run by `fatfish`, `scripts/install.sh`, or `scripts/check.sh`.

## Running embeddings

- `fatfish embed --backfill` encodes stored text payloads that do not have a vector yet. It is safe to repeat and uses `models/embed.lock` to serialize concurrent runs.
- Once both pieces are installed, `ingest`, `capture`, and `feed-git` spawn `embed --backfill` in the background so capture never blocks on inference.
- `fatfish embed --worker` runs a keyless owner-only Unix-socket worker (no journal key or DB handle) that keeps the model warm for back-to-back queries and exits after `--idle-secs` (default `90`) so idle RSS returns to 0 MB.
- **Storage footprint:** 256-dim `int8` vectors take ~5.1 MB per 20,000 observations inside SQLCipher; peak inference RSS for the `int8` ONNX text model is ~506 MiB.

## Forget, epoch fencing, and consistency

Embeddings are derived data sealed inside SQLCipher alongside payloads:

- **Transactional forget:** deleting or purging a payload deletes its `embedding` row in the same SQLite transaction as the payload and its FTS row, behind the same control/epoch fence.
- **No post-forget leaks:** dense queries join vectors against live payloads at read time, and SQLCipher `secure_delete` overwrites freed pages so old vector bytes do not linger.
- **Backfill safety:** foreground and background backfill re-check that each payload is still live inside the write transaction, preventing a concurrent `forget` from being resurrected.

## ONNX Runtime telemetry lock-out

ONNX Runtime 1.31.0 ships Microsoft 1DS telemetry that `with_telemetry(false)` alone does not suppress; setting `ORT_DISABLE_TELEMETRY=1` before runtime initialization disables it completely.

- The `fatfish` binary sets `ORT_DISABLE_TELEMETRY=1` as the first statement of `main` (while single-threaded) and forwards it to detached `embed --backfill` children.
- `gemma::init_runtime` refuses to load ONNX Runtime unless `ORT_DISABLE_TELEMETRY=1` is present, falling back to BM25 rather than permitting telemetry.
- On Linux, `scripts/ort-no-network.sh` (invoked by `scripts/check.sh` whenever the model and runtime are available) runs `init`, `embed --backfill`, background ingest embedding, and `search` inside `unshare -rn` with `scripts/netshim/netshim.c` preloaded and verifies zero socket/connect/DNS calls and no telemetry cache directory.

## Search quality evaluation

`examples/search-eval.rs` ingests a fixed synthetic corpus (`tests/fixtures/search-eval/`) under a pinned clock and reports `recall@5`, `recall@10`, `MRR`, and `no-answer` `empty_rate` / `clean_rate`:

```sh
# Lexical BM25 baseline (runs in scripts/check.sh)
sh scripts/search-eval.sh

# Opt-in hybrid evaluation (requires model + runtime already on disk; never downloads)
ORT_DISABLE_TELEMETRY=1 \
  FATFISH_EVAL_MODEL=/path/to/embeddinggemma-2 \
  FATFISH_EVAL_RUNTIME=/path/to/libonnxruntime.so \
  sh scripts/search-eval.sh --mode hybrid
```

### Calibrated baseline (Apple Silicon arm64, EmbeddingGemma 2 `int8` + ORT 1.31.0)

Hybrid retrieval uses query-local raw-cosine MAD extreme-value gating (`EV_ALPHA = 0.02`, `ROBUST_SCALE_FLOOR = 0.025`) with centered-cosine ranking fused with BM25 via RRF:

| Suite | Mode | Queries | recall@5 | recall@10 | MRR | no-answer `empty_rate` / `clean_rate` |
|---|---|---:|---:|---:|---:|---|
| v1 (`N=38`) | Lexical (BM25) | 33 (+7 no-answer) | 0.53 | 0.53 | 0.53 | 1.00 / 1.00 |
| v1 (`N=38`) | Hybrid (EmbeddingGemma 2 `int8`) | 33 (+7 no-answer) | 0.86 | 0.86 | 0.85 | 1.00 / 1.00 |
| v2 (`N=240`) | Hybrid (EmbeddingGemma 2 `int8`) | 35 (+20 no-answer) | 0.90 | 0.90 | 0.88 | 1.00 / 1.00 |

Measured on Apple Silicon (`v2`, single intra-op thread): `p50 = 176.6 ms`, `p95 = 186.6 ms`; `int8` vs `f32` quantization check shows `mean_cos_err = 0.000803` and `mrr_delta = 0.00000`.
