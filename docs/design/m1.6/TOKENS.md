# Dark-first design tokens

The live Paper file is the source for **57 tokens**. [Paper JSON](tokens.paper.json) and [CSS](tokens.css) are exact exports; [native JSON](tokens.native.json) adds geometry, motion, material and accessibility intent for a later SwiftUI implementation. Native handoff version **7** describes time groups, the whole-spine transition and compact preferences. Token alpha remains the single opacity source for materials.

Paper token hash: `0f3cccb1`. All dimensions map from Paper pixels to **logical macOS points**, not physical display pixels. Use native system controls and fonts; these are design values, not production SwiftUI code.

## Color

Mood: smoked glass. The dark foundation carries the content; small controls catch the light. Pale blue is reserved for action/focus. No large colored components, filled timeline rail or tinted context panel.

| Token | Value | Role |
|---|---|---|
| `--color-canvas` | `#101113` | Dark window foundation |
| `--color-surface` | `#1C1E22` | Solid secondary fallback |
| `--color-ink` | `#F5F6F7` | Primary text / bright action |
| `--color-muted` | `#BFC2C9` | Secondary text |
| `--color-accent` | `#9DC4FF` | Contextual action / selected edge mark |
| `--color-accent-soft` | `#1D3554` | Reserved small accent state |
| `--color-selection` | `#32435B` | Selected words / search match only |
| `--color-on-accent` | `#101113` | Text on bright neutral action |
| `--color-warning` | `#E8BF7A` | Unconfirmed or limited state |
| `--color-warning-soft` | `#403322` | Reserved small warning state |
| `--color-danger` | `#FFAAAA` | Destructive action text |
| `--color-danger-soft` | `#472C30` | Destructive button only |
| `--color-glass` | `rgb(24 26 29 / 72%)` | Small menu tint, lower stop |
| `--color-floating` | `rgb(44 47 53 / 92%)` | Temporary content-attached sheet tint |
| `--color-control` | `rgb(255 255 255 / 8%)` | Search and small controls |
| `--color-well` | `rgb(0 0 0 / 16%)` | Inert outgoing preview inset |
| `--color-focus` | `#ADD1FF` | Functional focus ring |
| `--color-edge` | `#9096A2` | Checkbox / increased contrast boundary |
| `--color-glass-highlight` | `rgb(48 51 57 / 72%)` | Small menu tint, upper stop |
| `--color-axis` | `#4D525A` | Decorative 1 pt spine, never the only selection cue |
| `--color-material-underlay` | `rgb(0 0 0 / 65%)` | Contrast underlay behind floating sheet / native menu tint |

## Type

Paper uses locally verified Helvetica Neue and Menlo. Map to `.system` and system monospaced text later; Paper medium maps to native semibold. Do not ship a copied font. Display is reserved and unused; product content tops out at the 24 pt context title. Window chrome uses 13 pt labels.

| Role | Size / line-height intent |
|---|---|
| caption | 12 / 18 pt |
| label | 13 / 20 pt |
| body | 15 / 22 pt |
| section | 20 / 28 pt |
| title | 24 / 32 pt |
| display | 40 / 46 pt |

Weights: regular 400, medium 500, bold 700. Tracking: body `0em`, title `-0.025em`. Native font metrics determine actual line height; preserve wrapping and legibility under larger text settings.

## Space, radius and geometry

| Group | Values |
|---|---|
| Spacing steps | 4, 8, 12, 16, 24, 32 pt |
| Control / search | radius 16 / 20 pt; height 32 / 40 pt |
| Text selection | radius 3 pt; never a full-row fill |
| Temporary panel / window / pill | radius 18 / 14 / 999 pt |
| Target / proposed minimum window | 1440 × 900 / 1080 pt wide |
| Capture menu / sheet | 320 / 560 pt wide |
| Whole spine: Browse → selected | x344 → x28 at target width; entire axis and every point translate |
| Selected rail | 216 pt, unfilled; no centered origin marker remains |
| Context | x256 to x1400: 1144 pt, with 40 pt trailing space |
| Reading columns | 744 pt text, 80 pt gap, 316 pt image / Details; 4 pt spare inside context |
| Timeline | 1 pt decorative axis, at most 3 × 24 pt app icons plus exhaustive +K, 90 pt specimen rhythm |
| Preferences | 780 × 720 pt; Advanced 780 × 810 pt; confirmation width 620 pt |
| Pointer / focus | minimum 32 pt target; 2 pt ring + 3 pt offset |

`--container-sheet` is the temporary 560 pt content-attached confirmation surface. It leaves title-bar Pause active. `--breakpoint-compact` is the proposed 1080 pt minimum; below 1280 pt, secondary content should enter the evidence scroll flow. Only the 1440 × 900 layout is rendered and verified. Larger text wraps and scrolls. The 90 pt range spacing is a reading rhythm, not a duration or productivity scale.

Source icons resolve existing `bundle_id` with `NSWorkspace`. The 24 pt icon sits in a minimum 32 pt transparent hit target. Unknown source identity uses a muted local placeholder with an accessible name. Icons are view metadata, not a new journal field; never fetch remote favicons.

## Material and elevation

