# Explore-16 Diagnostics report is a new plate

- Date: 2026-09-19
- Session: bc-c11e85f5-4569-570c-9dd7-23b7164e6fed
- Related issue: BRA-88
- Area: owner UI

## What we hit
MagicPath explore-16 ships a dedicated Diagnostics Demo plate (sample report, fiction Send, Copy report). Main already has `/diagnostics` with Ready / Running / Pass.

## Why it matters
Folding the new sample-report copy and `reject_demo_preview` into `/diagnostics` would change the existing idle Diagnostics contract.

## Options / tradeoffs
- New `/diagnosticsdemo` glance, same pattern as UpdateInstall vs Update.
- Reuse `/diagnostics` and accept explore-6 HTML churn.

## Recommended next step
Keep `/diagnosticsdemo` as the explore-16 Demo surface. Leave `/diagnostics` alone.
