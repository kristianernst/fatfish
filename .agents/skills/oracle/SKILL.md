---
name: oracle
description: Get deep external feedback on a material fatfish design or debugging uncertainty by preparing a focused context package. GPT-6 Astra and Codex consultation are paused.
---

# Oracle

Use when focused local investigation leaves a consequential question unresolved, or when Kristian requests `oracle` / `@oracle`. Do not consult GPT-6 Astra or use Codex for fatfish (paused 2026-10-02). Prepare the context package below; do not run the browser consultation.

## Prepare a decision

Inspect the relevant execution path, contracts, failing output, and attempts first. Write a small living context package under `docs/oracle/<topic>/expert-context.md`. Frozen spec and design-doc handoff stays in `docs/archive/`. Include:

- The decision and desired outcome in plain language.
- Relevant commit, scope, constraints, and a short map of the code path.
- Exact narrow code excerpts, decisive logs, and useful synthetic assets.
- Confirmed facts, inferences, unknowns, and approaches already tried.
- One synthesis question asking for a recommendation, tradeoffs, and verification.

Curate the package directly. A `context-maximizer` skill is optional and not required. After consultation, a short note can also go in `docs/reflections/`. Exclude credentials, personal recordings, unrelated private material, and full-repository dumps. Reinspect the package before sending it.

## Consult through the browser

Paused 2026-10-02. Do not run this section. Do not open ChatGPT, select GPT-6 Astra, or use Codex for fatfish.

Steps 1–5 were removed in BRA-144 (#107). To reopen, restore them from `bf70f0075afe9ce75c10aab0bf84e66ce20d0f08:.agents/skills/oracle/SKILL.md` (`git show bf70f007:.agents/skills/oracle/SKILL.md`).
Do not claim a completed consultation from merely opening the page or seeing a model picker. If login or UI access is blocked, preserve the local package and continue independent work.
