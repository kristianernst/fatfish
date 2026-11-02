# Changelog

High-level notes. This file moves when a meaningful chunk lands (milestone, merge cluster, or release). Day-to-day M1 work is in [docs/changelog/m1.md](docs/changelog/m1.md).

No generator. Only record what shipped.

## 2026-10-14: shell history and Claude Code prompts

- Two new opt-in sources. `fatfish source enable shell` then `fatfish feed-shell` stores the last 30 days of zsh or bash commands, skipping ones that may hold a secret. `fatfish source enable transcripts` then `fatfish feed-transcripts` stores the prompts typed to Claude Code, one item per prompt. Ingest lines for both may carry `captured`.

## 2026-10-13: consent upgrade is loud

- An existing journal with items and no consent row stays off. `fatfish status` lists those sources as off and names `fatfish source enable` for each one. Opening the journal does not enable them.
- `Capture is off until you connect a source` shows only when nothing is consented.

## 2026-10-09: SPACE source rows match the CLI

- The ui/space Sources panel shows an idle source the way `fatfish status` does: its detail, with "Idle, last event" and the time on the right. A source that is not connected now has a chevron, like a failed one, so it reads as a row you open to connect it (BRA-268, #206).

## 2026-10-09: CLI stdout write errors

- A closed stdout pipe now makes fatfish exit 2 instead of 0. An existing non-zero exit (e.g. a 64 usage error) is now kept when stdout also fails.

## 2026-10-08: static SQLCipher, SPACE UI, hygiene sweep

- Platform-neutral engine started (BRA-166): PR1a statically links the pinned SQLCipher 4.19.0 behind `Connection` with a fail-closed self-check (#121). PR1b drops the dlopen loader, the per-platform artifact pins and `build-sqlcipher.sh` (BRA-169). PR1c makes the C ABI and probe refuse a non-empty `library` path (exit 64) and drops it from the signed harnesses (BRA-170). The self-check now names a failed key or provider read with a `selfcheck_*` code, and a failed provider-version read blocks the build where it used to stay ELIGIBLE (BRA-194, #139). SQLite/SQLCipher now initialize once before the first open, so threads opening together in a fresh process no longer fail the self-check with `selfcheck_key_status_1`; a failed init fails closed as `sqlite_initialize_N` (BRA-201).
- SPACE `ui/space/` primitives and static demos: Row, Section label, Icon button, Text field, Panel, Together panel, Session detail. BRA-152–155, BRA-157, BRA-159, BRA-161, BRA-162 (#99, #101, #103, #105, #112, #113, #115, #116).
- Journal writer lock released on failed open and drop (BRA-150, #118). SQLCipher test build and `journal_contract` fixes (BRA-147, BRA-158, BRA-164; #108, #109, #119).
- Hygiene and docs sweep: src helper collapses (BRA-95, BRA-135–138), living-doc stamps (BRA-94, BRA-96, BRA-103, BRA-104, BRA-139–145, BRA-151, BRA-156, BRA-163), Linux `check.sh` prerequisites (BRA-165, BRA-167). PRs #88–#94, #96–#98, #100, #102, #104, #106, #107, #110, #111, #114, #117, #120, #122.
- Refusing a newer journal (`forget --dry-run` and open) still prints the upgrade line, and that read now goes through the snapshot view so it no longer leaves an empty `-wal` and a 32 KiB `-shm` beside the store (BRA-206, #152).

## 2026-09-30: M1.1–M1.3 on main

- Two-layer changelog (this file plus [M1 notes](docs/changelog/m1.md)). BRA-34.
- M1.1 policy authority and synthetic capture runtime (BRA-41 A0/A1, BRA-43 B1/B2). Native capture gates remain blocked.
- Native adversarial boundaries: pause/revoke races and journal fail-closed (BRA-62). Later main landings: BRA-67, BRA-70–76, BRA-86, BRA-89.

## 2026-09-14: M1.0 scaffolding on main

Specification handoff, synthetic native probes, CI, and repo hygiene. Native session, visual, and encryption release gates remain blocked. No real-work recording.

- Native feasibility spikes. PR [#1](https://github.com/kristianernst/fatfish/pull/1), BRA-27 (CI path fix BRA-28). Squash `1c6d6fb`.
- CI maturity: rustfmt, clippy, test, cache, timing. PR [#2](https://github.com/kristianernst/fatfish/pull/2), BRA-29. Squash `49a9d4f`.
- Repo hygiene: license, contributing, CODEOWNERS, Dependabot, SECURITY stub. PR [#3](https://github.com/kristianernst/fatfish/pull/3), BRA-30. Squash `04dd6ba`.
