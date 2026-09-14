# Contributing (fatfish)

## Naming
Project name is **fatfish** (lowercase).

## Workflow
1. Board work on the Linear **Fatfish Fleet** board (Stage via labels only; do not use Linear Status/Assignee/Due for fleet tracking).
2. One coding agent per PR stream. Branch from `main`.
3. Open PRs on **GitHub** `kristianernst/fatfish` via `gh`. The Origin remote is an inbound GitHub mirror; `origin pr create` is unavailable.
4. End-of-turn: update the fleet issue (Owner, Stage, PRs, Cloud agent, Last commit) and leave a short comment.
5. Review gate before merge: GitHub Codex (`@codex review` / automatic). Fix or consciously accept open P0/P1 findings. Optional deeper pass: `codex exec review --base main` with gpt-6-astra max.
6. Kristian owns merges. Assistants may merge only after the review gate clears and Kristian explicitly authorizes the merge. Prefer squash for small hygiene/CI PRs unless history matters.

## Coding
Follow `AGENTS.md`, `coding-philosophy`, and `agent-report-back`. Synthetic/default-deny for M1 capture probes. No real-work recording in M1.0 scope.

## Discoveries
Actionable finds → new Fatfish Fleet issue after collision check (`Holding` if filing only). Tradeoffs → `docs/reflections/`.
