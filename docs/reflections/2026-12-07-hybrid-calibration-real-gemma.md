# Real EmbeddingGemma 2 hybrid calibration: clustered `-mean` false positives and Q3 breakdown

- Date: 2026-12-07
- Session: PR queue housekeeping & FAT-5/FAT-13 real-model calibration on Mac Studio (arm64)
- Related issue: FAT-5, FAT-13
- Area: `src/journal/hybrid.rs`, `src/engine/mod.rs`

## What we hit

1. **`Engine::backfill` dropped its `WallClock`:** `Engine::backfill(paths, clock, wait)` passed `clock` into `open_waiting`, then called `journal::backfill_installed`, which opened the journal with real system time (`clock: None`). Any journal pinned >30 days in the past (including `examples/search-eval.rs`, pinned to `2026-11-06`) had all rows expired on open before backfill could encode them (`backfill encoded 0 payloads`).
2. **Centered-cosine gating collapsed `no-answer` `clean_rate` to `0.20` on real EmbeddingGemma 2 (`v2`, `+200` distractors) and `0.57` on `v1` (`N=36`):** Re-normalizing `(v - mean) / ||v - mean||` worked on `SyntheticConeEncoder` (where every doc sat symmetrically at the same angle from one cone axis), but on a clustered real corpus (`(q - μ)·(d - μ) = q·d - q·μ - d·μ + ||μ||²`), out-of-cluster `no-answer` queries (`q·μ` small) and off-topic notes (`d·μ` small) both point in `-mean`, inflating unrelated `0.65` raw cosines into `+0.42` centered cosines (`z_ctr = 4.0–6.5`).
3. **Upper-quartile (`Q3`) scale broke down on small corpora (`v1`, `N=36`):** When a topic (`fatfish`) spans ~25% of a small corpus, `Q3` lands inside the matching cluster and doubles estimated scale (`0.062` vs MAD `0.030`), clipping real typo/paraphrase queries.

## Why it matters

Real user journals are inherently clustered (mostly one active project plus scattered off-topic notes), and fresh journals start small. Synthetic uniform cones missed both failure modes; only live EmbeddingGemma 2 runs exposed them.

## Options / tradeoffs

- **Chosen:** Thread `clock` through `backfill_installed_at` / `backfill_at` / `backfill_with`. Gate admission on query-local **raw cosine** z-scores using pure 50%-breakdown MAD (`1.4826 * MAD`, `ROBUST_SCALE_FLOOR = 0.025`, `EV_ALPHA = 0.02`), then rank admitted candidates by **centered cosine** (`>= 0.15`) to keep hub-distractor suppression without manufacturing `-mean` false positives.
- **Measured result on real EmbeddingGemma 2:**
  - `v1` (`N=36`): `all` recall@5 `0.80 -> 0.86`, MRR `0.79 -> 0.85`, `typo` `0.86 -> 1.00`, `paraphrase` `0.29 -> 0.42`, `no-answer` `clean_rate` `0.57 -> 1.00` (7/7).
  - `v2` (`+200` distractors, `N=238`): `all` recall@5 `0.90`, MRR `0.87 -> 0.88`, `no-answer` `clean_rate` `0.20 -> 1.00` (20/20), real `i8 vs f32` `mean_cos_err = 0.000803`, `mrr_delta = 0.00000`.
  - `synthetic-hybrid` (`N=2040`): unchanged `0.96` recall@5 / `0.90` MRR / `1.00` clean.

## Recommended next step

Keep real EmbeddingGemma 2 `v1` + `v2` evals in any future embedding/fusion PR; do not rely solely on uniform synthetic cones when tuning admission gates.
