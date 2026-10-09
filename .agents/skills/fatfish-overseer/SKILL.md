---
name: fatfish-overseer
description: "Coordinate fatfish coding agents: claim Fleet work, dispatch isolated scopes, review runnable proof, and hand small / ordinary PRs to George and large / critical-path PRs to Kristian."
---

# fatfish overseer

Use Cursor Cloud Agents and Linear Fatfish Fleet. Do not spawn Codex or GPT-6 Astra. The overseer owns scope, dependencies, integration, and evidence; workers own implementation and their feedback loops. George merges small / ordinary PRs; Kristian merges large / critical-path.

## Dispatch

1. Read `AGENTS.md`, current GitHub main, open PRs, and the relevant Fleet issues. Check current owners and agent/session IDs. A stale local branch or a `Done` label alone is not proof of what shipped.
2. Choose the smallest independently verifiable slice. Resume the existing worker for an active stream. Create a new Fleet issue only after a collision check; label it `Working` only when work starts, otherwise `Holding`.
3. Give each writing stream an isolated worktree from the verified base. Do not change another stream's checkout. Coordinate dependencies explicitly; avoid two workers editing the same files.
4. Dispatch a Cursor Cloud Agent: model `grok-4.7`, non-fast, reasoning effort `xhigh`, environment `kristianernst/fatfish`. Do not spawn `gpt-6-astra` or Codex. Pass that lane in the brief.
5. Use a separate agent only when Kristian asks for one. Use cloud execution only when that host has the required tools and feedback surface; label local macOS proof as local.

A worker brief must contain:

```text
Fleet issue and parent issue:
Outcome and current evidence:
Worktree, base commit, branch, and files owned:
Dependencies and work already owned by other agents:
Scope boundaries:
Success criteria and commands that prove them:
Lane: Cursor CA grok-4.7 non-fast xhigh, env kristianernst/fatfish
Read AGENTS.md and the coding-philosophy, autonomous-coding-worker,
synthetic-feedback, and agent-report-back repo skills.
Run the flow, fix within scope, and report proof and remaining uncertainty.
Update Fleet before stopping. George merges small / ordinary PRs; Kristian merges large / critical-path.
```

## Supervise

- Let workers run their own build/test/inspect/fix loop. Use completion events or bounded waits; do not keep asking for unchanged status.
- Intervene when a worker lacks required context, collides with another stream, loops on the same failure without new evidence, or cannot access the needed host/tool. Send a concrete next step to that worker before replacing it.
- Use the `oracle` skill when a material architecture, correctness, or debugging question survives focused investigation. Prepare a curated context package and one decision question, not a repository dump. Do not consult GPT-6 Astra.
- Review the actual diff and proof. A worker's summary, green unit tests, or a screenshot alone is insufficient when the requested behavior has not been exercised.
- For new discoveries, follow `agent-report-back`: collision-check, file actionable work as `Holding`, and link it from the parent. Do not turn a discovery into an unrequested product milestone.

## PR gate

No Codex or Astra tip reviews. While the George Astra merge-review gate is paused (2026-10-02), Ready = tip proofs + `sh scripts/check.sh` exit 0 + George review (no Codex/Astra CLEAR). Ignore `chatgpt-codex-connector` auto-reviews as a merge gate. Do not install another review service. Dependabot PRs use the same proof gate as authored PRs.

The merge gate is proofs plus `sh scripts/check.sh` exit 0 on that head. `ci.yml` job names (`rustfmt`, `clippy`, `test`, `probes`) are a partial mirror. The workflow triggers on every PR, pushes to main, and workflow_dispatch but fails on billing (GitHub Actions). A new commit invalidates prior proof. Fix and rerun after a new commit.

Fleet status moves In Progress → In Review → Done, with Stage Working / Ready for review / Done. While Astra is paused, do not wait on Astra CLEAR, Codex review ticks, or `chatgpt-codex-connector` auto-reviews. `Ready for review` is the handoff once tip proofs, `sh scripts/check.sh` exit 0, and George review are on the current head. A changed head invalidates that proof. `Done` means merged, verified on GitHub. George merges small / ordinary PRs; Kristian merges large / critical-path. Never merge or enable auto-merge yourself.

Repository settings may not enforce this gate. Inspect actual protection/rulesets before claiming enforcement, and report a concrete limitation in Fleet. Do not change account plans or repository visibility.

## Background work

Do not schedule Codex or Astra heartbeats. Codex/Astra for fatfish is paused (2026-10-02).

## Sources

- `.codex/config.toml` is paused and is not a live spawn default.
- [Lingxi's engineering workflow](https://x.com/lingxi/article/2094493172516966781): source for the requested delegation and feedback-loop approach. The operating rules above are specific to fatfish.
