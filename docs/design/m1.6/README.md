# M1.6 owner context product screens

**fatfish makes reviewing retained work feel direct by grouping recorded apps into fixed minute ranges, then moving the timeline aside for their evidence.** These are editable Paper renderers of the owner window, using synthetic data. They are design artifacts, not a running capture app.

## Open and review

- [Editable Paper file](https://app.paper.design/file/01M2J4750R8HCYXZCDFWVXJBGP/1-0): **fatfish — Context · M1.6**.
- [Time groups](time-groups.md), [context field probe](context-probe.md), [tokens](TOKENS.md), [verification](VERIFICATION.md), [PDF review copy](artifacts/fatfish-owner-context.pdf).
- Durable copy: `/Users/kristianernst/Documents/fatfish/M1.6-owner-context/`, including `Open fatfish in Paper.webloc`.
- Bobby's current JPEGs: `/Users/kristianernst/tools/fatfish/.bobby-tmp/bra-50-shots/product/`. The root shots folder and this worktree's `.bobby-tmp/bra-50-shots/` also receive current JPEGs.

The eleven product screens replace the previous presentation boards. There are no large specimen headings, numbered marketing captions, or principles artboards. The original light file is not the current handoff. No standalone editable `.paper` export is claimed; Paper is editable, while JPEG/PDF copies are static.

| Screen | Review copy | What to inspect |
|---|---|---|
| Browse | [JPEG](artifacts/01-browse.jpg) · [PNG](artifacts/01-browse.png) | Fixed minute ranges, up to three app icons, exhaustive +K and an honest gap |
| Context | [JPEG](artifacts/02-context.jpg) · [PNG](artifacts/02-context.png) | Full-left spine; stacked Chrome/Notes context, complete five-app list and retained crop |
| Details | [JPEG](artifacts/03-details.jpg) · [PNG](artifacts/03-details.png) | One Chrome capture expanded: six text roles, quality, grants, expiry and quiet adapter |
| Share | [JPEG](artifacts/04-share.jpg) · [PNG](artifacts/04-share.png) | Selected message and exact 58-character outgoing preview |
| Paused / Forget | [JPEG](artifacts/05-paused-forget.jpg) · [PNG](artifacts/05-paused-forget.png) | Acknowledged pause and one-capture deletion scope |
| Search | [JPEG](artifacts/06-search.jpg) · [PNG](artifacts/06-search.png) | One scoped exact-phrase result, using retained text |
| File export | [JPEG](artifacts/07-file-export.jpg) · [PNG](artifacts/07-file-export.png) | The reviewed file path before explicit Export |
| Capture menu | [JPEG](artifacts/08-capture-menu.jpg) · [PNG](artifacts/08-capture-menu.png) | Independent capture modes, last capture, blocker and Pause |
| Storage & memory | [JPEG](artifacts/09-storage-memory.jpg) · [PNG](artifacts/09-storage-memory.png) | Retention presets, store GiB, unavailable usage and collapsed Advanced |
| Shorter retention | [JPEG](artifacts/10-retention-confirm.jpg) · [PNG](artifacts/10-retention-confirm.png) | Counted removal scope and explicit Apply & delete text |
| Advanced limits | [JPEG](artifacts/11-memory-limits.jpg) · [PNG](artifacts/11-memory-limits.png) | Current fixed limits, disk reserve and diagnostic retention |

Every screen includes a lossless Paper PNG. The matching JPEG is converted from those same pixels, with a dark matte outside rounded window corners. Both formats preserve the full title bar; the paused state shows acknowledged Paused / Resume.

## Product direction

The primary user is the owner, looking occasionally for saved evidence or inspecting capture boundaries. The essential path is browse a minute → select a range → read the app stack → open a capture → optionally share or forget. Search and Pause are always within reach. Details defers quality, authorization, retention and technical provenance until requested. A wrong source, hidden capture, misleading availability or accidental export is an unacceptable failure.

Keep the supplied Grok Bot material language: dark chrome, soft charcoal glass, round search, restrained blue selection and rare borders. Use local 24 pt app icons as the source cue. Content and the left rail are unfilled; only small controls, menus and temporary sheets have surfaces. The image's white area is retained evidence, not a UI card. Helvetica Neue / Menlo stand in for native system / system-monospaced fonts. Body text is 15 pt; the window title is 13 pt, not a display headline.

## The whole spine travels

At the 1440 × 900 target, Browse places the 1 pt spine at **x344**. Selection moves the **entire spine and all its points to x28**, the center of the far-left icon rail. No spine or origin marker remains in the middle. The unfilled rail occupies 216 pt; context starts at x256 and fills the remaining reading area. The selected point is identified by a small edge mark and stronger text, not a filled sidebar.

All cluster icon centers preserve their y coordinates. The same scoped UTC minute keys and observation references remain present. Range captions reflow beside the rail as the shared spine translates. The 90 pt specimen spacing orders displayed ranges; it is not a proportional measure of time or productivity. [time-groups.md](time-groups.md) defines fixed 60-second UTC membership, retained-evidence eligibility, distinct-app ordering and exhaustive +K. A group is references only: each stored observation still belongs to one app/source.

| Trigger | Continuity and behavior |
|---|---|
| Click a range / Return | Translate the spine and attached points together in 220 ms with `cubic-bezier(0.2, 0.8, 0.2, 1)`; reflow captions with an 80 ms crossfade |
| Evidence becomes available | Reveal the right context in 120 ms; do not delay input or display stale content while loading |
| Back / Escape from evidence | Reverse the same geometry and restore query, scope, selection and scroll position |
| Select another range in the rail | Keep the spine at x28; change the selected mark and evidence without replaying the full translation |
| Open Details | Keep the same evidence and rail; show metadata in the unfilled secondary column |
| Share / Forget | Attach a temporary sheet to the context area; preserve the source behind it |
| New input during motion | Retarget from the current position; no queued animations |
| Reduced Motion | Apply the final geometry immediately, preserving focus and selection; no large translation |
| Content invalidated | Immediately clear affected text, image, preview and animation snapshots; no exit animation containing deleted content |

These are motion specifications and rendered endpoint states, not proof of an implemented animation. Timeline/rail scrolling has one coordinate system; right-hand evidence scrolls independently. Loading and disclosure must not move the selected point. Search results may compact to the top; selection preserves the range's position in that filtered view. Apply search/modality/workspace filters before deriving the app icons and count. The right app list can render about ten rows at once, while every eligible app remains reachable.

## Rich context and provenance

[context-probe.md](context-probe.md) maps the requested slots to the actual contracts. The group stack previews Chrome and Notes; Open capture shows the complete Chrome observation. The primary renderer shows approved label and inert locator; local app identity; source kind, origin and stored profile ID; wall interval and acquisition duration; text/image state independently; and ordered text blocks. It preserves code whitespace and labels message/draft roles without inventing authorship or submission.

The probe uses a richer synthetic variant of the browser example, with fresh IDs and six schema-valid blocks: heading, paragraph, code, label, message and draft. The image is the existing approved PNG fixture, with its already-rasterized opaque mask. Its capture starts 200 ms after the text capture starts; each modality takes 80 ms, while the enclosing observation interval spans 280 ms. This is time adjacency, not an atomic pair or 280 ms of work.

Details distinguishes complete-for-extent from partial/truncated/redacted quality. It shows reasons and limits when supplied, manual trigger, time-adjacent group, resolved grant labels, adapter/version and per-modality expiry. **More provenance…** holds IDs, epochs, projection/identity methods, crop coordinates, approval metadata and raw grant IDs. Do not display raw epochs as the normal permission explanation. Friendly grant labels and retention dates in these screens come from the explicitly synthetic [display joins](fixtures/display-joins.json), not fields invented on the observation. Unresolved names must say unavailable; raw IDs remain available in provenance. Historical grants never establish current permission.

Capture-time `modality_status`, current retention and live capture controls are three separate states. A missing payload reference does not prove whether the payload expired or was deleted. Show the known status and avoid inventing a cause. Only retained, authorized representations are decoded. Text, titles, locators and code remain inert; no HTML, terminal sequences, remote images, favicons or link previews execute or fetch on viewing. App icons resolve locally from `bundle_id` via NSWorkspace later, with a muted fallback. No journal icon field is added.

## Pause, scope and edge states

The window and capture menu both expose Pause. A dedicated app command and conflict-checked shortcut provide another stop path without general keystroke recording. **Pausing…** changes to **Paused** only after the stop barrier acknowledges; failure explains the problem and keeps Resume unavailable. Resume is explicit and still requires current grants/session gates. The paused screenshot shows an acknowledged state, not merely a requested pause.

Sheets block changes to their underlying evidence selection while open, but the title-bar Pause command and global stop shortcut remain enabled. This is a content-attached overlay, not an AppKit window-modal sheet that disables the stop control. Escape/Cancel closes it without an export or deletion. Show pending feedback immediately; report success only after acknowledgment and prevent duplicate commits.

Default enrollment remains off. Explain source, extent, retention and text/image permissions independently before enabling anything. Draft fields need their separate grant. Browser images require explicit review; no automatic browser/editor images or fallback capture is implied. Enrollment editors are outside this renderer revision. Storage & memory preferences are described below.

| State | Owner-facing behavior |
|---|---|
| Loading | Keep source/selection, show loading in context, keep Pause available; no stale previous payload |
| Empty library | Use actual configuration: if no source is enabled, explain that and expose Source settings; otherwise say no retained captures match the current scope, without implying capture is disabled |
| No search matches | State current workspace/filter scope and offer Clear filters |
| Gap / denied / unavailable | Show coarse known reason with muted fallback; never put source titles/URLs in suppressed gaps |
| Partial / truncated / redacted | Keep retained text readable; show quality, reason and extent in Details, without calling it complete |
| Text retained, image missing | Render text; show image state independently and a removal cause only when known |
| Locked / permission lost / storage failure | Stay stopped; show the known blocker; no silent resume |
| Share/export failure | Keep preview/destination for retry or cancel; never show success before acknowledgment |

## Share snippets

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

## Forget

The pictured sheet removes one selected observation in Personal, including its six text blocks and one image representation. It names the approved source and observation interval, then requires **Forget capture**. Other observations, even if they share the same deduplicated payload, remain. Exported files, clipboard copies and external backups are outside this deletion scope. Pausing and forgetting are separate actions; forgetting does not resume capture.

On successful acknowledgment, remove that observation from context/search and clear its decoded and share previews. Report any continuing storage cleanup separately. On failure, retain honest state and offer retry/cancel; never claim deletion merely because a button was pressed. No forensic or cryptographic-erasure promise is made. Broader source/time/workspace deletion selectors remain specified future UI work rather than extra controls in this screen.

## Settings → Storage & memory

Open Settings from the application menu (`⌘,`) and choose Storage & memory. This compact 780 pt preference window keeps Pause available. Retention and store GiB are the primary controls; Advanced starts collapsed. Save changes is disabled until a valid setting changes; Cancel discards staged edits.

The rendered defaults come from `examples/policy.example.toml`: text/metadata 30 days, images 7 days, store directory 8 GiB. Proposed menus offer 7/30/90 days and 4/8/16 GiB, subject to future validated capabilities. **These are design proposals, not implemented or validated editable ranges.** The current compiled admission policy excludes these settings. A future preferences controller must reject unsupported values before enabling Save; the drawings do not authorize new runtime limits. The store limit is device-wide across workspaces and includes WAL and sidecars, with a separate 2 GiB free-disk reserve. Retention controls are explicitly scoped to Personal in the specimen.

Advanced shows current limits read-only: aggregate candidate memory 32 MiB, UTF-8 text 256 KiB, structured text 512 KiB, encoded image 4 MiB, WAL soft ceiling 64 MiB, reserve 2 GiB and diagnostics 7 days. Do not expose editable numeric fields until the corresponding validation/configuration path exists. Limits apply together; this is not a total-process memory cap.

Usage is **unavailable** in the specimen. A real readout needs a measured directory total and measurement time; unknown is never zero. Do not invent a quota percentage or storage projection. Reducing the store limit below current usage must explain the condition and stop/limit new admission as required; it must not silently shorten retention or delete evidence to fit.

For shorter retention, Save first computes a scoped removal plan for existing references and future settings. The illustrated Personal plan changes text/metadata from 30 to 7 days: 136 older text-only captures and their 136 eligible metadata records, zero image references, about 24 MiB eligible for cleanup, cutoff 8 Sep 2026 at 22:00 CEST. These are explicit [synthetic preference/plan values](fixtures/preferences.json), not a real journal query. Show per-modality counts and the cutoff; **Apply & delete text** is the only commit. Cancel leaves the old policy and evidence intact. Revalidate the exact plan/scope at commit; if it changes materially, rebuild the preview and require confirmation again. Failure does not report success or partially claim a new retention policy.

The shorter window applies to existing retained references and future captures. Increasing retention cannot restore deleted content. Other observations sharing a payload remain unless individually included. Exported copies remain outside deletion control. Acknowledge logical removal separately from physical space reclamation. Changing preferences neither grants capture permission nor resumes a paused session. The scheduler, policy update and deletion transaction are implementation work, not functionality demonstrated by Paper.

## Access, sizing and limits

Use 32 pt minimum pointer targets around 24 pt icons. The 1 pt axis is decorative, not a click target. Native traffic-light and close controls keep native hit areas. `⌘F` focuses search; Up/Down traverse points, Return selects, and Tab enters evidence/actions. Preserve focus on the same accessible observation during movement. Arrow keys inside selectable/editable text retain native behavior. VoiceOver names source, time, modality and selection state. Use 2 pt focus rings with 3 pt offset; focus and checkbox boundaries are intentional border exceptions.

The rendered target is 1440 × 900. The proposed owner-window minimum is 1080 pt (the separate preferences window is 780 pt); below 1280 pt, Details/image content moves into the evidence scroll flow instead of squeezing the text column. Long content scrolls while window controls remain available. This adaptation, keyboard/VoiceOver behavior and reduced-motion implementation are not validated by static boards. Reduced Transparency uses solid charcoal; a full light theme remains deferred.

Grounded in the [M1 specification](../../archive/FatFish_M1_Capturer_Specification.md), especially §§14.4–15, and the [context probe](context-probe.md). This is the owner product surface, distinct from BRA-45/47's synthetic test inspector. No production SwiftUI shell, browser adapter, capture/export/deletion path, or BRA-45 journal implementation was changed.
