# M1.6 owner context design profile

**Follow a moment. Bring it closer.** A thin central timeline carries saved context. Select a point: it travels left while its evidence opens on the right.

A Mac-first evidence viewer and privacy control for one owner. This is a design proposal, separate from the synthetic test inspector in BRA-45/47. It implements no capture, search, export or production app shell.

## Open the design

- **Editable Paper file:** [fatfish — Context · M1.6](https://app.paper.design/file/01M2J4750R8HCYXZCDFWVXJBGP/1-0)
- **Static review copy:** [11-board PDF](artifacts/fatfish-owner-context.pdf)
- **Tokens:** [reference and native mapping](TOKENS.md), [Paper JSON](tokens.paper.json), [CSS](tokens.css), [native JSON](tokens.native.json)
- **Durable local folder:** `/Users/kristianernst/Documents/fatfish/M1.6-owner-context/`
- **JPEGs for Bobby:** `/Users/kristianernst/tools/fatfish/.bobby-tmp/bra-50-shots/dark-profile/` (all eleven boards; start with `01-library.jpg`, `03-evidence.jpg` and `10-motion.jpg`).
- The local folder contains the PDF, JPEGs, tokens, handoff notes and `Open fatfish in Paper.webloc`. The editable source is the Paper file; the exports are review copies, not a standalone editable `.paper` document.

## Product and visual direction

The owner returns briefly to find a passage, inspect what was saved, share a selection, or stop collection. The cost of a wrong state is lost trust or unintended disclosure. Keep the passage useful and the controls predictable.

| Always close | Revealed when requested |
|---|---|
| Round search, time, 24 pt app icon, short cue, capture state and Pause | Right-hand evidence, Share / Forget, provenance, grants and exact export destination |

A **1 pt spine stays at the window midpoint**. Points carry time, a local app icon and a short cue. A selected point keeps its identity and y position as it moves horizontally into an **unfilled left dock**. A small noninteractive origin marker remains on the spine. Rich context appears to the right. There is no filled left sidebar, large tinted card or heavy toolbar block.

The selected icon, timestamp and cue retain their relative positions during travel. Other app icons and the spine stay fixed. To make room for the right reading area, inactive cues crossfade in 80 ms from their browse position to compact captions left of the spine; they do not slide around or animate as a list. The storyboard shows this secondary change. Returning to browsing reverses it.

**Dark mode is the default.** Small glass controls, a compact floating menu, soft elevation and a 48 pt search field with a 24 pt radius carry the material language. Most content sits directly on the dark foundation. Pale blue is reserved for contextual actions and focus; bright neutral Pause stays easy to find. Full-color app icons carry source recognition; gaps and unknown identity use a muted local placeholder.

The material direction follows Kristian's supplied Grok Bot screenshot (`.bobby-tmp/bra-50-shots/grokbot-ref.png` in the primary checkout): near-black chrome, soft charcoal layers, restrained accents and rounded inputs. It does not reproduce chat navigation or product chrome. This spine-and-dock rebuild supersedes both the light profile and the earlier dark feed in the same editable Paper file.

Paper renders small translucent controls, a subtle canvas light gradient and soft menu shadows. Its backdrop-filter rendering blurred nearby board labels during verification, so the final boards depict the material without live backdrop blur. The token handoff specifies native material intent separately, including opaque accessibility fallbacks. No productivity metrics, inferred authorship, generated summaries, decorative recording pulse or remote favicons.

The design applies progressive disclosure and spatial continuity from `benji-taste`, and predictable structure and rigorous state handling from `lingxi-design-eng`. Both skills are unofficial public-source syntheses. The result is specific to fatfish's evidence and privacy task; it does not claim endorsement or reproduce another product.

## Boards

All passages, times, grants, counts and saved-image specimens are synthetic. Notes and Chrome icons came from their installed Mac app resources and are embedded in the design. A future app resolves the existing `bundle_id` through `NSWorkspace`, with a muted local fallback. Icons are view metadata; add no icon field to the journal. Viewing a snippet must not fetch an icon remotely.

| Board | Review image | Coverage |
|---|---|---|
| 00 Design profile | [JPEG](artifacts/00-profile.jpg) | Product thesis, essentials and deferred depth |
| 01 Browse the spine | [JPEG](artifacts/01-library.jpg) | Thin central timeline, local icons, short cues, honest gap and Pause |
| 02 Capture at a glance | [JPEG](artifacts/02-capture.jpg) | Menu bar, collecting/paused, independent modalities and blocked reasons |
| 03 Dock and read | [JPEG](artifacts/03-evidence.jpg) | Same-y left docking; right-hand passage, retained image, timing and provenance |
| 04 Share the selection | [JPEG](artifacts/04-share.jpg) | Selected text, exact preview, metadata off, explicit Copy |
| 05 Pause and forget | [JPEG](artifacts/05-forget.jpg) | Scoped deletion, acknowledgment, optional source revocation |
| 06 Choose the sources | [JPEG](artifacts/06-sources.jpg) | App identity, edit/revoke grants, exact Chrome scope and retention |
| 07 Tokens | [JPEG](artifacts/07-tokens.jpg) | 57 dark-first tokens, material, elevation and accessibility mappings |
| 08 Search and interruptions | [JPEG](artifacts/08-search.jpg) | Phrase results, first use, no matches and history unavailable |
| 09 Export and availability | [JPEG](artifacts/09-export.jpg) | Chosen file destination, explicit Export, stale preview, write failure and partial/expired evidence |
| 10 From spine to focus | [JPEG](artifacts/10-motion.jpg) | Before / during / after docking, inactive cue crossfade and access contract |

## Interaction contract

### Capture and pause

Start disabled with no approved sources. Distinguish ready, collecting, paused by the owner, current source excluded, permission blocked, session unverified, storage unavailable and limited availability. Show text and images separately, last successful capture and the exact reason collection is limited.

The persistent window control and **Capture → Pause Capture** provide stop paths independent of the menu-bar icon. Register one dedicated pause shortcut, detect conflicts and show the accepted shortcut in the app menu; never record general keystrokes.

A request shows **Pausing…** until the core acknowledges its stop barrier, then **Paused by you**. Failure shows **Pause not confirmed — retry**; Resume remains unavailable. Never infer a completed stop from a click or animation. Persist pause across restart. Resume is explicit and still subject to all capture gates. Earlier evidence remains until separately forgotten.

### Sources

**Add source…** and **Edit…** review verified app/site identity, workspace, extent, retention and independent text/image grants. The example is the Personal Chrome profile, exactly `https://example.net`, active page only; no other profile or subdomain is implied. Deeper grant details include source restrictions and the verification method. Deny rules always win.

Text requests no screen-capture permission. Visual consent is separate; unsupported paths remain unavailable. Source/modality consent and permission checks precede acquisition. Each browser image is acquired once into memory, then the frozen candidate is reviewed before explicit Save and a final policy check. Browser snapshots are never automatic. Revoking visuals preserves independently approved text. The source list shows configured retention, actual oldest evidence and measured storage use. Near quota, name that automatic images stopped; never silently shorten retention. Detailed enrollment, candidate review and retention editors remain follow-up design work.

When Images is Off, **Enable reviewed images…** enters the separate consent flow before any acquisition. Previously retained images can still appear in evidence while current image capture is off.

### Spine, search and evidence

Words, quoted exact phrases and explicit literal-technical-string mode share the timeline, with source/app, workspace, time and modality filters. Results and counts are restricted in the database to that scope. Images are found through time, source and adjacent text; this proposes no OCR or semantic search.

Click or Return docks the selected point to the left. Preserve observation identity, icon/time/cue geometry, y, query and scope. Timeline and dock share one scroll coordinate; right evidence scrolls independently. Content loading never jumps the timeline. If a docked point scrolls out of view, **Show in timeline** explicitly restores it without forcing an automatic jump.

The first right-hand view shows retained evidence with Share, Forget and Details. Details reveals verified identity, acquisition interval, modality, approved extent, adapter/version, policy rule and redactions. **More provenance…** adds locator, observation ID, verification method and projection version. **Open original** is an explicit action in this depth, with a validated, non-executable scheme. The evidence board depicts Details already open.

Bind every load/error/result to the selected observation ID. Switching from A to B clears A's content before showing B's identity; a late A response cannot populate B. Filtering preserves selection only while the observation remains in the scoped results; otherwise close its evidence and share preview. On acknowledged deletion or expiry, clear affected text, images, preview caches and animation snapshots immediately. Never animate forgotten bytes out while leaving them visible.

Keep capture quality (complete for extent, partial, truncated, unsupported, redacted or unavailable) separate from availability now (retained, expired or deleted). An expired image cannot be presented as available because capture once succeeded. Text and image retain independent acquisition intervals. The example intervals start 200 ms apart; they are adjacent evidence, not an atomic pair. More than 500 ms apart, or a source/geometry epoch mismatch, must not appear synchronized.

All content is inert, including HTML, Markdown, terminal sequences, titles and locators. No link unfurls, widgets, remote images or automatic page loads. Stored images use only the approved decoder with bounded dimensions. Preview/thumbnail caches stay in memory or the encrypted store with lineage. Loading and failure preserve the query and scope; a stale result never claims current availability.

### Share snippets

Sharing is a separately gated export proposal under spec §14.4. Enrollment or a local preview does not grant publication permission. The first path selects text from one retained observation. App/source, workspace, time and selected modality appear outside the outgoing preview. **Include source details** defaults off. The ordinary-text example remains exactly 58 characters after serialization; changes to selection or metadata rebuild the preview.

**Safe plain-text serialization happens before preview.** Reject ill-formed encoding or unpaired surrogates with an error and Copy/Export disabled; do not silently repair them with replacement characters. Normalize CRLF and CR line endings to LF, then make one pass over the source Unicode scalars:

- Preserve LF and ordinary characters without Unicode normalization.
- Emit a literal backslash as `\\` so source escape-like text cannot be confused with an escaped control.
- Emit every other Unicode control (`Cc`) or format (`Cf`) scalar, including TAB, ANSI ESC, C1 controls and bidirectional controls, plus U+2028/U+2029, as visible ASCII `\u{NNNN}`. Use 4–6 uppercase hexadecimal digits, with a minimum of four. Do not process emitted escapes again.

Apply the same rules to any included source details, titles and locators. The preview renders the resulting string inertly and shows its Unicode-scalar character count; escapes are actual outgoing text, not display-only badges. For example, ANSI ESC followed by `[31mred` becomes `\u{001B}[31mred`; `report` + U+202E + `txt` becomes `report\u{202E}txt`. A source containing the literal characters `\u{202E}` instead becomes `\\u{202E}`. When serialization changes the selection, show **Special characters escaped** (controls or literal backslashes) and/or **Line endings normalized**, as applicable, outside the payload. Retained evidence stays unchanged.

Freeze the reviewed string as UTF-8 bytes, without a BOM or an appended newline. File export writes those bytes. Clipboard export publishes one item with only its UTF-8 plain-text representation, containing the same bytes; no HTML, RTF, URL or other rich representation. LF appears as a real line break in preview. A payload change invalidates confirmation and rebuilds the preview before another explicit Copy/Export. Never copy raw source bytes behind a sanitized preview, reserialize the preview, or interpret its visible escapes on export. This encoding keeps control bytes inert; it does not make arbitrary text safe to execute in another application.

**Copy snippet** writes only the previewed serialized plain text after the explicit click. Show **Copied to clipboard**, then return the right context to evidence while retaining selection. Explain that other apps can read the clipboard and system sync may move the copy to another device. Never claim “sent.”

**Save text file…** opens the native path picker, then shows the exact chosen path and payload for review. Only **Export snippet** writes the file. Cancel has no side effects. Write failures keep the preview and path, explain the failure and allow retry or cancel. Existing-file replacement must use the native overwrite confirmation. There is no public link, recipient directory, automatic send or network destination.

If evidence expires or is forgotten, clear an open preview and disable Copy/Export. Recheck availability and scope at commit. Optional image export requires separate explicit modality selection and exact image preview; selecting text never silently includes an image. Forget cannot recall copied or exported material.

### Forget

Offer last five minutes, custom period, source, workspace and all history. Freeze and show the exact interval (start included, end excluded), timezone, workspace, source set, observation count and modality counts before bulk deletion. Scope changes recompute the preview. Contextual Forget initially targets the selected observation. The board intentionally shows the owner switching to a bulk five-minute scope: five observations in Personal from 10:40:00 to 10:45:00 CEST. It explicitly states that the selected 10:36 observation is outside this period and remains saved.

Two older references to the same content remain in the example. **Review content-wide scope…** is a separate explicit scope; one-observation deletion must not promise removal of all duplicates or silently retain a suppression fingerprint.

**Also stop all sources in Personal** starts unchecked. Checking it changes the final action to **Forget and stop all sources**. The acknowledgment determines success and removal from queries, previews and export caches; storage cleanup may continue visibly afterward. Failure leaves the right-hand confirmation open with an error. Do not promise forensic or cryptographic erasure. External copies, backups and physical remnants fall outside the managed-store guarantee.

## Continuity, access and sizing

| Transition | Persistent context | Proposed behavior |
|---|---|---|
| Spine → dock | Same observation, icon/time/cue object, y and query | 220 ms horizontal movement, `cubic-bezier(0.2, 0.8, 0.2, 1)` |
| Inactive captions | Spine, icons and times stay fixed | 80 ms crossfade to compact left captions; reverse on close |
| Dock → right evidence | Selected identity is established first | 120 ms fade; input stays responsive |
| Selection → Share / Forget | Same left dock and origin marker | Right context changes mode; Escape returns to evidence |
| Search → results | Query, scope and Pause | Update immediately; no replayed entrances |
| Pause / Forget acknowledgment | Control and affected scope | State changes on acknowledgment, independently of animation |

New input retargets from the current presentation position immediately. Do not queue movement or let an animation authorize an action. Escape closes the topmost confirmation/preview first; otherwise it returns the selected point to its origin. Preserve query and timeline scroll. Reduced Motion uses immediate placement with focus and selection retained.

- Window target **960 pt**, minimum **880 pt**. Spine is always at 50%; dock at 12.5%. Right context begins 56 pt after the spine and ends 32 pt before the window edge: 392 pt wide at target, 352 pt at minimum. Narrower layouts are deferred. No alternate filled sidebar is implied.
- Prefer native controls, at least 32 pt transparent pointer targets, visible keyboard focus, wrapping and independently scrollable long evidence. Search/Pause remain visible. Larger text and the minimum-width adaptation are specified, not separately rendered.
- `⌘F` focuses search; Up/Down navigate timeline nodes; Return docks. Preserve focus on the same accessible object during movement. Tab enters right-hand evidence/actions. Arrows inside editable/selectable text keep native behavior.
- Escape restores focus to the originating point after closing its depth. Destructive confirmation defaults to Cancel; Return must not silently delete. Preserve text selection and native copy behavior within the separately gated export contract.
- VoiceOver announces app/source, time, modality, quality, availability and capture state. App icons have accessible names; gaps and selection do not rely on color alone. A decorative origin marker is not a second focusable copy.
- Use a 2 pt focus ring with a 3 pt offset. Focus and checkbox state are deliberate border exceptions. Increased Contrast strengthens functional boundaries; Reduced Transparency uses solid charcoal. Native glass over unknown desktop content requires the documented contrast underlay. A full light theme is deferred.

These transitions are design specifications and a static storyboard, not a measured interactive prototype. Native material, accessibility and performance need separate implementation verification. No sound, bounce, confetti or recording pulse.

## Basis and limits

Grounded in the [M1 specification](../../archive/FatFish_M1_Capturer_Specification.md), especially §§1–2, 5–6, 10.3, 12.3, 14 and 15. [Verification](VERIFICATION.md) records rendered evidence and checks. Native accessibility, performance, live capture/search, export authorization, deletion behavior and user usability acceptance need separate implementation evidence.
