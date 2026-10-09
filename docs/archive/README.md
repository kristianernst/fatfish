# Specification reading copies

This directory is the frozen M1 handoff (specification HTML/MD/PDF and original checksums). Do not put living contracts, plans, reflections, or oracle packages here. Superseded archived filenames stay as historical pointers (`codex-workflow.md`); living rules are `AGENTS.md` and `.agents/skills/`.

Living trees stay outside this archive:

- `contracts/m12/`, `contracts/journal-handoff.md`, `contracts/policy-authority.md` — living contracts (frozen root `contracts/` and `examples/` originals are not current)
- `acceptance/`, `assets/` — acceptance notes and diagrams
- `docs/test-plans/`, `docs/changelog/`, `docs/ci/` — current plans and notes
- `docs/acceptance/` — native-session acceptance gate (living; not a release pass)
- `docs/reflections/` — agent tradeoff notes
- `docs/oracle/` — oracle context packages (not checksummed)

Markdown diagram links were adjusted to `../../assets/` after relocation. Product prose, defaults, modalities and permission requirements are unchanged.

`SHA256SUMS.txt` here lists the files in this directory. From `docs/archive`, `sha256sum -c SHA256SUMS.txt` checks them. The original handoff list, including paths that no longer live here, is commit `1c6d6fb`. From the repository root, run `shasum -a 256 -c SHA256SUMS.txt` against the current root manifest (`docs/archive/`, `assets/`, frozen `contracts/` and `examples/` originals; not live `README.md`, `acceptance/`, `decisions/`, or `m12/` copies). M1.0 implementation status is in [the runbook](../../spikes/M1.0/README.md).
