# Agent instructions (FatFish)

Follow the coding philosophy in `.agents/skills/coding-philosophy/SKILL.md` (also `skills/coding-philosophy/SKILL.md` and `CLAUDE.md`).

Also:
- Design docs live under `docs/archive/`, not the repo root.
- Synthetic inputs and default-deny for M1 capture work. No unrestricted real-work recording.
- Prefer Codex CLI computer use / Chrome / Accessibility for end-to-end proof. Package sticky learnings as repo skills.
- Kristian owns merges. Do not merge unless he explicitly says so.

## Report back (required)
At the end of every meaningful turn, update the Linear Fatfish Fleet issue before stopping:
- Refresh Owner / Stage / PRs / Cloud agent (session id) / Last commit in the description
- Stage label only (never Linear Status / Assignee / Due)
- Short comment: what changed, proof, blocker, next owner action if any
Do not wait to be polled. Bobby and the fleet watcher read Linear.

## Discoveries and reflections
When you stumble on other issues:
- Actionable work: create a Fatfish Fleet Linear task after a collision check. Use Stage=`Holding` if filing only; `Working` only for a new dedicated stream you start now. Comment the parent issue with the new id.
- Context/tradeoffs: write `docs/reflections/YYYY-MM-DD-short-slug.md` (see `docs/reflections/README.md`). Short, concrete, no AI narration.
- You may do both. Prefer correctness/hygiene discoveries over silent scope expansion.
