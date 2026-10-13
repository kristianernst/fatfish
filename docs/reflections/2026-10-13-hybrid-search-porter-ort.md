# Hybrid search: porter stays out, ORT stays 1.22

- Date: 2026-10-13
- Session: BRA-276c
- Related issue: BRA-276
- Area: journal search

## What we hit
Format 5 adds the embedding table in the same bump as hybrid search. FTS is still `unicode61`. A porter tokenizer would rebuild every FTS row and change bm25 scores for existing stores, so it is not in this step.

`ort` 2.0.0-rc.10 is the crate the design loaded. Its C API is ONNX Runtime 1.22, so `vendor/onnxruntime/libonnxruntime.so` is that release, loaded with `load-dynamic`. The design's Python timing used ONNX Runtime 1.31.0. Those are different binaries. `download-binaries` and `fetch-models` stay off: both can pull a runtime or a model over the network. `libloading` is ISC, which the license allow-list did not have. `tokenizers` 0.21.4 depends on `paste`, which RustSec marks unmaintained (RUSTSEC-2024-0436). Every tokenizers release through 0.23 still depends on it. `deny.toml` ignores that one advisory.

## Why it matters
A format-5 store that cannot be opened by a format-4 build is the migration contract. Stemming and a newer ONNX Runtime are separate from that. A default `ort` feature set would violate the no-network promise.

## Options / tradeoffs
- Porter in this bump: one migration, but every existing bm25 hit changes and the FTS rebuild is a second failure mode inside the DDL transaction.
- Porter later: format 5 stays a table add. Stemming needs its own decision, likely its own format.
- Vendor ORT 1.31 beside the 1.22 binding: matches the Python bench, may not load with this `ort` if symbols moved.
- Stay on 1.22: matches the crate. The ignored smoke test is what tells us if the int8 graph (opset 21) actually runs.

## Recommended next step
Leave porter as a follow-up. Keep the paste advisory ignore until tokenizers drops that crate. Run `FATFISH_MODEL_DIR=... cargo test --lib journal::tests::hybrid::real_model_smoke -- --ignored --exact` on a machine that has the pinned model. If 1.22 refuses the graph, vendor a newer ONNX Runtime only after checking it still loads through `ort` 2.0.0-rc.10 with `load-dynamic`.
