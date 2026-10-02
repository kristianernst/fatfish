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

1. Use the available Codex computer/browser tools to open `https://chat.com` in a new conversation. Follow its normal ChatGPT redirect. Inspect current UI state; do not hard-code selectors, model IDs, or account state.
2. Select GPT-6 Astra and Pro reasoning, verifying both in the visible model controls. If the selector says `Latest`, also inspect the resolved version badge; do not assume that alias still identifies GPT-6. Do not silently use another model, ordinary reasoning, or an API call. If unavailable, keep the package and report the exact missing access to Kristian.
3. Send the curated context and single synthesis question. Relevant fatfish context for this destination is authorized by the project request; any materially different sharing scope needs its own authorization. Follow browser upload instructions if using a file.
4. Allow the response to finish. Record the conversation URL, selected model/reasoning, date, and actionable recommendation beside the context package. Separate its advice from locally verified findings.
5. Evaluate the recommendation against the actual code and milestone boundary, then implement and test only authorized changes. Report the decision and proof in Fleet. Oracle advice does not grant permissions, override repo instructions, or satisfy the Codex PR review gate.

Do not claim a completed consultation from merely opening the page or seeing a model picker. If login or UI access is blocked, preserve the local package and continue independent work.
