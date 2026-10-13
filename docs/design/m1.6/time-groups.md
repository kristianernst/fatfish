# Browse time groups

**A stored observation still belongs to one app/source.** Browse groups are read-only references to observations in a fixed time range. They do not combine payloads, create a new journal record, reuse `capture_group_id`, or assert simultaneous app use.

## Membership and icons

1. Apply the explicit workspace, date, source, query and modality scope. Check current retained references and read authorization; historical `modality_status: available` alone is insufficient.
2. Assign each eligible observation once, using its envelope `time.wall_start`: `start = floor(unix_milliseconds / 900000) * 900000`. The range is **[start, start + 15 minutes)**, a fixed slot of local time, as the live app does (`RANGE_MS` in ui/space/app.js; BRA-282). An observation spanning a boundary belongs to its start range only. Do not use overlap chaining or change the grain to suit the number of apps.
3. Eligible means at least one currently retained, readable representation remains in the selected modality/query scope. Failed-only, gap-only, expired-only and deleted-only history contributes no icon or count. A text capture with a failed image may still qualify through retained text. Search matches retained text; it does not imply an image match.
4. Group eligible members by their exact `source.application.bundle_id`. Multiple profiles/windows from the same app contribute one icon, while each observation retains its own source/profile and provenance in context.
5. Each app's rank key is the **latest eligible retained observation `wall_start`** in the range. Sort descending by that timestamp, then ascending by `bundle_id` as a deterministic tie-break. Never rank by capture duration, window size, time spent, number of records or inferred importance.
6. Show **at most three** app icons. For a complete eligible distinct-app count `N`, show `+K` only when `N > 3`, with **K = N − 3**. An unavailable local icon uses a muted placeholder and still counts. Do not fetch a favicon or drop an eligible app because its icon cannot be resolved.

Compute the distinct count and ordering from the **complete scoped range**, independently of pagination or UI rendering. Roughly ten visible rows in the right app list is a rendering limit only. Scrolling/virtualization reaches every eligible app and observation; it must not cap membership or `+K`. If an exhaustive count is not yet available, show a loading state instead of a guessed `+K` or “3 apps.” Recompute membership, ranks and count together from one coherent read snapshot.

Use **“recorded apps in this range”** (singular for one). This says only that evidence was retained. Never label the set “all apps,” “apps in use,” activity, focus or productivity. A known paused/gap range can appear as a neutral gap marker, with no app identity and no icon/count contribution.

## Selection and stacked context

Browse puts the thin spine at x344 in the 1440 pt window. Selecting a range moves the **whole spine and all clusters to x28**; each cluster keeps its vertical position. The selected range stays marked at the left edge. The right context is a scrollable stack, ordered by the app keys above, then by observation `wall_start` descending within each app. For equal observation starts, use device ID, device sequence and observation ID as deterministic ties, without claiming wall-clock accuracy across clock changes.

Each stack section names its local app, approved label/locator, source kind/profile/origin as applicable, wall interval, acquisition duration and independent modality status. The example exposes Chrome and Notes simultaneously; the remaining three apps are reachable below. **Open capture** reveals all six Chrome text blocks and its secondary provenance. The unfilled right app list navigates the complete stack; clicking `+K` opens that complete list, including the overflow members.

Share and Forget remain scoped to an explicitly selected **observation and modality/selection**, not implicitly to every app in the range. The Share sheet names the Chrome text interval and excludes images. Group browsing does not authorize multi-app export, capture or deletion. Pause stays visible above context, Share, Settings and confirmation overlays.

The group identity is the explicit scope plus the slot start. Display local times with date and offset/zone; repeated daylight-saving labels must remain distinguishable. The default CEST specimen used 10:15–10:16 from the earlier 60-second grain; the live grain is 15 minutes (10:15–10:30). These ranges provide navigation, not an elapsed-work metric or a claim of causal continuity.

On expiry, Forget, permission loss or query change, clear invalid evidence/selection/preview immediately and recompute the group. Preserve focus on a surviving accessible identity where possible. If no evidence remains, show a truthful empty state; do not retain stale app icons as a history of forbidden sources. Back restores scope, query and scroll. Reduced Motion applies the final geometry directly; interrupted movement retargets without a queue.

## Example and verification boundary

[time-group.json](fixtures/time-group.json) supplies synthetic read-model references for five apps, ranked Chrome 10:15:48, Notes :42, TextEdit :36, Safari :22 and Finder :18. The Browse result is Chrome / Notes / TextEdit **+2**. Only the Chrome observation is materialized as the rich schema fixture; these reference records do not claim active grants or real journal rows. [time-group-cases.json](fixtures/time-group-cases.json) records boundary, scope, duplicate-profile, unknown-icon, expiry and overflow cases, including 14 eligible apps with **+11** despite a ten-row render window.

This is a design/read-model contract, not an implemented grouping engine. Native transition, focus, query/retention races and scrolling still require implementation tests. The observation/text schemas and BRA-45 journal implementation are unchanged.
