# Search quality eval (FAT-5)

Measurement only. A fixed synthetic corpus is ingested through the real
`Engine::ingest` path into a temp journal under a pinned clock, then the
current `fatfish` search (bm25 on main; hybrid when a model is installed) is
scored for recall@5, recall@10 and MRR. Scores never fail `check.sh`; a
broken harness does.

This is separate from Ryan's #265 `bench-quality.py` (lexical vs hybrid with
EmbeddingGemma). Keep both: this one is the cheap check.sh baseline; that one
is the hybrid quality lane.

## Run

```sh
sh scripts/search-eval.sh
# or: cargo run --locked --quiet --example search-eval
```

The harness is a Cargo **example** (`examples/search-eval.rs`), not a product
`[[bin]]`, so `cargo install`, `package.sh` and `repro-release.sh` do not ship it.


Pinned clock after ingest: `2026-11-06T12:00:00Z`. Corpus times are within the
30-day window ending there. Notes have no `captured` field (ingest forbids
it); `corpus.captured_at.json` tells the harness when to advance the
`ManualClock` before each note line. Git / shell / transcript / codex / cursor
lines carry `captured` on the ingest JSON itself.

## Fixtures

| File | Role |
|---|---|
| `tests/fixtures/search-eval/corpus.jsonl` | Labelled ingest lines; stable `ref` is the hit id |
| `tests/fixtures/search-eval/corpus.captured_at.json` | `ref` → RFC 3339 time for the pinned clock |
| `tests/fixtures/search-eval/queries.json` | Cases with `id`, `type`, `query`, `expected` (refs) |

Case types: `exact-term`, `paraphrase`, `typo`, `recency`, `no-answer`. The labels and corpus are frozen; any change bumps an eval version
printed at the top of the report (currently `search-eval v1`).
 Queries
must be at most 8 whitespace terms (`inspector_query_invalid` otherwise).

## Scoring

For types other than `no-answer`:

- **recall@k** = (expected refs in the top k) / (number of expected refs)
- **MRR** = 1 / rank of the first expected ref in the top 10, else 0

Averages are over queries of that type (and over `all`).

For `no-answer` (`expected: []`):

- **empty_rate** = share of queries that return zero hits
- **clean_rate** = share whose top 10 contains no labelled corpus `ref`

Those queries are excluded from recall/MRR averages.

## Add a case

1. Add a corpus line with a new stable `ref` (and a time in
   `corpus.captured_at.json`). For `note` / `window`, omit `captured` on the
   JSONL line. For other feeders, set `captured` to the same time.
2. Add a query object in `queries.json` with `type` and `expected` refs.
3. Keep the query ≤ 8 terms. Use synthetic text only.
4. Re-run `sh scripts/search-eval.sh` and update the baseline table in the PR
   or in this note if the numbers are meant to move.

## Ryan: run against #265

On a checkout of `ryan/fat-5-search-quality` (or with that branch merged):

```sh
git fetch origin ryan/fat-5-search-quality
git checkout -B try-search-eval origin/ryan/fat-5-search-quality
# cherry-pick or merge kristian/fat-5-search-eval if it is not on the branch yet
sh scripts/search-eval.sh
```

Compare the printed table to the main baseline in the FAT-5 search-eval PR.
Hybrid on #265 may lift `paraphrase` / `typo` without changing this harness.
For the heavier lexical-vs-hybrid bench with the real model, use
`python3 scripts/bench-quality.py` from #265 instead.

## Baseline (main @ a2d5ba6, Linux x86_64, lexical bm25)

| type | n | recall@5 | recall@10 | MRR |
|---|---:|---:|---:|---:|
| all | 33 | 0.53 | 0.53 | 0.53 |
| exact-term | 12 | 0.96 | 0.96 | 1.00 |
| paraphrase | 8 | 0.00 | 0.00 | 0.00 |
| typo | 7 | 0.00 | 0.00 | 0.00 |
| recency | 6 | 1.00 | 1.00 | 0.92 |

no-answer (n=7): empty_rate=1.00, clean_rate=1.00.

Paraphrase and typo stay at zero under lexical search; that is the gap hybrid
(#265) is meant to move.
