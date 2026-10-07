---
name: agent-report-back
description: Use when launching coding agents so they always report progress back via Linear fleet updates, can board discovered issues, and leave internal reflections instead of requiring polling.
---

# Agent report-back

At the end of every meaningful turn (done, blocked, waiting on owner, PR opened, CLEAN/fail), report without being asked.

## Required (fatfish)
Update the Linear Fatfish Fleet issue for that stream before stopping:
1. Refresh fleet fields in the description: Owner, Stage, PRs, Cloud agent (session id), Last commit (PR tip UTC if any).
2. Set Stage label only: Working / Watching 1/3 / 2/3 / 3/3 / Ready for review / Holding / Blocked / Done / Cancelled.
3. Add a short comment: what changed, proof commands/results, blocker if any, next action if owner is needed.
4. Never set Linear Status, Assignee, or Due date for fleet tracking.
5. Never merge unless the merge owner says so: George for small / ordinary PRs, Kristian for large / critical-path.

Codex/Astra orchestration is paused (2026-10-02). Report on the Fleet issue. Do not open a Codex desktop thread for fatfish. Ignore `chatgpt-codex-connector` auto-reviews as a merge gate.

## When you stumble on other issues
Do not silently ignore real problems outside the current stream.

### Actionable work → create a Linear task
If the issue is concrete and worth doing later or in parallel:
1. Query Fatfish Fleet first so you do not re-board an existing row / PR.
2. Create a new Fatfish Fleet issue with a clean Task name.
3. Stage=`Holding` if you are only filing it; Stage=`Working` only if you immediately start a new dedicated stream (and only if collision rules allow).
4. In description: Owner, Stage, PRs (none), Cloud agent (none or new session), Last commit (none), plus a short "Discovery" section linking the parent issue/session and why it matters.
5. Comment on the parent issue with the new issue id.
6. Do not auto-expand into M1.1+ product scope. Prefer hygiene / blockers / correctness finds unless Kristian asked for broader work.
7. Ping Bobby Dragonhawk in the issue comment if priority is unclear.

### Context / tradeoffs → write a reflection
If it is not ready to become a task, or the learning should survive even after the task exists:
- Add `docs/reflections/YYYY-MM-DD-short-slug.md` using the template in `docs/reflections/README.md`.
- Keep it short: what we hit, why it matters, options, recommended next step.
- Link Linear ids when relevant.

You may do both: board a Holding task and leave a reflection.
