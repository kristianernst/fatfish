# Specification validation report

**Run:** September 11, 2026. **Scope:** document, schemas, synthetic fixtures, and illustrative SQL only. No macOS recorder has been implemented or tested by this handoff.

| Check | Result | Evidence / scope |
|---|---|---|
| observation schema | PASS | Draft 2020-12 schema validation. |
| text-payload schema | PASS | Draft 2020-12 schema validation. |
| gap schema | PASS | Draft 2020-12 schema validation. |
| gap.json | PASS | Valid with explicit UUID/date-time format checks. |
| observation-image.json | PASS | Valid with explicit UUID/date-time format checks. |
| observation-paired.json | PASS | Valid with explicit UUID/date-time format checks. |
| observation-text.json | PASS | Valid with explicit UUID/date-time format checks. |
| text-payload.json | PASS | Valid with explicit UUID/date-time format checks. |
| Example semantic constraints | PASS | Intervals, clock IDs, modality pairing, crop/mask bounds, review age, attribution defaults. |
| UTF-8 payload accounting | PASS | 125 approved text bytes; block identifiers unique. |
| PNG payload fixture | PASS | 27,968 bytes; 1,000 × 600 RGB; opaque mask verified; synthetic only. |
| Six schema negative tests | PASS | Private mode, UUID, timestamp, unknown field, missing review, oversized image rejected. |
| Four semantic negative tests | PASS | Duplicate modality, out-of-bounds mask, status inconsistency and stale review rejected. |
| TOML defaults | PASS | Parses; capture and visuals disabled; no active grants; byte limits and retention agree with spec. |
| Illustrative SQL migration | PASS | Executed unchanged in ordinary in-memory SQLite 3.46.1, including FTS secure-delete. NOT SQLCipher. |
| SQLite structural constraints | PASS | Cross-workspace source reference and duplicate submission rejected; scoped FTS entry searchable. |
| SQLite transaction scenarios | PASS | Rollback restores evidence/search; explicit FTS deletion and reference cascade remove live record. NOT forensic erasure. |
| Acceptance matrix | PASS | 33 unique test/spike identifiers; native execution remains NOT RUN. |
| Document dependencies | PASS | Five local SVG figures exist; 26 source identifiers resolve to the source register. |

## Not run — required before a product release

All native acceptance tests and SP-01 through SP-06 are **NOT RUN**. SQLCipher encryption, plaintext-artifact absence, real accessibility coverage, screen-lock behavior, ScreenCaptureKit isolation, browser identity races, signed-build Keychain behavior, performance targets, power consumption, crash recovery on the actual app, 8-hour capture and 72-hour soak are not established by these checks.

The PNG is synthetic; validating its mask and metadata does not validate a real screenshot/redaction pipeline. Ordinary SQLite tests are structural tests, not tests of SQLCipher, its bundled SQLite patch level, encrypted WAL contents, or physical erasure. JSON Schema validates shape, not provenance, authorization, or implementation behavior.

## Document rendering checks

The final PDF has 35 pages. All pages were rendered with Poppler and visually reviewed in contact sheets; figure/detail pages were also inspected at larger size. Text-bounds checks found no spans outside the intended side margins. The HTML was rendered in Chromium from its self-contained contents: no HTTP/HTTPS resource requests, missing images, or horizontal table/figure overflow were observed. File-URL navigation was blocked by the test environment's browser policy, so the browser check loaded the same HTML contents directly rather than claiming a file-URL launch test.
