---
name: oracle
description: Settle a material fatfish design or debugging uncertainty by preparing a focused context package for whoever reviews it.
---

# Oracle

Use when focused local investigation leaves a consequential question unresolved, or when Kristian requests `oracle` / `@oracle`. Prepare the context package below and hand it to the person who asked.

## Prepare a decision

Inspect the relevant execution path, contracts, failing output, and attempts first. Write a small living context package under `docs/oracle/<topic>/expert-context.md`. Frozen spec and design-doc handoff stays in `docs/archive/`. Include:

- The decision and desired outcome in plain language.
- Relevant commit, scope, constraints, and a short map of the code path.
- Exact narrow code excerpts, decisive logs, and useful synthetic assets.
- Confirmed facts, inferences, unknowns, and approaches already tried.
- One synthesis question asking for a recommendation, tradeoffs, and verification.

Curate the package directly. A `context-maximizer` skill is optional and not required. After the decision, a short note can also go in `docs/reflections/`. Exclude credentials, personal recordings, unrelated private material, and full-repository dumps. Reinspect the package before handing it over.
