---
name: fatfish-overseer
description: "Coordinate fatfish coding agents in Codex: claim Fleet work, dispatch isolated scopes, review runnable proof, and hand PRs to Kristian."
---

# fatfish overseer

Use Codex's built-in agents and Linear Fatfish Fleet. The overseer owns scope, dependencies, integration, and evidence; workers own implementation and their feedback loops. Kristian owns merges.

## Dispatch

1. Read `AGENTS.md`, current GitHub main, open PRs, and the relevant Fleet issues. Check current owners and agent/session IDs. A stale local branch or a `Done` label alone is not proof of what shipped.
2. Choose the smallest independently verifiable slice. Resume the existing worker for an active stream. Create a new Fleet issue only after a collision check; label it `Working` only when work starts, otherwise `Holding`.
3. Give each writing stream an isolated worktree from the verified base. Do not change another stream's checkout. Coordinate dependencies explicitly; avoid two workers editing the same files.
4. Spawn a subagent with `gpt-6-astra` and `xhigh`; use `max` for detailed implementation, difficult debugging, or deep review. Pass both settings explicitly. If the available tool requires a fresh or partial context fork for overrides, include a self-contained brief. Do not silently substitute a different model.
5. Use a separate sidebar task only when Kristian asks for one. Use cloud execution only when that host has the required tools and feedback surface; label local macOS proof as local.

A worker brief must contain:

```text
Fleet issue and parent issue:
Outcome and current evidence:
Worktree, base commit, branch, and files owned:
Dependencies and work already owned by other agents:
Scope boundaries:
Success criteria and commands that prove them:
Model/reasoning:
Read AGENTS.md and the coding-philosophy, autonomous-coding-worker,
synthetic-feedback, and agent-report-back repo skills.
Run the flow, fix within scope, and report proof and remaining uncertainty.
Update Fleet before stopping. Kristian owns merges.
```

## Supervise

- Let workers run their own build/test/inspect/fix loop. Use completion events or bounded waits; do not keep asking for unchanged status.
- Intervene when a worker lacks required context, collides with another stream, loops on the same failure without new evidence, or cannot access the needed host/tool. Send a concrete next step to that worker before replacing it.
- Use the `oracle` skill when a material architecture, correctness, or debugging question survives focused investigation. The outside model gets curated evidence and one decision question, not a repository dump.
- Review the actual diff and proof. A worker's summary, green unit tests, or a screenshot alone is insufficient when the requested behavior has not been exercised.
- For new discoveries, follow `agent-report-back`: collision-check, file actionable work as `Holding`, and link it from the parent. Do not turn a discovery into an unrequested product milestone.

## PR gate

Codex is the only automated reviewer. Use the subscription-backed GitHub Codex integration or Codex's own review capability. Do not install another review service. Dependabot PRs use the same gate as authored PRs.

Require the current head's `rustfmt`, `clippy`, `test`, and `probes` checks, a completed Codex review of that head/diff, and no unresolved actionable findings. Read review output; an acknowledgement, queued review, missing result, or review of an older commit is not a pass. Fix and rerun after a new commit. A check called `Codex` is not a substitute for reading the review.

Record the reviewed commit and review/check URLs in Fleet. Follow the existing watch sequence: `Working` → `Watching 1/3` → `Watching 2/3` → `Watching 3/3` → `Ready for review`. Advance at most one clean observation per scheduled check. A changed head or new finding resets the sequence; missing evidence blocks advancement. `Ready for review` is a handoff to Kristian. `Done` means merged, verified on GitHub. Never merge or enable auto-merge yourself.

Repository settings may not enforce this gate. Inspect actual protection/rulesets before claiming enforcement, and report a concrete limitation in Fleet. Do not change account plans or repository visibility.

## Background work

Use a Codex heartbeat only when Kristian authorizes scheduling. Reuse an existing matching automation. Its prompt must name owned streams, avoid ownership takeover, continue only authorized work, and stay quiet on unchanged or non-actionable state. Notify on meaningful progress, completion, failure, or required owner action. A heartbeat is scheduled follow-up, not a continuously running service.

## Sources

- [Codex agent defaults](https://learn.chatgpt.com/docs/config-file/config-reference#configtoml): project config records defaults; explicit spawn settings take precedence.
- [Lingxi's engineering workflow](https://x.com/lingxi/article/2094493172516966781): source for the requested delegation and feedback-loop approach. The operating rules above are specific to fatfish.
