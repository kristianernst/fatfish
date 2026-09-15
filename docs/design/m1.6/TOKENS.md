# Dark-first design tokens

The live Paper file is the source for **57 tokens**. [Paper JSON](tokens.paper.json) and [CSS](tokens.css) are exact exports; [native JSON](tokens.native.json) adds geometry, motion, material and accessibility intent for a later SwiftUI implementation. Native handoff version 5 uses token alpha as the single opacity source for materials.

Paper token hash: `e77114a4`. All dimensions map from Paper pixels to **logical macOS points**, not physical display pixels. Use native system controls and fonts; these are design values, not production SwiftUI code.

## Color

Mood: smoked glass. The dark foundation carries the content; small controls catch the light. Pale blue is reserved for action/focus. No large colored components, filled timeline rail or tinted context panel.

| Token | Value | Role |
|---|---|---|
| `--color-canvas` | `#101113` | Dark window foundation |
| `--color-surface` | `#1C1E22` | Solid secondary fallback |
| `--color-ink` | `#F5F6F7` | Primary text / bright action |
| `--color-muted` | `#BFC2C9` | Secondary text |
| `--color-accent` | `#9DC4FF` | Contextual action / origin marker |
| `--color-accent-soft` | `#1D3554` | Reserved small accent state |
| `--color-selection` | `#32435B` | Selected words / search match only |
| `--color-on-accent` | `#101113` | Text on bright neutral action |
| `--color-warning` | `#E8BF7A` | Unconfirmed or limited state |
| `--color-warning-soft` | `#403322` | Reserved small warning state |
| `--color-danger` | `#FFAAAA` | Destructive action text |
| `--color-danger-soft` | `#472C30` | Destructive button only |
| `--color-glass` | `rgb(24 26 29 / 72%)` | Small menu tint, lower stop |
| `--color-floating` | `rgb(44 47 53 / 92%)` | Reserved compact transient surface |
| `--color-control` | `rgb(255 255 255 / 8%)` | Search and small controls |
| `--color-well` | `rgb(0 0 0 / 16%)` | Dark inset / saved-image specimen |
| `--color-focus` | `#ADD1FF` | Functional focus ring |
| `--color-edge` | `#9096A2` | Checkbox / increased contrast boundary |
| `--color-glass-highlight` | `rgb(48 51 57 / 72%)` | Small menu tint, upper stop |
| `--color-axis` | `#4D525A` | Decorative 1 pt spine, never the only selection cue |
| `--color-material-underlay` | `rgb(0 0 0 / 65%)` | Native contrast scrim behind glass over unknown content |

## Type

Paper uses locally verified Helvetica Neue and Menlo. Map to `.system` and system monospaced text later; Paper medium maps to native semibold. Do not ship a copied font. Display is for presentation boards; product content tops out at title.

| Role | Size / line-height intent |
|---|---|
| caption | 12 / 18 pt |
| label | 13 / 20 pt |
| body | 15 / 24 pt |
| section | 20 / 28 pt |
| title | 28 / 36 pt |
| display | 40 / 46 pt |

Weights: regular 400, medium 500, bold 700. Tracking: body `0em`, title `-0.025em`. Native font metrics determine actual line height; preserve wrapping and legibility under larger text settings.

## Space, radius and geometry

| Group | Values |
|---|---|
| Spacing steps | 4, 8, 12, 16, 24, 32 pt |
| Control / search | radius 17 / 24 pt; height 34 / 48 pt |
| Text selection | radius 3 pt; never a full-row fill |
| Menu / native window / pill | radius 24 / 28 / 999 pt |
| Target / minimum window | 960 / 880 pt |
| Menu / right context | 320 / 392 pt at target width |
| Spine / dock | 50% / 12.5% of window width |
| Context | starts 56 pt right of spine; ends 32 pt before window edge |
| Timeline | 1 pt axis, 24 pt app icons, 7 pt noninteractive origin marker |
| Pointer / focus | minimum 32 pt target; 2 pt ring + 3 pt offset |

