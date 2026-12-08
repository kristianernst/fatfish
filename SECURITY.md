# Security

fatfish captures work context locally on your machine. Treat journal data and key files as sensitive.

## Reporting a vulnerability

Do not open public GitHub issues for security vulnerabilities.

Instead, report vulnerabilities privately through GitHub Security Advisories:

https://github.com/kristianernst/fatfish/security/advisories/new

Include reproduction steps, affected versions or commits, and impact. Reports receive an initial response as quickly as possible so a fix can be coordinated before public disclosure.

## Security guarantees and threat model

- **Local-only core:** the `fatfish` and `fatfish-walker` binaries never transmit data over the network. Network crates are banned in [deny.toml](deny.toml), socket APIs and network commands are banned in Rust sources by [scripts/no-network.sh](scripts/no-network.sh), and Linux runtime proofs verify zero outbound calls under `unshare -rn`. In `fatfish.app`, automatic update checks are **off by default**; when triggered manually or opted in, only `ReleaseUpdater.swift` contacts pinned `github.com/kristianernst/fatfish/releases` URLs over HTTPS with streaming downloads, SHA-256 verification, pre-extraction `tar` + recursive `lstat` inspection, atomic app swap, and zero access to journal or key data.
- **Encrypted at rest & short-lived views:** the journal uses SQLCipher 4.19.0 keyed by an owner-only (`0600`) key file in a `0700` directory. Exported `/onboard` image views auto-expire after 15 minutes across CLI commands, `forget --id <brief>` unlinks child image views, and `SecureImageLoader` confines view paths to the canonical views directory before unlinking.
- **Default-deny & zero global keystroke monitoring:** every capture source starts off and refuses ingest until explicitly enabled. Global macOS capture shortcuts use modifier-only `.flagsChanged` detection (Left ⌥ + Right ⌥ default) or Carbon `RegisterEventHotKey` chords — never global keydown monitors.

This protects the journal against other local users on a shared machine; it does not protect against malware running as your user, root access, or an unencrypted stolen disk (enable FileVault / LUKS).
