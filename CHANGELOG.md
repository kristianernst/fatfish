# Changelog

High-level notes. This file moves when a meaningful chunk lands (milestone, merge cluster, or release). Day-to-day M1 work is in [docs/changelog/m1.md](docs/changelog/m1.md).

No generator. Only record what shipped.

## Unreleased

- Linux fake lane JSON extractor reads libtest same-line prefixes (BRA-89).
- Linux fake lane: CA-iterable FakeAdapter owner path (`scripts/linux-fake-lane.sh`, BRA-86).
- Native adversarial boundaries: pause/revoke races and journal fail-closed (BRA-62).
- Two-layer changelog (this file plus [M1 notes](docs/changelog/m1.md)). BRA-34.
- M1.1 policy authority and synthetic capture runtime on main (BRA-41 A0/A1, BRA-43 B1/B2). Native capture gates remain blocked.

## 2026-09-14: M1.0 scaffolding on main

Specification handoff, synthetic native probes, CI, and repo hygiene. Native session, visual, and encryption release gates remain blocked. No real-work recording.

- Native feasibility spikes. PR [#1](https://github.com/kristianernst/fatfish/pull/1), BRA-27 (CI path fix BRA-28). Squash `1c6d6fb`.
- CI maturity: rustfmt, clippy, test, cache, timing. PR [#2](https://github.com/kristianernst/fatfish/pull/2), BRA-29. Squash `49a9d4f`.
- Repo hygiene: license, contributing, CODEOWNERS, Dependabot, SECURITY stub. PR [#3](https://github.com/kristianernst/fatfish/pull/3), BRA-30. Squash `04dd6ba`.
