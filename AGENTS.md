# Agent instructions (fatfish)

Follow the coding philosophy in `.agents/skills/coding-philosophy/SKILL.md`.

Also:
- Design docs live under `docs/archive/`, not the repo root. Living oracle context packages live under `docs/oracle/` (not the frozen handoff tree).
- Synthetic inputs and default-deny for M1 capture work. No unrestricted real-work recording.
- Prefer computer use / Chrome / Accessibility for end-to-end proof. Package sticky learnings as repo skills.
- Kristian owns merges. Do not merge unless he explicitly says so.

## Cursor Cloud Agent defaults
- Use `fatfish` in new product text. Preserve archived filenames and checksummed handoff artifacts.
- Coordinate streams with `.agents/skills/fatfish-overseer/SKILL.md`; give every worker `.agents/skills/autonomous-coding-worker/SKILL.md`.
- Delegate bounded, independent work. Default lane: Cursor Cloud Agent, model `grok-4.7`, non-fast, reasoning effort `xhigh`, environment `kristianernst/fatfish`. Do not spawn Codex or GPT-6 Astra. `.codex/config.toml` is paused and is not a live default.
- Check Fleet ownership and open PRs before dispatch. Each writer gets its own worktree and a concrete scope, success criteria, and proof commands. Reuse an existing worker before creating a replacement.
- GitHub `kristianernst/fatfish` is the PR/CI source of truth. Inspect remotes: `origin` may be the Cursor mirror and may lag the `github` remote.
- Use Graphite's `gt` CLI for branch/stack changes, commits, restacking, and PR submission or updates. Use raw git for inspection, staging, and primitives that `gt` does not cover.
- If Graphite submission is unavailable because the repo is not synced, use the existing authenticated GitHub tools to push the owned branch and open/update its PR. Do not enroll the repository in another integration to unblock submission.
- Run the changed flow and inspect its output before reporting success. Start with `.agents/skills/synthetic-feedback/SKILL.md`; native capture gates require separate evidence.
- George Astra merge-review gate is paused (2026-10-02). Hand off Ready with proofs and `sh scripts/check.sh` exit 0. Merge without Astra CLEAR. No Codex or Astra tip reviews. Dependabot may propose updates; it does not satisfy the review gate. Check CI against the current PR head. Never enable auto-merge. Kristian owns merges.
- Use `.agents/skills/oracle/SKILL.md` for deep uncertainty: a curated context package. Do not consult GPT-6 Astra.
- Make routine, reversible implementation decisions autonomously. Ask only when missing information materially changes scope or correctness, or an owner action is actually required.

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
