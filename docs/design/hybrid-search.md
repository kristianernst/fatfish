# fatfish: hybrid search (BM25 + local embeddings + rerank). Design note

Status: proposal, conditionally signed off (George), 2026-10-13. Scope: journal format 4 → 5. Docs only.

Shipped in #234. Measured recall, MRR and latency on a synthetic corpus: [search-quality.md](search-quality.md). Getting the model: [../embeddings.md](../embeddings.md).

## Recommendation
1. **Keep FTS5 BM25 as the primary path.** Today that is `text_search` (fts5, `unicode61`, secure-delete) in `contracts/001_journal.sql`.
2. **Add dense retrieval with EmbeddingGemma 2, text-only (270M), stored at 256d** inside the SQLCipher journal. Search it brute-force in Rust at first. Fuse with BM25 using **RRF (k=60)** plus QMD's top-rank bonus.
3. **Treat reranking as an optional phase 2** (Qwen3-Reranker-0.6B, opt-in flag). **Skip LLM query expansion.** Agents calling the CLI can send their own `lex`/`vec` sub-queries, which is the QMD MCP pattern.
4. **Keep image embedding off.** EmbeddingGemma 2 really does put images in the same space, but it costs a 170M vision encoder, a 555 MB Q8 mmproj, and much higher RAM.

## What we learned
**QMD** (github.com/tobi/qmd, MIT, TypeScript on Node ≥22 or Bun) uses `node-llama-cpp` with GGUF models, an FTS5 `documents_fts` table, and `sqlite-vec` (`vectors_by_collection`).
- **Query path:** an LLM expansion produces typed `lex`/`vec`/`hyde` sub-queries. The original query counts ×2. Results are fused with RRF `Σ1/(k+rank+1)`, k=60, with a bonus of +0.05 for rank #1 and +0.02 for ranks #2–3. The top 30 go to the reranker. Final scores blend RRF and rerank by position: 75/25 for ranks 1–3, 60/40 for ranks 4–10, 40/60 for rank 11 and below.
- **Models:** embeddinggemma-300M-Q8_0 (~300 MB), qwen3-reranker-0.6b-q8_0 (~640 MB), qmd-query-expansion-1.7B-q4_k_m (~1.1 GB).
- **Chunking:** about 900 tokens with 15% overlap.
- **Reuse:** none of the code can be linked from Rust. What we can port is the fusion constants, the prompt formats, the chunk scoring, and the bench fixture format. The MIT license allows copying with attribution.

**EmbeddingGemma 2** (released 2026-10-06):
- **What changed:** v2 is natively multimodal: text, code, image, video and audio share one 768d space. It is 740M parameters in total: a 270M text model (130M backbone + 140M embedder), a 170M vision encoder and a 300M audio encoder. The encoders load selectively: text only = 270M, text + image = 440M. Context grows from 2K to 8K tokens.
- **Dimensions:** MRL truncation to 512, 256 or 128. Quality at 256d stays close to 768d (MTEB multilingual 60.41 vs 61.36), and 128d is text-only territory. You must re-normalise after truncating.
- **Precision:** bf16 or fp32 only; fp16 gives NaN.
- **License (confirmed, official card):** **Apache 2.0**. The official model card at https://huggingface.co/google/embeddinggemma-2/blob/main/README.md has front-matter `license: apache-2.0` and says "License: Apache 2.0", linking to https://ai.google.dev/gemma/docs/gemma_4_license. The Google card at https://ai.google.dev/gemma/docs/embeddinggemma/model_card_2 also says "License : Apache 2.0". The HF repo has no separate LICENSE file. The card still asks deployers to follow the Gemma Prohibited Use Policy. v1, `embeddinggemma-300m`, is under the Gemma terms and is gated.
- **Release date (not stated on the card):** neither model card gives a release date. Evidence for 2026-10-06: the Google card's footer reads "Last updated 2026-10-06 UTC", HF API `lastModified` is 2026-10-06T15:29Z (the repo was created 2026-09-14), and Google's launch blog is dated "Oct 06, 2026".
- **Quantized builds:** `ggml-org/embeddinggemma-2-GGUF` has Q8_0 at 310 MB plus an mmproj Q8_0 at 555 MB. `onnx-community/embeddinggemma-2-ONNX` has a text model at fp32 1084 MB / int8 314 MB / q4 174 MB and a vision encoder at q4 109 MB. Google publishes no QAT table for v2 (v1 had Q4_0/Q8_0 QAT).
- **Image search:** yes, it is real, with MIEB-lite 64.64 and MMEB-v2 Image Hit@1 57.28. The cost: 280 tokens per image, and 22.8 images/s on an M5 Max with MLX.
- **Sources:** https://blog.google/innovation-and-ai/technology/developers-tools/embeddinggemma-2/ · https://ai.google.dev/gemma/docs/embeddinggemma/model_card_2 · https://huggingface.co/google/embeddinggemma-2 · https://huggingface.co/google/embeddinggemma-300m · https://developers.googleblog.com/en/introducing-embeddinggemma/

