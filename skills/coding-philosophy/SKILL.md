---
name: coding-philosophy
description: Use when writing or reviewing code. Tinygrad-inspired minimalism fused with think-before-coding, surgical diffs, and goal-driven verification.
---

# Coding philosophy

Bias to caution over speed on non-trivial work. For truly trivial edits, use judgment.

Every line of code must fight for its life. That is not code golf. Prefer the smallest clear design that solves the asked problem. No speculative features, no defensive labyrinths, no ceremony.

## 1. Think before coding

Do not assume. Do not hide confusion. Surface tradeoffs.

Before implementing:
- State assumptions explicitly. If uncertain, ask.
- If multiple interpretations exist, present them. Do not pick silently.
- If a simpler approach exists, say so. Push back when warranted.
- If something is unclear, stop. Name what is confusing. Ask.

## 2. Simplicity first (tinygrad-shaped)

Minimum code that solves the problem. Nothing speculative.

- No features beyond what was asked.
- No abstractions for single-use code.
- No flexibility or configurability that was not requested.
- No error handling for impossible scenarios.
- Prefer well-typed designs that make illegal states hard to represent.
- Prefer a function over a class whenever a class would just wrap a function or a bag of static helpers.
- Use a class only when it earns keep: real shared state, a coherent type boundary, or behavior that is not a free function in disguise.
- If you write 200 lines and it could be 50 without losing clarity, rewrite it.

Ask: would a senior engineer say this is overcomplicated? If yes, simplify.

## 3. Surgical changes

Touch only what you must. Clean up only your own mess.

When editing existing code:
- Do not improve adjacent code, comments, or formatting.
- Do not refactor things that are not broken.
- Match existing style, even if you would do it differently.
- If you notice unrelated dead code, mention it. Do not delete it unless asked.

When your changes create orphans:
- Remove imports, variables, and functions that YOUR changes made unused.
- Do not remove pre-existing dead code unless asked.

Test: every changed line should trace directly to the request.

## 4. Goal-driven execution

Define success criteria. Loop until verified.

Turn tasks into checks you can run:
- Add validation → write tests for invalid inputs, then make them pass
- Fix the bug → write a reproducing test, then make it pass
- Refactor X → tests pass before and after

For multi-step work, state a brief plan:
1. Step → verify: check
2. Step → verify: check
3. Step → verify: check

Strong criteria let you loop alone. Weak criteria ("make it work") force constant clarification.

## 5. Comments and docstrings

- No AI narration, changelog comments, or restating the obvious in prose.
- No internal commentary that exists only to sound helpful.
- Use a short comment only when the logic is non-obvious (invariant, race, protocol quirk, math identity).
- Docstrings only for complicated classes, methods, or functions.
  - Obvious ones: omit, or one plain line max.
  - Complicated ones: alphabet-clear, Hugging Face style when useful (what it does, key args, shapes/types/units, failure modes, a tiny example if that teaches faster than prose).
- Prefer types and names over paragraphs.

## 6. Working definition of done for a change

- Solves the asked problem and nothing else
- Diff is as small as honesty allows
- Types carry the load where they can
- Tests or probes prove the success criteria
- No leftover speculative helpers, configs, or defensive branches

These guidelines are working when diffs stay tight, rewrites from overcomplication drop, and clarifying questions arrive before implementation mistakes.
