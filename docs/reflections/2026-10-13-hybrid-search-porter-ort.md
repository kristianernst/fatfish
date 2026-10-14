# Hybrid search: porter stays out, runtime is installed

- Date: 2026-10-13
- Session: BRA-276c
- Related issue: BRA-276
- Area: journal search

## What we hit
Format 5 adds the embedding table in the same bump as hybrid search. FTS is still `unicode61`. A porter tokenizer would rebuild every FTS row and change bm25 scores for existing stores, so it is not in this step.

`ort` 2.0.0-rc.10 loads the runtime with `load-dynamic`. ONNX Runtime 1.22.0 refuses EmbeddingGemma's `GatherBlockQuantized` (`Unrecognized attribute: bits`). 1.31.0 loads that graph through the same crate. `Tensor::from_array` rejects the text-only `[0, 512]` feature tensors; `Tensor::new` does not. A Linux smoke through the pinned 1.31.0 library, after one warmup, embedded `alpha` to 256 dimensions in 235.20 ms (release) and 223.65 ms (debug). The graph dominates. `download-binaries` and `fetch-models` stay off. `libloading` is ISC. `tokenizers` 0.21.4 depends on unmaintained `paste` (RUSTSEC-2024-0436). Every tokenizers release through 0.23 still depends on it. `deny.toml` ignores that one advisory.

The libraries are not in the repo. `vendor/onnxruntime/PIN` and `fatfish embed --install-runtime FILE` check the sha256, same as `--install-model`. `scripts/vendor-ort.sh DEST` is the maintainer fetch. With no runtime, search stays on bm25.

## Why it matters
A format-5 store that cannot be opened by a format-4 build is the migration contract. Stemming is separate from that. Committing a Linux `.so` and a macOS dylib would add about 21 MB and 43 MB for a library the binary can load from the home directory. A 1.22 pin would install cleanly and then fail to run the graph.

## Options / tradeoffs
- Porter in this bump: one migration, but every existing bm25 hit changes and the FTS rebuild is a second failure mode inside the DDL transaction.
- Porter later: format 5 stays a table add. Stemming needs its own decision, likely its own format.
- Commit both 1.31 libraries: the Studio box has the dylib without a fetch, and the repo grows by about 64 MB.
- Install step: the repo stays lean. A machine without the file searches with bm25. The pin still rejects a swapped library. macOS arm64 is pinned and not executed on this Linux VM.

## Recommended next step
Leave porter as a follow-up. Keep the install step. The Studio proof copies the pinned osx-arm64 dylib with `--install-runtime` and runs the same smoke there.
