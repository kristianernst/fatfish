# fatfish

Implementation starts at [spikes/M1.0/](spikes/M1.0/) and [AGENTS.md](AGENTS.md).

**Revision 0.1 · September 11, 2026**

A proposed specification for a private, Rust-first, single-person work capturer. Text and optional images are first-class evidence. Memory interpretation, model inference, synchronization, company sharing, and autonomous action are outside this milestone.

**M1.0 implementation (2026-09-14):** this tree now also contains Rust synthetic probes and a thin, in-process native macOS harness. Start with [the M1.0 runbook](spikes/M1.0/README.md) and [findings](spikes/M1.0/findings.md). The ad-hoc signed bundle builds; SP-01/02/03 remain blocked for real-work capture. No product defaults or handoff contracts changed.

## Start here

Read **docs/archive/FatFish_M1_Capturer_Specification.html** for the self-contained, illustrated document with navigation. It opens locally without a server, JavaScript, external stylesheets, or external image/font downloads. Source-reference hyperlinks only navigate when clicked.

**docs/archive/FatFish_M1_Capturer_Specification.pdf** is the paginated reading copy with a linked contents page. **docs/archive/FatFish_M1_Capturer_Specification.md** is the editable canonical prose source; its diagram links point to the root `assets/` directory.

Begin implementation with Section 21's native feasibility spikes and Section 20's milestone sequence, not with unrestricted real-work recording. The earliest vertical slice uses synthetic inputs and default-deny policy.

## Package contents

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

The original handoff contains no implemented recorder. The added M1.0 native app is a **synthetic probe only**, with no browser extension, production encryption integration, or model. The supplied SQL and examples are implementation aids, not a substitute for the specification or a security review.

The schema examples and synthetic image have been checked; the SQL migration has been exercised structurally using ordinary in-memory SQLite. This does not establish SQLCipher encryption, real capture isolation, permission behavior, or application performance. The acceptance matrix links M1.0 blocked findings; all native release gates remain unpassed.

No Python runtime is proposed for the product. Document-generation and specification-checking tools are not product dependencies. No font files are included.

## Change discipline

When a default, modality, or permission rule changes, update the prose, contracts, examples and acceptance matrix together. Treat performance numbers as targets until a measured release report replaces them. Do not weaken an invariant merely to increase apparent capture coverage.

## Repo

- [Changelog](CHANGELOG.md)
- [Contributing](CONTRIBUTING.md)
- [Security](SECURITY.md)
- [License](LICENSE)
