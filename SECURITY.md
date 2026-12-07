# Security

fatfish captures work context locally on your machine. Treat journal data and key files as sensitive.

## Reporting a vulnerability

Do not open public GitHub issues for security vulnerabilities.

Instead, report vulnerabilities privately through GitHub Security Advisories:

https://github.com/kristianernst/fatfish/security/advisories/new

Include reproduction steps, affected versions or commits, and impact. Reports receive an initial response as quickly as possible so a fix can be coordinated before public disclosure.

## Security guarantees and threat model

- **Local-only:** fatfish never transmits data over the network. Network crates are banned in [deny.toml](deny.toml), socket APIs and network commands are banned in Rust sources by [scripts/no-network.sh](scripts/no-network.sh), and Linux runtime proofs verify zero outbound calls under `unshare -rn`.
- **Encrypted at rest:** the journal uses SQLCipher 4.19.0 keyed by an owner-only (`0600`) key file in a `0700` directory.
- **Default-deny:** every capture source starts off and refuses ingest until explicitly enabled.

For the full key-file guarantees, backup notes, and explicit non-goals (malware running as your user, root access, unencrypted disks), see [Key file and threat model](docs/scope.md#key-file-and-threat-model).
