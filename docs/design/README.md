# Design notes

- [Hybrid search](hybrid-search.md) — BM25 + local EmbeddingGemma 2 (256d `int8`) via ONNX Runtime 1.31.0, telemetry hardening, and storage layout.
- [Search quality eval](search-eval.md) — synthetic `search-eval` harness (`v1` lexical and calibrated `v1`/`v2` real EmbeddingGemma 2 baselines).
- [Linux window capture as-built](linux-capture-as-built.md) — X11/Wayland AT-SPI capture via `fatfish-walker`.
- [FAT-1 key-file migration test plan](fat1-migration-test-plan.md) — owner-only `0600` key file invariants and crash recovery tests.
- [Reproducible release builds](reproducible-release.md) — deterministic build flags (`SOURCE_DATE_EPOCH`, path remapping) and verification.
