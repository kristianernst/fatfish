# Architecture decisions

- [ADR-M1.0-probe-boundary.md](ADR-M1.0-probe-boundary.md) — M1.0 synthetic probe vs product adapters. Status: pin and journal exist; native release gates stay blocked.

ADR-001 through ADR-010 are in section 23 of the main specification. Treat them as the proposed baseline, not immutable commitments. Change an ADR with: the problem; alternatives; selected design; privacy/fidelity/resource consequences; migration plan; affected invariants/tests; and the decision date.

No ADR may silently redefine a release requirement or mark an unrun native gate as passed. In particular, adding a model, a remote service, an external agent interface, a storage sidecar, a new capture modality, or organizational sharing requires an explicit threat and deletion-path review.
