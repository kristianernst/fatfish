# fatfish in Codex

The workflow gives each coding agent a clear piece of work and a way to prove it works. Codex coordinates those agents, Linear Fatfish Fleet records ownership and evidence, and Kristian decides when to merge.

## Start work

Open the fatfish project in Codex and describe the outcome, or name a Fleet issue:

```text
Use $fatfish-overseer to work on BRA-N. Give agents independent scopes,
run the affected flow, and bring back reviewed PRs with proof.
```

The [overseer skill](../../.agents/skills/fatfish-overseer/SKILL.md) checks existing owners and PRs, then gives each writer an isolated worktree, a complete brief, and observable success criteria. The [worker skill](../../.agents/skills/autonomous-coding-worker/SKILL.md) makes the worker responsible for running, inspecting, and fixing its own flow. Workers use the existing [coding philosophy](../../.agents/skills/coding-philosophy/SKILL.md).

| Work | Model | Reasoning |
| --- | --- | --- |
| Default worker | GPT-6 Astra | xhigh |
| Detailed implementation, difficult debugging, deep review | GPT-6 Astra | max |
| Oracle consultation for deep uncertainty | GPT-6 Astra in ChatGPT | Pro |

[Project config](../../.codex/config.toml) sets the worker defaults for trusted checkouts. The overseer also passes them explicitly at dispatch, so a worker does not accidentally inherit its reasoning level. No additional orchestration service is needed.

## Feedback and review

Workers can run [the current synthetic feedback loop](../../.agents/skills/synthetic-feedback/SKILL.md) immediately. It checks the actual Rust probes, expected denials, and the native build on macOS. The full simulator remains tracked by [BRA-31](https://linear.app/brainf/issue/BRA-31/holding-agent-feedback-simulator-post-m10-basics). It should wrap the implemented capture path when that exists, with synthetic sources and deterministic replay/reset. Native permissions, capture isolation, and encryption still need their own proof.

Graphite's `gt` CLI manages branches, commits, stacks, and PR submission or updates. Codex is the only automated code reviewer, using the existing subscription-backed integration. Dependabot proposes dependency updates, which go through the same CI and Codex review as other PRs. The overseer reads review findings and checks the current commit before advancing Fleet. Kristian retains merge ownership. A green check on an older commit does not cover a new change.

## Deep feedback

Ask for `$oracle`, or let the overseer invoke it for a consequential unresolved question. The [oracle skill](../../.agents/skills/oracle/SKILL.md) curates the relevant code, traces, constraints, and one synthesis question, then uses ChatGPT with the requested model and Pro reasoning. Its advice is checked against the repository and tested locally.

On 2026-09-14, both Chrome and the in-app browser were verified signed in and showing `6 Pro`. Chrome's thinking control showed `Pro, 5 of 5`, with `Latest` in the model selector. The in-app browser is ready for consultation. This was an access check; no oracle answer was requested. Verify the resolved model again when consulting, since `Latest` can change.

## Follow-up

Each worker updates its Fleet issue before stopping: owner, stage, PR, session, commit, proof, and any required action. Only the Stage label is used for tracking. [Report-back instructions](../../.agents/skills/agent-report-back/SKILL.md) define the exact fields.

Kristian authorized a Codex heartbeat every 30 minutes for active work. It follows streams owned by this overseer, resumes authorized work when needed, and stays quiet when nothing meaningful has changed. It never takes over another owner's stream or merges. The schedule is managed in the Codex app, separately from this repository.

The personal `like-me` skill was already installed globally in Codex and matched the Downloads copy exactly on 2026-09-14. It was also verified present in Grok Bot's private skill catalog with the same instructions. It remains a personal writing skill; the repo carries the coding and orchestration rules.

Setup and live proof are tracked in [BRA-35](https://linear.app/brainf/issue/BRA-35/codex-orchestration-worker-defaults-feedback-loop-and-oracle-handoff). See the [synthetic run evidence](../reflections/2026-09-14-synthetic-feedback-loop.md) for its scope and limitations.