`--container-sheet` is a compatibility alias for the 392 pt right confirmation area; it does not authorize a large modal plate. `--breakpoint-compact` equals the 880 pt minimum supported window. At 880 pt the right reading width is 352 pt; narrower layouts are deferred. Larger text wraps and scrolls. The 90 pt point spacing in the specimen is a reading rhythm, not a duration or productivity scale.

Source icons resolve existing `bundle_id` with `NSWorkspace`. The 24 pt icon sits in a minimum 32 pt transparent hit target. Unknown source identity uses a muted local placeholder with an accessible name. Icons are view metadata, not a new journal field; never fetch remote favicons.

## Material and elevation

The content, left dock and right reading area are unfilled. The dark foundation has a subtle light gradient in Paper. Small search/buttons use white at 8%; the menu uses a 72% charcoal tint. Over unknown native desktop content, place the 65% black underlay behind that tint before rendering text. This limits the brightest composite without requiring borders. Never omit the underlay and claim the same contrast result.

Resolve `underlayToken`, `tintTokens` and control colors as RGBA and use their embedded alpha **once**. `material-underlay` already supplies 65%; `glass-highlight` and `glass` already supply 72%. There is no additional `underlayAlpha` or `tintAlpha` multiplier. For example, apply the resolved underlay color directly, without another `.opacity(0.65)` on its layer or group. Elevation uses opaque black plus its separate shadow opacity and does not alter material alpha.

| Surface | Paper shadow | Native candidate | Reduced Transparency |
|---|---|---|---|
| Content / dock | none | none | `#101113` |
| Search | black 20%, y 6, blur 24 | radius 12, y 6 | `#41444A` |
| Menu | black 40%, y 16, blur 48 | radius 24, y 16; backdrop blur 30 | `#25282D` |
| Well | none | none | `#212327` |

Prefer native menu elevation. Blur and shadow numbers are separate candidate parameters, not a proven CSS-to-SwiftUI equivalence. Paper's backdrop filter softened sibling labels, so final exports do not apply it. Native material and accessibility behavior require separate verification.

## Motion

| Transition | Intent |
|---|---|
| Spine → left dock | 220 ms, `cubic-bezier(0.2, 0.8, 0.2, 1)`; icon/time/cue remain one object at the same y |
| Right context | 120 ms fade after the selected identity is established; never gate input on motion |
| Interrupt / reverse | retarget immediately from current presentation position; no queued animations |
| Reduced Motion | immediate placement with focus and selection preserved |
| Expiry / acknowledged Forget | clear content and animation snapshots immediately; no exit animation |

No spring bounce, sound, capture pulse or decorative entrance replay. Board 10 is a static storyboard, not measured interaction proof.

## Contrast verification

Calculated in sRGB with alpha compositing. Small text requires at least 4.5:1; functional boundaries at least 3:1. The decorative axis may be quieter because app icons, text, focus and selection names carry meaning. The native glass calculation includes the underlay and at most one white control layer.

| Pair / composition | Ratio |
|---|---|
| Primary / canvas | 17.46:1 |
| Secondary / canvas | 10.59:1 |
| Secondary / text selection | 5.64:1 |
| Action / canvas | 10.59:1 |
| Warning / canvas | 10.94:1 |
| Destructive / danger-soft | 6.93:1 |
| Dark / bright action | 17.46:1 |
| Secondary / brightest canvas specimen | 8.82:1 |
| Secondary / glass highlight + underlay over white | 6.04:1 |
| Secondary / one control over glass + underlay over white | 4.74:1 |
| Secondary / glass highlight + underlay over black | 8.64:1 |
| Secondary / one control over glass + underlay over black | 6.77:1 |
| Checkbox edge / glass + underlay over white | 3.62:1 |
| Focus / brightest canvas specimen | 9.99:1 |

Increased Contrast strengthens focus and checkbox boundaries. Reduced Transparency uses the solid values above. A complete light theme is deferred. Live native compositing, VoiceOver and keyboard behavior remain implementation checks.
