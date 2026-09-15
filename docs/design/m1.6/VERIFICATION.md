# Product renderer verification

- Date: 2026-09-15
- Owner session: `01a0a42b-a85e-7c40-9c8d-9b1ed9f830a1`
- Branch: `codex/bra-50-owner-design`, PR #23
- Scope: Paper product screens, exported design artifacts, tokens, documentation and synthetic display fixtures. No BRA-45 journal implementation changes.

## Observed design evidence

Kristian's product-window redirect replaces the presentation boards with **eight product screens**. Browse starts left of center. Selection moves the **whole spine** to the far-left rail and opens a materially richer context. The supplied Grok Bot reference informed the dark chrome, restrained translucency and rounded inputs. The renderer uses progressive disclosure for secondary provenance.

Paper reports **fatfish — Context · M1.6**, **8 artboards**, **945 nodes**, **57 tokens**, hash `0f3cccb1`. The active file and selected Context screen were verified in native Paper.app through Accessibility and a screenshot. The earlier presentation artboards were removed from this file. The current source remains editable in Paper; no standalone editable `.paper` export is claimed.

| Review area | Observed evidence |
|---|---|
| Window | Seven 1440 × 900 owner-window states, plus a 320 × 314 capture menu; no marketing captions inside the windows |
| Whole-spine movement | Browse x344 → selected x28; all six icon centers preserve y192/282/372/462/552/642; no centered origin marker |
| Rich context | Approved title/locator, local Chrome icon, source kind/origin/profile ID, wall interval, independent modalities, six role-labeled blocks and approved image crop |
| Details | Text/image quality, trigger, adjacency and modality timing, resolved grant labels, quiet adapter, per-modality expiry |
| Search | 40 pt height / 20 pt radius, explicit workspace/date scope and one phrase result near the top |
| Stop | Persistent Pause in window and menu; acknowledged Paused / Resume state in the Forget example; overlays leave the title bar available |
| Actions | Text-only Share with exact preview, explicit Clipboard/file commit; Forget names one observation and its six blocks / one crop |
| Material | Unfilled rail/context, soft sheet depth, rare checkbox/focus boundaries; no permanent tinted sidebar |

All eight final JPEGs were visually inspected. Root inspected PDF pages 1–4; an independent Codex reviewer inspected pages 5–8 and all JPEGs. No P1/P2 clipping or fixture contradiction remained in that pass. Review also corrected two state-contract errors in the README: pending feedback does not mean success, and an empty library does not imply capture is disabled.

The actual app is not implemented: these are rendered interaction endpoints. Motion, minimum-width adaptation, native material composition and accessibility behavior are design contracts, not demonstrated runtime behavior.

## Schema and fixture proof

[context-probe.md](context-probe.md) maps the observation/text contracts and journal joins to UI slots. The two rich fixtures validate with Draft 2020-12 JSON Schema and format checking. The six roles are heading, paragraph, code, label, message and draft, with **353 UTF-8 text bytes**. The selected message serializes to **58 Unicode scalars / 58 UTF-8 bytes**.

The observation interval is 280 ms. Text and image each take 80 ms; their starts differ by 200 ms. The image is the existing 1000 × 600 PNG fixture, 27,968 encoded bytes, with its already-rasterized opaque mask. No new image capture or journal record was created. Workspace/grant labels and retention references are explicitly separate synthetic display joins. They are not historical authorization facts or active permissions.

## Export and token proof

The eight image files have actual JPEG encoding. Screens 01–07 are 1440 × 900 pixels; screen 08 is 320 × 314. The Paper-exported PDF has **8 pages** in screen order 01–08. Parsed page sizes are 1080 × 675.12 PDF points for pages 1–7 and 240 × 235.92 for page 8; all pages were rendered through macOS PDFKit for visual inspection.

All **57** JSON/CSS token names and values agree. Native version 6 matches the exported colors, type, spacing, radii, containers and minimum-width intent. Geometry now describes the entire spine moving left; the former partial dock values are gone. The standalone [token table](TOKENS.md) records color, type, space, radius, elevation and native candidates.

The prior opacity fix is retained: resolve RGBA token alpha once. A focused calculation reproduces the regression: multiplying the underlay's 65% alpha twice yields 42.25% effective opacity and **3.749883:1** secondary-text contrast in the brightest specified native menu composition. Applying alpha once yields **4.736040:1**. The sheet's floating tint plus underlay yields **7.164778:1**, or **5.582189:1** with one white control layer, over white. These are sRGB composition checks, not live native material measurements.

Paper's backdrop blur bled outside sheet bounds. Final exports omit that filter and use a bounded 65% black underlay plus 92% floating tint, with a soft shadow. Each color's alpha is applied once. The menu is an opaque static material reference; native blur remains a candidate. Reduced Transparency has solid fallbacks.

The prior safe-serialization fix is also retained. A scratch reference exercise passed nine cases (ordinary text, ANSI, bidi, literal escape-like text, line endings, TAB/NUL/C1, Unicode separators, supplementary format scalar, combining text/emoji) and rejected three malformed-encoding/surrogate inputs. Preview and outgoing bytes matched. This checks the documented contract; no production serializer, clipboard or file exporter was built.

## Local checks and durable copies

```sh
sh scripts/check.sh
shasum -a 256 -c SHA256SUMS.txt
git diff --check
# From docs/design/m1.6:
shasum -a 256 -c SHA256SUMS.txt
```

`sh scripts/check.sh` passed: formatting, Clippy, tests, synthetic fixtures and the ad-hoc signed macOS probe build. Fixtures still report `capture_enabled: false` and `native_gates: NOT_ESTABLISHED`. The root archive checksums passed unchanged. JSON, schema/fixture checks, token agreement, local Markdown links, JPEG dimensions and PDF page count passed. Artifact hashes cover the eight JPEGs, PDF, three token exports and three display fixtures.

The [README](README.md) identifies the editable Paper file, durable Documents bundle and Bobby's current `product/` screenshot folder. Their copied artifacts match repository bytes. Temporary proof logs are `/tmp/bra50-product-check.log` and `/tmp/bra50-product-verify.log`; the durable manifest is [SHA256SUMS.txt](SHA256SUMS.txt).

## Review gate and limits

The new product-renderer head requires its own `@codex review`; the earlier clear review on `b4af076` does not cover this revision. Current-head review and CI evidence belong on PR #23 and BRA-50. A queued review is not a clean result. GitHub Actions previously could not start because of account billing/spending limits, tracked in BRA-55; local checks do not establish hosted CI success.

No production shell, browser adapter, capture path, search engine, export, deletion or permission enforcement was implemented. Native materials, performance, keyboard/VoiceOver, motion and usability acceptance remain to be tested in implementation. Source enrollment, grant/retention editors, minimum-width adaptation and a complete light theme remain deferred. Kristian owns merges; this PR is not merged.