The rail and right reading area are unfilled. The dark foundation uses a subtle `#1C1E22` → `#101113` gradient. Small search/buttons and the compact header use white at 8%. The static menu uses an opaque `#303339` → `#181A1D` gradient as a material reference. Its later native candidate uses the 65% black underlay behind the 72% charcoal tint over unknown desktop content. Never omit the underlay and claim the same contrast result.

Temporary sheets place the same 65% black underlay behind the 92% floating tint, matching bounds and radius. A separate 25% black scrim dims only the context area; it does not cover the title bar. The layers are separate colors, not a repeated opacity on the same color. Sheets retain restrained translucency without making the selected text unreadable.

Resolve `underlayToken`, `tintTokens` and control colors as RGBA and use their embedded alpha **once**. `material-underlay` already supplies 65%; `glass-highlight` and `glass` already supply 72%. There is no additional `underlayAlpha` or `tintAlpha` multiplier. For example, apply the resolved underlay color directly, without another `.opacity(0.65)` on its layer or group. Elevation uses opaque black plus its separate shadow opacity and does not alter material alpha.

| Surface | Paper shadow | Native candidate | Reduced Transparency |
|---|---|---|---|
| Content / rail | none | none | `#101113` |
| Search / controls | none | none | `#41444A` |
| Menu | native-style reference; outer shadow not in cropped export | black 40%, radius 24, y 16; backdrop blur 30 | `#25282D` |
| Sheet | black 50%, y 24, blur 80 | radius 40, y 24; backdrop blur 24 | `#2A2D33` |
| Well | none | none | `#212327` |

Prefer native menu elevation; its CSS shadow intent is black 40%, y16, blur48. Blur and shadow numbers are separate candidate parameters, not a proven CSS-to-SwiftUI equivalence. Paper's backdrop filter bled beyond sheet bounds, so final exports omit it and use the explicit underlay/tint composition. Native materials and accessibility behavior require separate verification.

## Motion

| Transition | Intent |
|---|---|
| Entire spine → far-left rail | 220 ms, `cubic-bezier(0.2, 0.8, 0.2, 1)`; every icon preserves its y center, with captions reflowing in an 80 ms crossfade |
| Right context | 120 ms fade after the selected identity is established; never gate input on motion |
| Interrupt / reverse | retarget immediately from current presentation position; no queued animations |
| Reduced Motion | immediate placement with focus and selection preserved |
| Expiry / acknowledged Forget | clear content and animation snapshots immediately; no exit animation |

No spring bounce, sound, capture pulse or decorative entrance replay. Browse and Context are rendered endpoints, not measured interaction proof.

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
| Secondary / surface | 9.36:1 |
| Secondary / compact header | 7.41:1 |
| Secondary / glass highlight + underlay over white | 6.04:1 |
| Secondary / one control over glass + underlay over white | 4.74:1 |
| Secondary / glass highlight + underlay over black | 8.64:1 |
| Secondary / one control over glass + underlay over black | 6.77:1 |
| Checkbox edge / glass + underlay over white | 3.62:1 |
| Secondary / floating sheet + underlay over white | 7.16:1 |
| Secondary / one control over floating sheet + underlay over white | 5.58:1 |
| Checkbox edge / floating sheet + underlay over white | 4.30:1 |
| Focus / surface | 10.60:1 |

Increased Contrast strengthens focus and checkbox boundaries. Reduced Transparency uses the solid values above. A complete light theme is deferred. Live native compositing, VoiceOver and keyboard behavior remain implementation checks.

## Time-group and preference intent

Native version 7 records the 15-minute local-time bucket (the live app's `RANGE_MS`; BRA-282 replaced the earlier 60-second UTC bucket), three-icon limit, latest-retained-start ordering, exhaustive distinct-app overflow and ten-row rendering target independently. Preferences record proposed menus, fixed read-only advanced limits and the required retention confirmation. The JSON explicitly marks editable numeric bounds unvalidated. These fields are design intent; no new observation schema or production settings parser is introduced. See [time-groups.md](time-groups.md) and [Settings](README.md#settings--storage--memory).

## App scale (BRA-282)

`ui/space/tokens.css` adds the app type scale, row heights and switch size. Inter, sentence case, no all caps; mono is Geist Mono. Spacing reuses the existing space tokens.

| Token | Value | Use |
|---|---|---|
| type/meta | 11 / 14 | key hints, counts |
| type/caption | 12 / 16 | secondary text, state labels |
| type/label | 12 / 16, 600 | section labels |
| type/ui | 13 / 18 | row titles, menu items, inputs, buttons (500) |
| type/pane | 15 / 20, 600 | pane and dialog titles |
| type/page | 20 / 26, 600 | page titles |
| type/mono | 12 / 18 | paths, commands |
| row-height/menu | 28 | menu rows |
| row-height/compact | 32 | compact lists |
| row-height/source | 40 | source rows |
| row-height/timeline | 44 | timeline rows (one 15-minute bucket each) |
| switch | 29 × 16 | in rows; on = text/primary, steel only on keyboard focus |

The app background is bg/elevated `#121212`; hover and the palette sit one step up on bg/panel.

In `ui/space/tokens.css`, dark text/tertiary is `#858585` (was `#6b6b6b`, 3.52:1 on bg/elevated): 5.08:1 on bg/elevated and 4.72:1 on bg/panel, so it passes AA on every app surface. The Paper export (`tokens.css` here) is unchanged.
