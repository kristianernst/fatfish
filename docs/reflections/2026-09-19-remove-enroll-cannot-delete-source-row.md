# Remove enroll cannot delete the journal source row

- Date: 2026-09-19
- Session: bc-c6dbc757-2d09-57ef-acd5-f3778b678523
- Related issue: BRA-88
- Area: owner UI

## What we hit
`observations.source_id` references `sources(source_id, workspace_id)`. `DELETE FROM sources` fails (`sqlite_query_19`) while that enroll's captures remain.

## Why it matters
Explore-20 Remove enroll must drop that Owner-list entry only and keep journal + other sources. Deleting the source row is not compatible with journal-preserved.

## Options / tradeoffs
- Owner-list flag (`enroll_removed`), same class as Forget device / Clear recent.
- Soft-withdraw the identity JSON (schema/enrollment change).
- Forget::Source the journal (violates "journal stays").

## Recommended next step
Keep the list-entry flag. Journal source rows stay so captures remain addressable.
