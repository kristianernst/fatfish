# Collaborator-only vulnerability reporting while fatfish is private

- Date: 2026-09-14
- Session: `bc-5fc7a7dd-0bea-5e53-af1a-1d2f5cd47f69`
- Related issue: BRA-33
- Area: SECURITY.md / GitHub repository settings

## What we hit
`kristianernst/fatfish` is private. `PUT /repos/kristianernst/fatfish/private-vulnerability-reporting` returned 404 as `cursor[bot]` (no admin). GraphQL has no enable mutation. GitHub PVR / outsider advisory reports are public-repo features.

## Why it matters
Advertising `/security/advisories/new` as a public/private-researcher path is dishonest: people without repo access cannot use it, and PVR is not enabled.

## Options / tradeoffs
- **Chosen:** collaborator-only reporting via Security → Advisories while the repo stays private. No personal email. Do not publicize the repo for this task.
- Later optional: a monitored email, or publicize the repo and enable PVR.

## Recommended next step
Keep SECURITY.md collaborator-only. Remaining non-collaborator channel is owner work, not this PR.
