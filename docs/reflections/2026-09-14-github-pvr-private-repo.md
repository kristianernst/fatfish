# GitHub private vulnerability reporting is public-repo-only

- Date: 2026-09-14
- Session: `bc-5fc7a7dd-0bea-5e53-af1a-1d2f5cd47f69`
- Related issue: BRA-33
- Area: SECURITY.md / GitHub repository settings

## What we hit
`kristianernst/fatfish` is private. GitHub private vulnerability reporting and repository security advisories are public-repo features (private-repo advisories deprecated 2024-05-15). `PUT /repos/kristianernst/fatfish/private-vulnerability-reporting` returned 404 as `cursor[bot]` (no admin). GraphQL has no enable mutation; Repository only exposes `isSecurityPolicyEnabled` / `securityPolicyUrl`.

## Why it matters
SECURITY.md can name the exact Advisories URL, but that form cannot accept outsider reports while the repo stays private. Enabling the setting is owner-only and only applies after the repo is public.

## Options / tradeoffs
- Keep the repo private: GitHub PVR is not a working inbound channel.
- Make the repo public, then Settings → Security → Advanced Security → Private vulnerability reporting → Enable.
- Do not invent a personal email (BRA-33 decision).

## Recommended next step
Kristian: if the GitHub channel should actually receive reports, publicize the repo (or accept that only people who can already see the private repo can open `/security/advisories/new`) and enable PVR. Otherwise pick a different monitored private path later.
