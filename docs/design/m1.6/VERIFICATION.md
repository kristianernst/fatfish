# Product renderer verification

- Date: 2026-09-15
- Owner session: `01a0a42b-a85e-7c40-9c8d-9b1ed9f830a1`
- Branch: `codex/bra-50-owner-design`, PR #23
- Scope: Paper product screens, exports, tokens, documentation and synthetic display fixtures. No BRA-45 journal implementation changes.

## Observed design evidence

The current Paper file is **fatfish — Context · M1.6**: **11 artboards**, **1,182 nodes**, **57 tokens**, hash `0f3cccb1`. The file and product screens were inspected in native Paper.app through Accessibility and screenshots. Paper remains the editable source; JPEG/PDF exports are static review copies.

| Review area | Evidence |
|---|---|
| Product windows | Seven 1440 × 900 context states; 320 × 314 capture menu; two 780 × 720 preferences states; 780 × 810 advanced state |
| Time groups | Fixed UTC minute ranges; Chrome / Notes / TextEdit +2 represents five recorded apps; gaps expose no source identity |
| Whole-spine movement | Browse x344 → selected x28; six cluster centers preserve y192/282/372/462/552/642 |
| Stacked context | Chrome and Notes visible together; complete five-app navigation including Safari and Finder; reviewed local crop |
| Individual capture | Approved label/locator, local 24 pt app icon, source kind/origin/profile, wall interval and duration, independent modalities; six text roles in Details |
| Secondary depth | Quality/reasons, trigger, adjacency, grant labels, adapter and per-modality expiry |
| Search | 40 pt high / 20 pt radius; one retained-text phrase match in one scoped range |
| Stop | Pause in every active product window, including Context, Share and Settings; acknowledged Paused / Resume in Forget; overlays leave chrome available |
| Actions | Explicit text-only Share, exact preview and Clipboard/file commit; Forget targets one observation with six blocks / one crop |
| Preferences | Device-wide 8 GiB store; Personal 30-day text/metadata and 7-day images; unavailable usage; Advanced collapsed by default |
| Shorter retention | Scoped 30 → 7 day preview, cutoff, 136 text captures / zero images / estimated 24 MiB; Cancel or Apply & delete text |
| Material | Unfilled context/rails, dark glass chrome, restrained accents and soft temporary sheets; rare functional borders |

Final saved JPEGs were visually reviewed, including the repaired five-app list and Search header. All 11 PDF pages were rendered through macOS PDFKit and reviewed. A second Codex agent reviewed the grouping/preferences contract and the exported screens. This review corrected a hard-denied Terminal sample, device-wide quota wording and near-limit capture behavior before handoff.

**Export regression:** an earlier raster export omitted Pause despite correct nodes; later exports omitted Finder or Search controls. The affected boards were recaptured and the final saved pixels inspected. OCR supplemented visual checks but returned a false empty result for the sparse Search screen. A correct node tree or an earlier screenshot is not treated as proof of the final file. The P2 is addressed by explicit fixed-size title-bar frames plus visible Pause in the final artifacts.

The next head review also flagged the overlay JPEGs. Share, file export and retention confirmation were therefore exported again as lossless Paper PNGs and their JPEGs converted from those same pixels. Both formats are included; Pause is visible at the top right in each, independently confirmed by visual inspection and OCR of the saved JPEGs. The format conversion only supplies a dark matte for transparent corners; it does not add or reconstruct controls. The Paper layout and already-reviewed PDF are unchanged.

## Grouping and schema proof

[time-groups.md](time-groups.md) defines browse references without changing one-app observation storage. A scratch reference exercise checked UTC boundaries and offsets, start-only membership despite transitive overlap, latest-start ordering, bundle-ID ties, profile collapse, icon fallback, scope/query/modality/read-authorization filtering and retention changes. The overflow fixture has **14 eligible distinct apps and +11**, even when only ten rows render. Gap-only, failed-only and expired-only entries contribute no icon or count. The five-app fixture produces the exact pictured order and +2.

[context-probe.md](context-probe.md) maps the observation/text contracts and journal joins. The rich observation and text fixtures validate against Draft 2020-12 schemas with format checking. The six roles are heading, paragraph, code, label, message and draft: **353 UTF-8 text bytes**. The selected message serializes to **58 Unicode scalars / 58 UTF-8 bytes**.

The enclosing observation spans 280 ms; text and image each take 80 ms, with starts 200 ms apart. The image is the existing 1000 × 600 PNG fixture, 27,968 encoded bytes, with its rasterized opaque mask. Display joins and multi-app references are synthetic, not active grants or real journal records. Preference defaults agree with `examples/policy.example.toml`; the proposed seven-day cutoff matches the fixture's as-of time. Editable ranges remain explicitly unvalidated and advanced values read-only.

## Tokens and prior P2 regressions

All **57** JSON/CSS token names and values agree. Native version **7** matches the exported color/type/spacing/radius/container values and adds grouping/preferences intent. The token hash is unchanged because this revision changes composition and interaction contracts, not the palette.

RGBA alpha is applied once. Repeating the underlay's 65% alpha gives 42.25% effective opacity and **3.749883:1** secondary-text contrast in the brightest specified menu composition. Applying it once yields **4.736040:1**. The floating sheet tint plus underlay yields **7.164778:1**, or **5.582189:1** with one white control layer, over white. These are sRGB composition checks, not live native measurements. Bounded underlay/tint/shadow replaces Paper backdrop blur, which previously bled outside sheets; native blur remains an implementation candidate.

The documented safe serializer still passes nine reference cases: ordinary text, ANSI, bidi, literal escape-like text, line endings, TAB/NUL/C1, Unicode separators, supplementary format scalars, combining text/emoji. Three malformed encoding/surrogate inputs are rejected. Exact preview and outgoing bytes agree; no production serializer, clipboard or exporter was implemented.

## Local checks and durable copies

```sh
sh scripts/check.sh
shasum -a 256 -c SHA256SUMS.txt
git diff --check
# Artifact manifest, from docs/design/m1.6:
shasum -a 256 -c SHA256SUMS.txt
```

`sh scripts/check.sh` passed: formatting, Clippy, tests, synthetic fixtures and the ad-hoc signed macOS probe build. Capture remains disabled and native gates are not established. Root archive hashes passed unchanged. JSON, schema checks, token agreement, local Markdown links and image/PDF dimensions passed.

The PDF has **11 pages** in screen order. JPEGs retain their actual JPEG encoding. [SHA256SUMS.txt](SHA256SUMS.txt) covers 11 JPEGs, three lossless overlay PNGs, the PDF, three token exports and six display fixtures (**24 files**). Copies in Documents and the three Bobby screenshot destinations match repository bytes. Paths are in the [README](README.md). Scratch proof logs: `/tmp/bra50-groups-check.log`, `/tmp/bra50-groups-verify.log`, `/tmp/bra50-overlay-final-ocr.jsonl`; reference grouping exercise: `/tmp/bra50-time-group-verify.py`.

## Review gate and limits

This revision requires its own current-head `@codex review`; previous results do not cover the new artifacts. PR #23 and BRA-50 hold live review/CI evidence. Stage remains Working until review is clean. Hosted Actions have previously been blocked by account billing/spending limits, tracked in BRA-55; local checks are not hosted CI success.

No production shell, capture, grouping/search engine, preferences controller, export, deletion or permission enforcement was built. Motion, scrolling, keyboard/VoiceOver, minimum-width adaptation, native materials and usability acceptance remain implementation tests. Full light appearance and enrollment/grant editors remain deferred. Kristian owns merges; no merge is performed.