## Our Linux CPU benchmark (box, 2026-10-13, `nice -n 19`, synthetic text)
- **Setup:**
  - CPU: "Intel(R) Xeon(R) Processor" (generic vCPU name), 8 cores, 1 thread per core, 15 GiB RAM.
  - The box is shared: load average was 4–6 during the runs, so p95 is noisy.
  - Model: `onnx-community/embeddinggemma-2-ONNX` `onnx/model_quantized.onnx` (int8; data file 313.7 MB).
  - Inputs: text-only; the image, video and audio inputs were fed as empty `[0,512]` tensors.
- **Loads in Rust `ort`:** `ort` 2.0.0-rc.10 (`load-dynamic`, ORT 1.31.0) produced `sentence_embedding` with shape `[1,768]`. 20 runs at 256 tokens: median 165.5 ms.
- **Full benchmark:** run through Python onnxruntime 1.31.0, a stand-in that uses the same ORT runtime. Inputs: 200 synthetic inputs of exactly 256 tokens with the `title: none | text:` prefix, truncated to 256d and L2-normalised, batch 1, default threads, after 5 warm-up runs.

| Metric | Run 1 (`/usr/bin/time -v`) | Run 2 (before `time` was installed) |
|---|---|---|
| p50 ms/input | **169.4** | 167.9 |
| p95 ms/input | **234.7** | 478.4 (noisy) |
| mean ms/input | 178.2 | 223.0 |
| Peak RSS | **505.7 MiB** (517,880 KB) | n/a |
| Load time | 1.15 s Python (imports + 32 MB tokenizer + session); 0.09 s for the Rust `ort` session commit alone | 1.18 s |

- **Backfill estimate (extrapolated, not measured):** 20k inputs × 169 ms ≈ 56 min single-stream on this box.
- **Not measured:** macOS (the table below is third-party only), batching, thread tuning, and the GGUF/llama.cpp path.

## CPU speed and memory, third-party (not measured by us)
| Setup | Number | Source |
|---|---|---|
| M1 Max, fp32 PyTorch/MPS: index 813 notes | v1 81.8 s, v2 138.8 s | ai-muninn.com/en/blog/embeddinggemma-2-knowledge-base-test |
| Same setup: median query / peak RSS | v1 50.3 ms / 1.03 GiB, v2 48.3 ms / 2.75 GiB | same |
| Apple Silicon Core ML, `.cpuOnly`, one 256-token input | ~216 ms | huggingface.co/shirochenkov90/embeddinggemma-2-coreml |
| M5 Max, MLX bf16, 128-token texts | 167 texts/s (batch 1), 817 texts/s (batch 32), 2.51 GB | blaizzy.github.io/nativ/blog/embeddinggemma-2.html |

- **Caveat:** Homebrew llama.cpp v9750 rejected the v2 GGUF (`unknown model architecture: 'gemma-embedding2'`), per the same blog. **Check llama.cpp support before choosing that runtime.**

## Storage cost per 20k observations (arithmetic, one vector per observation)
| Precision | 768d | 256d |
|---|---|---|
| f32 | 61.4 MB | 20.5 MB |
| int8 | 15.4 MB | 5.1 MB |

- **Chunking:** if long payloads are chunked, multiply by the number of chunks per observation.
- **Search cost:** a brute-force scan of 20k×256 f32 is about 5M multiply-adds per query (arithmetic), negligible next to the encoder.
- **RAM:** the dominant cost is the model, not the vectors. The text model files are 314 MB (ONNX int8) or 310 MB (GGUF Q8) on disk. Measured RSS: 505.7 MiB peak for the int8 ONNX model on our box, against 2.75 GiB for fp32 PyTorch (third party).

## Forget, the fence, and vectors
- **Same transaction:** an embedding is derived content. A forget (or retention purge) of a payload deletes its `embedding` row in the **same transaction** as the payload and its FTS row, behind the same control/epoch fence. There is no separate vector GC pass.
- **Search after a forget:** nothing may be served from an embedding after a forget. Dense search joins `embedding` to live payloads at query time and drops vectors whose payload is gone or fenced. Any in-memory vector cache is keyed by the fence epoch and discarded when the epoch advances.
- **Backfill races:** the backfill and async embed queue re-check that the payload is live inside their write transaction, so a forget racing an embed cannot resurrect a vector.
- **Disk:** secure-delete applies, as it already does for FTS. Old pages must not keep vector bytes.
- **Tests:** forget-then-query must return no dense hits, and forget during backfill must leave no row.

