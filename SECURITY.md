# Security

fatfish captures work context locally on your machine. Treat journal data and key files as sensitive.

## Reporting a vulnerability

Do not open public GitHub issues for security vulnerabilities.

Instead, report vulnerabilities privately through GitHub Security Advisories:

https://github.com/kristianernst/fatfish/security/advisories/new

Include reproduction steps, affected versions or commits, and impact. Reports receive an initial response as quickly as possible so a fix can be coordinated before public disclosure.

## Security guarantees and threat model

- **Local-only core:** the `fatfish` and `fatfish-walker` binaries never transmit data over the network. Network crates are banned in [deny.toml](deny.toml), socket APIs and network commands are banned in Rust sources by [scripts/no-network.sh](scripts/no-network.sh), and Linux runtime proofs verify zero outbound calls under `unshare -rn`. In `fatfish.app`, automatic update checks are **off by default**; when triggered manually or opted in, only `ReleaseUpdater.swift` contacts pinned `github.com/kristianernst/fatfish/releases` URLs over HTTPS with streaming downloads, SHA-256 verification, pre-extraction `tar` + recursive `lstat` inspection, atomic app swap, and zero access to journal or key data.
- **Encrypted at rest & short-lived views:** the journal uses SQLCipher 4.19.0 keyed by an owner-only (`0600`) key file in a `0700` directory. Materialized image views in `<cache>/views/` (CLI/agent `<id>.<ext>` and per-request ephemeral app views `<id>-rpc-<pid>-<nonce>.<ext>`) and exported `/onboard` frames hold plaintext PNG/WebP bytes until unlinked by `fatfish.app`, `forget`, or the 15-minute TTL sweep (`VIEW_TTL_SECS = 900`, which runs on the next CLI command or RPC traffic). `SecureImageLoader` confines view paths to the canonical views directory before unlinking.
- **On-device OCR trust model & fail-closed rules:**
  - `fatfish capture --image` requires `status == "ok"` OCR from the caller (`fatfish.app`, which runs Apple Vision rev 3 on the exact white-flattened `#080808`-masked `RedactedBitmap`); if OCR is missing, timed out, or failed, pixels are dropped to text-only (`image_dropped: "ocr_required"`). The Rust CLI trusts OCR lines supplied by the local caller on stdin.
  - `fatfish ingest --feeder note --image` strips EXIF/GPS/IPTC/ICC metadata, flattens alpha onto white, and runs the local `fatfish.app --ocr-stdin` provider (overrideable via `FATFISH_OCR_PROVIDER`, subject to `lstat`, owner/root, and non-writable permission checks). If no valid provider is available or OCR fails, the image note is refused fail-closed (`ocr_unavailable` / `ocr_required`).
  - Opening a `fatfish://onboard/<slug>/<uuid>` link only selects a waiting draft. Share or Mic requests a recorder. Without an existing bounded session, the macOS recorder requires a separate system dialog with Cancel as the default. Approval applies to that pipe for up to 30 minutes and creates no reusable permission. A paused or app-restricted terminal session keeps its restrictions. The orb stops this walkthrough, as does `fatfish onboard stop`. The CLI’s ordinary `session start`, journal confirmation and discard still require an interactive human terminal.
  - Stopped draft links let local agents review retained interactions, screen text, speech and interview turns through the CLI or MCP. The link carries no decryption key. Content read by an agent may remain in its own transcript after local deletion.
  - `/onboard` runs rate-limited (`<= 1 / 1.5 s`) on-device Vision OCR on keyframes: attempted keyframes fail closed if redaction, PNG encoding, or OCR fails/times out, and any OCR secret hit triggers a taint-window purge across neighboring frames and the pre-click ring. Intermediate non-keyframes and rate-limited frames between OCR ticks are not individually OCR'd.
- **Heuristic secret filtering (known limits):** pre- and post-filter secret scans screen accessibility text, OCR lines, 2–4 line wrapped sliding windows, and split auth headers, but remain heuristic (for example, tokens split with spaces inside a prefix like `sk-ant- api03-...`, em-dash substitutions, or a PEM body whose header is off-screen can evade regex matching). Never rely on the filter as a substitute for excluding sensitive windows or refraining from capturing secrets.
- **Metadata caches, tombstones, hashes & app preferences:**
  - `feed-stat.v1` stores 56-byte HMAC-authenticated entries in `<cache>` keyed by a subkey derived from `agents.key` (zero plaintext paths, filenames, or timestamps on disk).
  - `forget` writes keyed HMAC tombstones in encrypted `schema_meta` (30-day for timed feeders; permanent for untimed `note`/`shell` and normalized Markdown bodies so forgotten items do not re-import on background sync or file renames). `forget --all` deletes all observations, payloads, FTS, and vectors, while preserving keyed tombstones in `schema_meta` so active background sync does not immediately re-ingest the same files.
  - 128-byte visual `tiled_dhash` fingerprints live in encrypted `appshot_meta` for the 30-day text retention window (up to 23 days past 7-day image eviction) so `fatfish similar` can match historical screens without retaining pixels.
  - Quick Note voice dictation is gated by a local `UserDefaults` preference (`org.fatfish.voiceNotesEnabled`, strictly **off by default**), runs on-device via `SFSpeechRecognizer`, and never writes audio to disk or the journal.
- **Default-deny & zero global keystroke monitoring:** every capture source starts off and refuses ingest until explicitly enabled. Global macOS capture shortcuts use modifier-only `.flagsChanged` detection (Left ⌥ + Right ⌥ default) or Carbon `RegisterEventHotKey` chords — never global keydown monitors.

This protects the journal against other local users on a shared machine; it does not protect against malware running as your user, root access, or an unencrypted stolen disk (enable FileVault / LUKS).
