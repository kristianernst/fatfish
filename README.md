# fatfish

Private, Rust-first, single-person work capturer. Text and optional images are first-class evidence. Memory interpretation, model inference, synchronization, company sharing, and autonomous action are outside this milestone.

**Software on main:** M1.1 policy, M1.2 encrypted journal, M1.3 native text through one-app live AX. Capture stays synthetic and default-deny. No real-work recording. The operator `live_ax` class, physical lifecycle, and personal-session authorization stay NOT_RUN.

**Frozen handoff:** revision 0.1, September 11, 2026. The package table below is that handoff, not the current tree.

## Start here

- [AGENTS.md](AGENTS.md) and `sh scripts/check.sh`
- M1.1 policy: [contracts/policy-authority.md](contracts/policy-authority.md)
- M1.2 journal: [contracts/m12/README.md](contracts/m12/README.md), [storage plan](docs/test-plans/m1.2-storage.md)
- M1.3 classes: [docs/acceptance/README.md](docs/acceptance/README.md)
- Notes: [docs/changelog/m1.md](docs/changelog/m1.md)
- M1.0 probes: [spikes/M1.0/](spikes/M1.0/)

## Frozen handoff

Read **docs/archive/FatFish_M1_Capturer_Specification.html** for the self-contained, illustrated document with navigation. It opens locally without a server, JavaScript, external stylesheets, or external image/font downloads. Source-reference hyperlinks only navigate when clicked.

**docs/archive/FatFish_M1_Capturer_Specification.pdf** is the paginated reading copy with a linked contents page. **docs/archive/FatFish_M1_Capturer_Specification.md** is the editable canonical prose source; its diagram links point to the root `assets/` directory.

## Frozen handoff package

| Path | Purpose |
|---|---|
| `docs/archive/FatFish_M1_Capturer_Specification.md` | Canonical developer specification: requirements, interfaces, threat model, defaults, acceptance gates and primary sources. |
| `docs/archive/FatFish_M1_Capturer_Specification.html` | Self-contained, offline reading copy with navigation and embedded diagrams. |
| `docs/archive/FatFish_M1_Capturer_Specification.pdf` | Paginated reading copy. |
| `assets/` | Five editable SVG diagrams, PNG copies and a Mermaid architecture source. |
| `contracts/observation.schema.json` | Observation envelope, source identity and text/image representations. |
| `contracts/text-payload.schema.json` | Ordered approved text blocks and visibility metadata. |
| `contracts/gap.schema.json` | Content-free coverage-gap record. |
| `contracts/001_journal.sql` | Illustrative SQL schema for a connection already keyed and verified as SQLCipher. |
| `contracts/README.md` | Contract status, semantic checks that JSON Schema cannot enforce, storage caveats. |
| `examples/` | Synthetic text, image and paired observation records, a matching synthetic PNG, a gap and default-off TOML policy. |
| `acceptance/test-matrix.csv` | 33 security, fidelity, reliability, performance, usability and native-feasibility checks. |
| `acceptance/spec-validation-report.md` | Checks actually performed on this handoff and explicit limitations. |
| `acceptance/release-report-template.md` | Template for native implementation evidence and release sign-off. |
| `decisions/README.md` | Initial architecture decisions and change-control guidance. |

## Status and boundaries

M1.1–M1.3 software is on main: policy authority, an encrypted journal, and bound live-AX software for `com.apple.TextEdit`. The operator `live_ax` class stays NOT_RUN. Physical lifecycle and personal-session authorization are not implemented. The frozen handoff package is a specification, not a release. There is no browser extension or model.

The schema examples and synthetic image have been checked. Linux portable encryption checks ENC-01–04 pass. That does not establish signed-host Keychain lifecycle, permission behavior, or application performance. Native release gates remain unpassed.

No Python runtime is proposed for the product. Document-generation and specification-checking tools are not product dependencies. No font files are included.

## Change discipline

When a default, modality, or permission rule changes, update the prose, contracts, examples and acceptance matrix together. Treat performance numbers as targets until a measured release report replaces them. Do not weaken an invariant merely to increase apparent capture coverage.

## Repo

- [Changelog](CHANGELOG.md)
- [Contributing](CONTRIBUTING.md)
- [Security](SECURITY.md)
- [License](LICENSE)
