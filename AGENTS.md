# Agent instructions (fatfish)

## Mission

fatfish captures my work on my own machine, keeps it encrypted, and serves it back as context. The point is that my agents (and me) can work from what i've actually been doing instead of starting from zero every time. agents are a first-class user here, and to me the cleanest way for them to plug in is the CLI. MCP can sit on top later if it earns its place.

continuity comes first. if capture doesn't work reliably on every device i use, nothing built on top of it matters. privacy is not negotiable either: everything is encrypted, capture is off by default, and nothing personal gets recorded until i explicitly say go.

it should be easy to install, a bit like Goldfish: download it from the web and run it, without me paying for Apple's developer program. Mac first is fine, but fatfish can't be Mac only.

when you pick up work on your own (a feature, a perf improvement, a cleanup), check it against this. does it make capture more reliable, keep it private, or make the context more useful? if yes, go. if it's a small improvement, call it a small improvement. measure it, show it, and pitch anything bigger before building it.

Follow the coding philosophy in `.agents/skills/coding-philosophy/SKILL.md`.

Also:
- Design docs live under `docs/archive/`, not the repo root. Living oracle context packages live under `docs/oracle/` (not the frozen handoff tree).
- Synthetic inputs and default-deny for M1 capture work. No unrestricted real-work recording.
- Prefer Linux fake-lane / synthetic / pure Rust / docs proofs. Use computer use / Chrome / Accessibility only when the Linear issue explicitly requires native/Mac prove. BRA-93 Dock A/B stays HOLD: no Dock/Auto/Sleep relaunches. Package sticky learnings as repo skills.
- Any UI work uses Symposium/SPACE design tokens (Figma https://www.figma.com/design/b0qMolBxAgTpwtUnKUFpwa; craft playbook https://app.notion.com/p/3dd19f07470181a98801db2ddfdc9734). Cool grays, optional steel on Primary only, pill/radius ~28, Inter + Info styles, sentence case, lime for live/done only.
- George merges small / ordinary PRs. Kristian merges large / critical-path. Do not merge unless that owner says so.

## Cursor Cloud Agent defaults
- Use `fatfish` in new product text. Preserve archived filenames and checksummed handoff artifacts.
- Coordinate streams with `.agents/skills/fatfish-overseer/SKILL.md`; give every worker `.agents/skills/autonomous-coding-worker/SKILL.md`.
- Delegate bounded, independent work. Default lane: Cursor Cloud Agent, model `grok-4.7`, non-fast, reasoning effort `xhigh`, environment `kristianernst/fatfish`. Do not spawn Codex or GPT-6 Astra. `.codex/config.toml` is paused and is not a live default.
- Check Fleet ownership and open PRs before dispatch. Each writer gets its own worktree and a concrete scope, success criteria, and proof commands. Reuse an existing worker before creating a replacement.
- GitHub `kristianernst/fatfish` is the PR/CI source of truth. Inspect remotes: `origin` may be the Cursor mirror and may lag the `github` remote.
- Use Graphite's `gt` CLI for branch/stack changes, commits, restacking, and PR submission or updates. Use raw git for inspection, staging, and primitives that `gt` does not cover.
- If Graphite submission is unavailable because the repo is not synced, use the existing authenticated GitHub tools to push the owned branch and open/update its PR. Do not enroll the repository in another integration to unblock submission.
- Run the changed flow and inspect its output before reporting success. Start with `.agents/skills/synthetic-feedback/SKILL.md`; native capture gates require separate evidence.
- George Astra merge-review gate is paused (2026-10-02). Ready = tip proofs + `sh scripts/check.sh` exit 0 + George review (no Codex/Astra CLEAR). Ignore `chatgpt-codex-connector` auto-reviews as a merge gate. No Codex or Astra tip reviews. Dependabot may propose updates; it does not satisfy the review gate. Check CI against the current PR head. Never enable auto-merge. George merges small / ordinary PRs; Kristian merges large / critical-path.
- Use `.agents/skills/oracle/SKILL.md` for deep uncertainty: a curated context package. Do not consult GPT-6 Astra.
- Make routine, reversible implementation decisions autonomously. Ask only when missing information materially changes scope or correctness, or an owner action is actually required.

## Report back (required)
At the end of every meaningful turn, update the Linear Fatfish Fleet issue before stopping:
- Refresh Owner / Stage / PRs / Cloud agent (session id) / Last commit in the description
- Move Linear Status with the ladder (In Progress → In Review → Done) and set the matching Stage label (Working / Ready for review / Done). Do not change Assignee or Due.
- Short comment: what changed, proof, blocker, next owner action if any
Do not wait to be polled. Bobby and the fleet watcher read Linear.

## Early-ack / empty-transcript death
Symptom: a Cloud Agent dies after the first ack with zero tools, or the transcript is empty / status error before work. This is not a prompt or env miss.
Response: HOLD the stream and cool off. At most one controlled A/B (text-only preferred). If that dies, stop and escalate Cursor infra via Al → Kristian. Codex is not an alternate while paused (2026-10-02). Do not chain relaunches.
Playbook §0 item 12 and §7: https://app.notion.com/p/3dd19f07470181f9ae86cf351cb15ecd
Postmortem: https://app.notion.com/p/3ea19f074701818b9084edafe8b6e7de

## Discoveries and reflections
When you stumble on other issues:
- Actionable work: create a Fatfish Fleet Linear task after a collision check. Use Stage=`Holding` if filing only; `Working` only for a new dedicated stream you start now. Comment the parent issue with the new id.
- Context/tradeoffs: write `docs/reflections/YYYY-MM-DD-short-slug.md` (see `docs/reflections/README.md`). Short, concrete, no AI narration.
- You may do both. Prefer correctness/hygiene discoveries over silent scope expansion.
