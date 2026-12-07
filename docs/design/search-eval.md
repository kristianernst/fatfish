# Search quality eval (FAT-5)

Measurement only. A fixed synthetic corpus is ingested through the real
`Engine::ingest` path into a temp journal under a pinned clock, then the
current `fatfish` search is scored for recall@5, recall@10 and MRR. Scores
never fail `check.sh`; a broken harness does.

Default mode is **lexical** (bm25). **Hybrid** (bm25 + local EmbeddingGemma
via ORT) is opt-in and uses only an on-disk model + runtime — it never
downloads. `check.sh` stays on lexical until #269 lands a decision to wire
hybrid in.

This is separate from Ryan's #265 `bench-quality.py`. Keep both: this one is
the cheap check.sh baseline (and optional hybrid lane); that one is the
heavier quality bench.

## Run

```sh
# Lexical (what check.sh runs)
sh scripts/search-eval.sh
# or: cargo run --locked --quiet --example search-eval

# Hybrid (opt-in; model + ORT already on disk)
ORT_DISABLE_TELEMETRY=1 \
  FATFISH_EVAL_MODEL=/path/to/embeddinggemma-2 \
  FATFISH_EVAL_RUNTIME=/path/to/libonnxruntime.so \
  unshare -rn sh scripts/search-eval.sh --mode hybrid
```

`scripts/search-eval.sh` always exports `ORT_DISABLE_TELEMETRY=1`. The example
also sets it before any ORT init. Prefer `unshare -rn` for the network-free
proof on Linux (`scripts/no-network.sh` must still pass for the tree).

Mode selection:

| Trigger | Mode |
|---|---|
| (default) | lexical |
| `--mode lexical` or `FATFISH_EVAL_MODE=lexical` | lexical |
| `--mode hybrid` or `FATFISH_EVAL_MODE=hybrid` | hybrid (needs model+runtime env) |
| both `FATFISH_EVAL_MODEL` and `FATFISH_EVAL_RUNTIME` set | hybrid |

Missing model/runtime → clear error, exit non-zero. Never downloads.

The harness is a Cargo **example** (`examples/search-eval.rs`), not a product
`[[bin]]`, so `cargo install`, `package.sh` and `repro-release.sh` do not ship it.

Pinned clock after ingest: `2026-11-06T12:00:00Z`. Corpus times are within the
30-day window ending there. Notes have no `captured` field (ingest forbids
it); `corpus.captured_at.json` tells the harness when to advance the
`ManualClock` before each note line. Git / shell / transcript / codex / cursor
lines carry `captured` on the ingest JSON itself.

## Report header

```
search-eval v1 mode=lexical model=none
search-eval v1 mode=hybrid model=<MODEL_ID>+<12-hex of onnx> backfill=<n>
```

Eval version stays **v1** while corpus and labels are unchanged. Lexical
prints `model=none`. Hybrid adds `backfill=<n>` (payloads encoded by
`Engine::backfill`; Ryan saw 36 of 38). Optional `FATFISH_EVAL_DUMP=path`
writes per-query JSONL (`id`, `type`, `query`, `expected`, `got`).

## Fixtures

| File | Role |
|---|---|
| `tests/fixtures/search-eval/corpus.jsonl` | Labelled ingest lines; stable `ref` is the hit id |
| `tests/fixtures/search-eval/corpus.captured_at.json` | `ref` → RFC 3339 time for the pinned clock |
| `tests/fixtures/search-eval/queries.json` | Cases with `id`, `type`, `query`, `expected` (refs) |

Case types: `exact-term`, `paraphrase`, `typo`, `recency`, `no-answer`. The
labels and corpus are frozen; any change bumps the eval version in the header.
Queries must be at most 8 whitespace terms (`inspector_query_invalid`
otherwise).

## Scoring

For types other than `no-answer`:

- **recall@k** = (expected refs in the top k) / (number of expected refs)
- **MRR** = 1 / rank of the first expected ref in the top 10, else 0

Averages are over queries of that type (and over `all`).

For `no-answer` (`expected: []`):

