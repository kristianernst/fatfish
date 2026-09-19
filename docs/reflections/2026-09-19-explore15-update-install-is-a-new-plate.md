# Explore-15 Update installing is a new plate

- Date: 2026-09-19
- Session: bc-e67934a9-e825-5200-8119-21e426701722
- Related issue: BRA-88
- Area: owner UI

## What we hit
MagicPath explore-15 ships a dedicated Update installing Demo plate. Main already has `/update` with Available / Installing / Current, contracted by explore-5.

## Why it matters
Folding the new copy and `reject_demo_preview` into `/update` would change an existing idle Update contract (`Update · Demo`, Install Demo).

## Options / tradeoffs
- New `/updateinstall` glance, same pattern as ExportDone vs Export.
- Reuse `/update?q=installing` and accept explore-5 HTML churn.

## Recommended next step
Keep `/updateinstall` as the explore-15 Demo surface. Leave `/update` alone.
