# Search quality: lexical vs hybrid (FAT-5)

`scripts/bench-quality.py` measures how well `fatfish search` and
`fatfish context` find labelled items in a synthetic journal, with bm25 only
and with EmbeddingGemma 2 fused in. It drives the release CLI with a temp
`--home`, so the numbers include process start and, for hybrid, the model load.

## Corpus and queries

- `tests/fixtures/search-quality/labelled.jsonl`: 51 hand-written items, 17
  topics with 3 items each, spread over git, shell, notes and transcripts.
- 3000 filler items from a fixed seed (`--seed 5`): git 4/11, shell 3/11,
  notes 2/11, transcripts 2/11, from templates about unrelated components. Git
  commit times are spread over the last 29 days; the rest are dated at ingest.
- `tests/fixtures/search-quality/queries.json`: 37 queries. Each topic has a
  keyword query that shares words with some of its items ("stripe webhook
  signature") and a paraphrase that mostly doesn't ("payment provider
  callbacks rejected as forged"). 3 negative queries have no relevant item.

Recall@k is the share of a query's 3 relevant items in the top k. MRR uses the
first relevant item in the top 10 (0 if none). `search` runs with
`--json --limit 10`; `context` with `--budget 4000`, in printed order. Latency
is wall time per CLI call, each query run twice after one warm-up call.

## Run

```sh
python3 scripts/bench-quality.py --lexical-only          # ~5 s, no model
python3 scripts/bench-quality.py --model DIR --runtime FILE --repeat 2   # ~14 min
```

`DIR` and `FILE` are the downloads from [../embeddings.md](../embeddings.md).
The embed path is timed in process by the ignored
`journal::tests::hybrid::real_model_smoke` test (`FATFISH_BENCH_TEXTS`): 37
queries and 200 documents, after one warm-up, without the per-call model load.

## Results

2708894 plus this change, Linux x86_64, 8 vCPU, release build, ORT 1.31.0,
3051 items, 37 queries, seed 5, `--repeat 2`:

| pass | mode | queries | recall@5 | recall@10 | MRR | zero hits | p50 ms | p95 ms |
|---|---|---|---|---|---|---|---|---|
| lexical | search | all (34) | 0.22 | 0.22 | 0.50 | 17 | 4 | 6 |
| lexical | search | keyword (17) | 0.43 | 0.43 | 1.00 | 0 | | |
| lexical | search | paraphrase (17) | 0.00 | 0.00 | 0.00 | 17 | | |
| lexical | context | all (34) | 0.48 | 0.48 | 0.78 | 0 | 50 | 58 |
| lexical | context | keyword (17) | 0.65 | 0.65 | 1.00 | 0 | | |
| lexical | context | paraphrase (17) | 0.31 | 0.31 | 0.56 | 0 | | |
| hybrid | search | all (34) | 0.61 | 0.69 | 0.88 | 0 | 1214 | 1371 |
| hybrid | search | keyword (17) | 0.78 | 0.86 | 1.00 | 0 | | |
| hybrid | search | paraphrase (17) | 0.43 | 0.51 | 0.76 | 0 | | |
| hybrid | context | all (34) | 0.65 | 0.69 | 0.87 | 0 | 1411 | 1572 |
| hybrid | context | keyword (17) | 0.80 | 0.82 | 1.00 | 0 | | |
| hybrid | context | paraphrase (17) | 0.49 | 0.55 | 0.73 | 0 | | |

| embed path | n | p50 ms | p95 ms |
|---|---|---|---|
| model load (once per process) | 1 | 1031 | |
| `embed_query` | 37 | 234 | 246 |
| `embed_document` | 200 | 246 | 284 |
| `embed --backfill`, whole corpus | 3051 | 188 per item (573 s total) | |

Hits returned for the 3 negative queries (should be 0):

| pass | search | context |
|---|---|---|
| lexical | 0, 0, 0 | 56, 0, 0 ("chart" matches filler) |
| hybrid | 10, 10, 10 | 81, 91, 65 |

## What it shows

- Hybrid search finds paraphrases that bm25 search can't: search needs every
  term, so 17 of 17 paraphrases return nothing lexically. Hybrid recall@10 on
  paraphrases is still only 0.51.
- Hybrid also lifts keyword queries (search recall@10 0.43 to 0.86), because
  items that share the topic but not every term come back.
- The cosine floor (`MIN_COSINE` 0.3) lets everything through: every negative
  query fills its 10 search slots and most of the context budget.
- A hybrid query costs ~1.2 s, ~1 s of it loading the model in each process.
  An embed costs ~235 ms whatever the length, which points at fixed per-run
  cost in the graph rather than tokens.