- **empty_rate** = share of queries that return zero hits
- **clean_rate** = share whose top 10 contains no labelled corpus `ref`

Those queries are excluded from recall/MRR averages. Both rates are printed
for every mode.

## Add a case

1. Add a corpus line with a new stable `ref` (and a time in
   `corpus.captured_at.json`). For `note` / `window`, omit `captured` on the
   JSONL line. For other feeders, set `captured` to the same time.
2. Add a query object in `queries.json` with `type` and `expected` refs.
3. Keep the query ≤ 8 terms. Use synthetic text only.
4. Bump `EVAL_VERSION` in `examples/search-eval.rs` when corpus/labels change.
5. Re-run `sh scripts/search-eval.sh` and update the baseline table below if
   the lexical numbers are meant to move.

## Hybrid plumbing (main API)

On main today the example calls public APIs only:

- `journal::install_model` / `journal::install_runtime`
- `Engine::backfill`
- `journal::attach_installed_model` on the reopened engine's journal

No edits under `src/journal/*`. If a future build ships without `embed-ort`,
hybrid exits with `hybrid mode unavailable on this build`.

## Baseline (main @ a2d5ba6, Linux x86_64, lexical bm25)

| type | n | recall@5 | recall@10 | MRR |
|---|---:|---:|---:|---:|
| all | 33 | 0.53 | 0.53 | 0.53 |
| exact-term | 12 | 0.96 | 0.96 | 1.00 |
| paraphrase | 8 | 0.00 | 0.00 | 0.00 |
| typo | 7 | 0.00 | 0.00 | 0.00 |
| recency | 6 | 1.00 | 1.00 | 0.92 |

no-answer (n=7): empty_rate=1.00, clean_rate=1.00.

Paraphrase and typo stay at zero under lexical search; hybrid (local model) is
meant to move those.

## Calibrated real-model baseline (Apple Silicon arm64, EmbeddingGemma 2 int8 + ORT 1.31.0, FAT-5 / FAT-13)

Measured with `ORT_DISABLE_TELEMETRY=1 FATFISH_EVAL_QUANT_CHECK=1` against the
pinned `embeddinggemma-2-int8-256` (`d06edd601f85`) and NuGet ORT 1.31.0
(`libonnxruntime.dylib`), using query-local raw-cosine MAD extreme-value gating
(`EV_ALPHA = 0.02`, `ROBUST_SCALE_FLOOR = 0.025`) with centered-cosine ranking
on admitted candidates:

### v1 (`N=38` corpus, `backfill=36`, 40 queries)

| type | n | recall@5 | recall@10 | MRR |
|---|---:|---:|---:|---:|
| all | 33 | 0.86 | 0.86 | 0.85 |
| exact-term | 12 | 1.00 | 1.00 | 1.00 |
| paraphrase | 8 | 0.42 | 0.42 | 0.50 |
| typo | 7 | 1.00 | 1.00 | 0.93 |
| recency | 6 | 1.00 | 1.00 | 0.92 |

no-answer (n=7): `empty_rate=1.00`, `clean_rate=1.00`.

### v2 (`+200` distractors, `N=240` corpus, `backfill=238`, 55 queries)

| type | n | recall@5 | recall@10 | MRR |
|---|---:|---:|---:|---:|
| all | 35 | 0.90 | 0.90 | 0.88 |
| evergreen | 2 | 1.00 | 1.00 | 1.00 |
| exact-term | 12 | 1.00 | 1.00 | 1.00 |
| paraphrase | 8 | 0.54 | 0.54 | 0.65 |
| typo | 7 | 1.00 | 1.00 | 0.86 |
| recency | 6 | 1.00 | 1.00 | 0.92 |

no-answer (n=20): `empty_rate=1.00`, `clean_rate=1.00`.
Query latency: `p50=176.60 ms`, `p95=186.62 ms`.
Real `i8 vs f32` quantization check: `max_cos_err=0.004401`, `mean_cos_err=0.000803`, `sem_mrr_f32=0.8548`, `sem_mrr_i8=0.8548` (`mrr_delta=0.00000`).
