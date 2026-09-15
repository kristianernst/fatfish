# Design verification

- Date: 2026-09-15
- Owner session: `01a0a42b-a85e-7c40-9c8d-9b1ed9f830a1`
- Base: GitHub main `ef9e2dad841a78579a7f4cac2e1d52cf541c4ba8`
- Branch: `codex/bra-50-owner-design`
- Scope: design documentation, Paper exports and the focused Paper handoff skill.

## Observed design evidence

Kristian's binding redirect replaces the feed with a thin central timeline, continuous left docking and rich right-hand context. The supplied Grok Bot screenshot was opened and studied for dark glass material, rounded inputs and restrained chrome. All ten existing boards were rebuilt; an eleventh motion storyboard was added in the same editable Paper file. Earlier light and dark-feed exports are superseded.

Paper reports **fatfish — Context · M1.6**, **11 artboards**, **935 nodes** and **57 tokens**, hash `e77114a4`. The updated file, selected evidence board, source text and rendered canvas were verified in native Paper.app through Accessibility and a screenshot. Tokens were exported directly from Paper. Working indicators were released after export.

Every board was inspected as a rendered Paper screenshot, with targeted corrections for fit, duplicate navigation, a date/filter collision and a footer touching right-hand content. Final JPEGs were recaptured after content and token changes settled. Independent review caught three substantive details, all corrected: image consent precedes acquisition but frozen-candidate review precedes saving; inactive cues have an explicit 80 ms crossfade while app icons stay fixed; the bulk Forget example states that selected 10:36 remains outside its 10:40–10:45 scope.

| Review area | Evidence |
|---|---|
| Spatial model | 1 pt spine at 50% of a 960 pt window; selected icon center moves from x480 to x120, preserving y |
| Identity | 24 pt local app icons, time and cue move together; origin is a noninteractive 7 pt marker |
| Material | Dark default; no filled left dock, large context card or heavy toolbar; small glass controls and menu |
| Search | 48 pt height / 24 pt radius; focus specimen and scoped phrase results |
| Progressive disclosure | Evidence, Share, Forget and provenance stay in the right context; no inline feed expansion |
| State | Honest gap, independent modalities, acknowledged pause, exact deletion scope, invalidated preview cleared |
| Sharing | Exact 58-character text preview, metadata Off, named Clipboard or file destination and explicit commit |
| Contrast | Lowest documented small-text case 4.736:1; functional checkbox boundary 3.624:1 |

Contrast calculations use sRGB alpha composition over black and white. Native menu glass requires a 65% black underlay before the 72% charcoal tint and at most one 8% white control layer. Omitting the underlay does not meet the stated result. Reduced Transparency uses solid fallbacks.

Paper's backdrop filter previously softened sibling board labels. Exports use translucent fills, a subtle canvas light gradient and shadows to depict the material. Native blur remains unverified design intent. The reliable export and absolute-frame workflow is recorded in the Paper handoff skill.

## Export verification

All eleven image files are actual **JPEG**, width **1100 px**. Heights for boards 00–10 are **920, 926, 920, 1080, 1084, 1046, 1042, 920, 926, 1146, 920 px**. Variable height preserves complete controls and readable annotations.

The **11-page PDF** was exported by Paper, parsed with `pypdf` and rendered with macOS PDFKit. Root inspected pages 1–5 and final page 7. The independent Codex reviewer inspected pages 6–11 and reported no further findings in that visual pass; the later GitHub review found the two handoff defects documented below. The final export changes only page 7's duplicate navigation; other final rendered pages are byte-identical to the reviewed render. Board order is 00–10. PDF width is approximately 824.88 points. This is a static review copy, not an interactive prototype.

The durable Documents folder and Bobby's `dark-profile` folder are listed in the README. Their JPEGs match the repository bytes. The local `.webloc` opens the editable Paper source; no standalone editable `.paper` export is claimed.

## Repository and artifact checks

```sh
sh scripts/check.sh
shasum -a 256 -c SHA256SUMS.txt
git diff --check ef9e2dad841a78579a7f4cac2e1d52cf541c4ba8
```

The repository check passed after the timeline rebuild: formatting, Clippy, tests, synthetic fixtures and the ad-hoc signed macOS probe build. Fixtures report `capture_enabled: false` and `native_gates: NOT_ESTABLISHED`. Root archive checksums passed unchanged. No real recording permission was enabled.

All 57 JSON/CSS token names and values agree. Native color, type, spacing, radius and container values match their exported counterparts; native geometry, motion, materials and elevation are documented separately. JSON parses, local Markdown links resolve, JPEG dimensions and PDF page count were checked. The Paper handoff skill validates. Verify the design artifact manifest from this directory with `shasum -a 256 -c SHA256SUMS.txt`.

## Review corrections after `026fd3a`

Both GitHub Codex P2 findings on `026fd3a` were valid. These corrections affect the native token mapping and export contract; all eleven JPEGs and the PDF remain byte-identical to that revision, preserving the center-spine and dark-glass design.

- **Material opacity:** native handoff version 5 removes the redundant `underlayAlpha` and `tintAlpha` fields and references the RGBA tokens directly. A focused calculation reproduced the reported error: multiplying 65% alpha twice yields 42.25% effective opacity and 3.749883:1 small-text contrast in the brightest documented menu composition. Applying token alpha once yields 4.736040:1. This checks the specified composition, not a live native material.
- **Snippet serialization:** the README now defines visible control escapes, line-ending normalization, strict encoding, literal-backslash disambiguation, and preview of the final serialized payload before explicit export. A scratch reference check exercised nine cases: ordinary text, ANSI, bidi controls, literal escape-like text, mixed line endings, TAB/NUL/C1, Unicode line/paragraph separators, a supplementary format scalar, and combining characters with emoji. Three malformed-encoding/surrogate cases were rejected. The ordinary sample remains 58 characters. Preview strings and outgoing UTF-8 bytes matched in the reference exercise; this does not test a production serializer, clipboard or file exporter.

`sh scripts/check.sh` passed again after these corrections, including the synthetic fixtures and signed macOS probe build. JSON/token consistency, local links, artifact checksums and `git diff --check` passed. No capture or journal implementation changed.

## Review gate and limits

PR #23 requests `@codex review` on the new timeline head. Current-head review and CI evidence belong on the PR and BRA-50; a queued review is not a clean result. Actions previously could not start because of an account billing/spending-limit block, tracked in BRA-55. This is independent of design acceptance. Kristian owns merges.

This establishes a reviewable design profile and motion contract. Live native materials, transitions, performance, keyboard/VoiceOver behavior, capture safety, search, export authorization, deletion and usability acceptance remain unimplemented and untested. Minimum-width adaptation, a full light theme, detailed enrollment/candidate review and retention editors need later work. No production shell or browser UI was built. No BRA-45 journal implementation file changed.
