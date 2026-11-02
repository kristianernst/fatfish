---
name: autonomous-coding-worker
description: Implement a scoped fatfish task autonomously, run the changed flow, recover setup problems, and return reproducible proof in the PR.
---

# Autonomous coding worker

Read `AGENTS.md` and the `coding-philosophy` repo skill. Collaboration rules (tickets, ownership, reporting back) live in Sidekicks at FAT/guidelines. Work within your ticket, your own worktree, and its success criteria.

## Own the loop

1. Verify the checkout, base commit, scope, and other agents' ownership before editing. State material assumptions. Resolve routine reversible details yourself; ask about missing information that changes the outcome.
2. Run the existing relevant flow before changing it. Start with `synthetic-feedback`. Establish expected output, a relevant failure/denial case, and how the result will be inspected.
3. Implement the smallest change. Prefer types, functions, and direct logic. Avoid speculative abstractions, defensive branches, and narration in code. Use concise explanatory docstrings only where complexity earns them.
4. Prove the changed flow on the cheapest honest surface: Linux fake-lane, synthetic, pure Rust, or docs. Use computer use / Chrome / Accessibility only when the task explicitly requires a native Mac proof. Inspect observable state, output, and exit codes. Do not substitute a fake UI or a screenshot of a fixture when that issue requires the real feature.
5. Fix failures within scope, rerun the relevant checks, and review the diff. Add tests for changed behavior or a reproduced bug when useful; do not add tests that merely mirror trivial edits.

## Unblock yourself

- Inspect the actual error, runbook, tool versions, and available environment before requesting help. Use the authorized package manager/tool setup or request the required sandbox escalation. Keep dependency installation locked and scoped.
- A missing display, macOS API, permission grant, signing identity, or external account capability is an environment constraint. Report the exact missing capability, what you tried, and the smallest owner action; continue independent checks.
- Do not disable sandbox/review safeguards, grant recording permissions, change CI expectations, or weaken default-deny to obtain green output.
- Escalate an unresolved design/correctness question with concise evidence, packaged with `oracle`. Do not keep retrying an unchanged failure without a new hypothesis.
- Package a recurring or consequential setup discovery into a concise repo skill with commands you actually verified. Put short tradeoffs in `docs/reflections/`; design docs belong in `docs/archive/`.

## Return proof

Before stopping, put this in the PR (and report it as the Sidekicks guidelines say):

- What changed and why, worktree/branch, current commit, and PR if created.
- Commands run, exit/results, and the behavior they establish. Include a targeted negative case when the change affects denial, lifecycle, storage, or validation.
- Relevant logs/screenshots with synthetic data only, and limitations such as native gates still unproved.
- Remaining blocker and next action with an owner, or a clear statement that the scoped work is ready for review.

Ready = proofs on the PR's head + `sh scripts/check.sh` exit 0 there. CI and bot reviews are not a gate. Open a plain PR against `main`; bring it up to date by merging `main` into it, never by force-push or rebase. A new commit invalidates prior proof for the changed diff. George merges small / ordinary PRs; Kristian merges large / critical-path. Never merge, enable auto-merge, or claim work is merged without checking GitHub.
