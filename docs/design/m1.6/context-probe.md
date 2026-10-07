# Context renderer: field probe

The [selected group](artifacts/02-context.jpg) previews Chrome and Notes in a stack. [Details](artifacts/03-details.jpg) expands the Chrome observation into six text blocks and provenance; the group screen shows its retained approved PNG crop. [time-groups.md](time-groups.md) defines the browse references without changing observation storage. The UI shows retained evidence; it does not infer a summary, author, intent or time spent working.

Sources inspected: [observation contract](../../../contracts/m12/observation.schema.json), [text payload](../../../contracts/text-payload.schema.json), [journal schema](../../../contracts/m12/001_journal.sql), [contract notes](../../../contracts/m12/README.md), and the [text](../../../examples/m12/observation-text.json), [image](../../../examples/m12/observation-image.json), [paired](../../../examples/m12/observation-paired.json) and [payload](../../../examples/text-payload.json) examples.

## Primary slots

| Stored field | UI slot and rule |
|---|---|
| `source.application.bundle_id` | Local 24 pt app icon and app name resolved through NSWorkspace later. Muted fallback if unavailable; no remote favicon or journal icon field. |
| `source.approved_label`, `source.approved_locator` | Context title and inert locator. Both may be null: use “Untitled capture” / “Locator unavailable,” without reconstructing withheld data. |
| `source.kind` | Native / Browser / Editor label beside app identity. |
| `source.browser.origin`, `profile_id` | Inert origin and the stored profile identifier. A friendly profile name requires a separate trusted local lookup; the probe shows `fixture-profile` honestly. |
| `time.wall_start`, `time.wall_end`; monotonic interval | Local wall-time range and acquisition duration, labeled **280 ms acquisition**. Not dwell time or an atomic text/image snapshot. |
| `modality_status.text`, `.image` | Independent capture-time states: available / not enabled / suppressed / failed. “Retained locally” requires current payload references and readable content; it is not implied by historical `available`. |
| Text payload `blocks[]`: `role`, `text`, `visibility` | Ordered Heading, Paragraph, Code, Label, Message, Draft and Unknown blocks. Preserve text and code whitespace; show the visibility/extent qualifier. Roles do not establish authorship or submission. |
| Image representation + retained PNG | Show the approved crop only when currently available and authorized. Preserve its rasterized mask; disclose dimensions and redaction. No original image, remote fetch or inferred OCR. |
| Live capture coordinator state | Persistent Pause / Pausing… / Paused / Resume in window chrome. This is live state, not an observation or journal field. |

## Details and provenance

| Stored field / join | UI slot and rule |
|---|---|
| Representation `quality`, `extent` | Per-modality complete-for-extent / partial / truncated / redacted, reasons, redacted-region count and limits reached. No representation means no invented quality reason. |
| Text representation `editable_state`, `approved_text_utf8_bytes` | Draft-state/extent explanation and technical size in deeper provenance. Draft collection needs its separate grant. |
| `trigger`, `temporal_relation`, `capture_group_id` | Manual / source change / other known trigger; time-adjacent or single-modality label. Show representation `time` intervals and their offset; disclose raw group ID under More provenance. A group alone does not establish semantic continuity. |
| `authorization.grant_ids` | Friendly owner-facing labels only if a trusted local grant lookup resolves them. The envelope stores IDs, not historical grant names. Unresolved label: unavailable, with raw ID in More provenance. Historical grants are not current permission. |
| Adapter name/version; projection version | Quiet adapter line in Details; projection version and identity method in More provenance. |
| `observation_payloads.expires_at_utc` | Per-observation, per-modality expiry joined from journal references, when known. Not a field on the observation envelope. A missing reference does not prove expiry versus deletion. |
| `workspace_id` → `workspaces.label` | Workspace scope in the footer and action context. The display label comes from a join. |
| Image approval, crop, mask, scale and dimensions | The primary crop is enough for reading. Coordinates, review approval, source scale and encoded size remain in More provenance. Original dimensions do not mean original pixels were retained. |
| Observation/payload/submission IDs, policy/session epochs | More provenance only; not ordinary permission explanations. |

Share uses explicitly selected retained text and the [safe serialization contract](README.md#share-snippets), with metadata off and image excluded by default. Forget names one observation and its included modalities; another observation sharing a deduplicated payload remains. Neither action grants capture permission.

## Probe fixture and limits

- [observation-rich.json](fixtures/observation-rich.json) is a fresh-ID synthetic variant of the browser example; [text-rich.json](fixtures/text-rich.json) supplies **353 UTF-8 text bytes** across six blocks. The message shared in the screens is **58 Unicode scalars**.
- Text capture: `08:15:48.100–.180Z`; image: `.300–.380Z`. Each lasts 80 ms, their starts differ by 200 ms, and the enclosing observation spans 280 ms. Screens use CEST on 11 September 2026.
- The image reuses [image-payload.png](../../../examples/image-payload.png): 1000 × 600 px, crop `(140,100,1000,600)` from declared 1280 × 800 geometry, with one already-rasterized opaque mask. No additional screenshot was captured.
- [display-joins.json](fixtures/display-joins.json) is explicitly mock display data for workspace/grant labels and expiry references. It grants no permission and does not claim those labels were stored historically.
- Other Browse rows are synthetic UI cues. The rich Atlas observation is the materialized probe; this is not a running journal query.

Deferred implementation: source enrollment and grant editors, detailed image-candidate review, raw provenance expansion, broad deletion selectors, minimum-width adaptation, and implemented keyboard/VoiceOver/motion behavior. No schema field is added. Heading levels, code language, author, per-block timestamps, editor line numbers, OCR/semantic search, AI summaries and productivity metrics are not asserted by this renderer. Suppressed gaps remain coarse and contain no source title, locator, URL or path.