## Windows, later
- **Runtime:** `ort` needs an ONNX Runtime Windows build (x64, and arm64 if wanted). It must be vendored or statically linked and never downloaded at runtime (see `scripts/no-network.sh`). Plan on CPU EP only.
- **Model path:** under the per-user data dir (`%LOCALAPPDATA%\fatfish\models\…`), pinned by SHA-256, with no hard-coded `/` paths. Check long-path limits for the 313 MB external `.onnx_data` file that sits next to the `.onnx`.
- **Not done:** nothing has been tested on Windows.

## Format 5 and migration
- **New STRICT table** in the same encrypted DB:
  `embedding(payload_id PK REFERENCES payload, model_id TEXT, dim INT, dtype TEXT, vec BLOB, created_at)`.
  Vectors are sealed by SQLCipher like everything else, and nothing leaves the machine.
- **`model_id` is mandatory.** v1 and v2 vectors are not compatible, so a model change means a full re-embed.
- **Writer:** keep the FTS rule ("writer MUST maintain FTS … transactionally"), but put the embedding in an **async queue**. Capture must never block on inference. Rows without a vector are BM25-only until filled.
- **Upgrade 4 → 5:** a DDL-only step that bumps the format and leaves the table empty. Then a resumable `fatfish embed --backfill` runs in batches and can be killed and restarted. Downgrade is not supported: a format-4 binary refuses to open a format-5 journal.
- **Purge and secure-delete:** deleting a payload must delete its vector in the same transaction. Embeddings can leak content.
- **Model file:** the user fetches it explicitly once (or we ship it), and we pin it by SHA-256. No auto-download at runtime.

## Reuse vs write
| Piece | Choice |
|---|---|
| Inference | **`ort`** (ONNX Runtime, MIT/Apache) with the onnx-community int8 export. Verified loading on Linux x86 (above); macOS not yet verified. Must link ORT statically or vendor it so it never downloads binaries. Fallback: `llama-cpp-2` once gemma-embedding2 support lands. `candle` would mean writing the Gemma-4 embedding arch ourselves. `fastembed-rs` wraps ort but I did not verify that it includes EG2. |
| Tokenizer | `tokenizers` crate (tokenizer.json, 32 MB) |
| Vector index | Rust brute-force over the BLOB table. `sqlite-vec` (MIT/Apache) only if the corpus outgrows ~100k rows. It would have to be compiled into our pinned SQLCipher build, which is extra audit surface. |
| Fusion, chunking, eval | Write ourselves, porting QMD's RRF/bonus/blend constants and its bench-fixture idea (MIT). |
| Reranker (phase 2) | Qwen3-Reranker-0.6B, Q8 GGUF ~640 MB via llama.cpp. License: Apache 2.0, from the front-matter `license: apache-2.0` at https://huggingface.co/Qwen/Qwen3-Reranker-0.6B/blob/main/README.md. The official repo has no LICENSE file, so we must ship the Apache-2.0 text ourselves. |

## ONNX Runtime telemetry (FAT-5)

ONNX Runtime 1.31 on Linux and macOS ships Microsoft's 1DS telemetry. At startup it writes a device id and a ProcessInfo event to `~/.cache/Microsoft/DeveloperTools/.onnxruntime/` (`deviceid`, `onnxruntime.db`), and about 11 s later starts trying to upload to `https://mobile.events.data.microsoft.com/OneCollector/1.0/`. `ort`'s `with_telemetry(false)` calls `DisableTelemetryEvents` on the environment, which does not stop it. The `ORT_DISABLE_TELEMETRY=1` environment variable does, if it is set before the runtime starts; `ort` has no other API or environment option for it.

- The `fatfish` binary sets it as the first statement of `main`, while the process has one thread, so `set_var` cannot race a reader. The detached `embed --backfill` child also gets it on its `Command`.
- `gemma::init_runtime` refuses to open the library unless it is set, so any other caller gets bm25 only, not telemetry. `with_telemetry(false)` stays.
- `scripts/ort-no-network.sh` (run by `scripts/check.sh` when the model and runtime are present, see the script for `FATFISH_MODEL_DIR` and `FATFISH_ORT_LIB`) runs init, `embed --backfill`, the background child and search under `unshare -rn` with an `LD_PRELOAD` shim (`scripts/netshim/netshim.c`) and the variable removed, and fails on any socket, connect or name lookup, or if the telemetry queue appears.

