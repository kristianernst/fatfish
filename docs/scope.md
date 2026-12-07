# Scope

What fatfish ships today, how its threat model works, what is intentionally out of scope or next, and which platforms are supported.

## What fatfish does today

- **Encrypted local journal (Format 6):** One SQLCipher 4.19.0 database per machine, keyed by a 32-byte owner-only key created by `fatfish init`. fatfish never sends data over the network: network crates are banned in [`deny.toml`](../deny.toml), socket APIs are guarded at source level by [`scripts/no-network.sh`](../scripts/no-network.sh), Linux proofs verify zero outbound calls under `unshare -rn`, and optional ONNX Runtime embeddings enforce `ORT_DISABLE_TELEMETRY=1`.
- **Seven opt-in sources (all off by default until enabled with `fatfish source enable <source>`):**
  - **`notes`** (`note` feeder): explicit notes stored by you or an agent via `fatfish ingest --feeder note --text "..."` or in `fatfish.app`.
  - **`git`**: last 30 days of non-merge commits from specified repos (`fatfish feed-git <repo>`), deduplicated by commit SHA. Opt-in post-commit automation via `fatfish feed-git hook install [--chain] <repo>` or `fatfish feed-git hook install --global`.
  - **`shell`**: last 30 days of zsh/bash commands (`fatfish feed-shell`), skipping trivial commands (`ls`, `cd`, `pwd`) and secret-shaped lines.
  - **`transcripts`** (`transcript` feeder): last 30 days of user prompts typed to Claude Code (`~/.claude/projects` or `$CLAUDE_CONFIG_DIR/projects`) via `fatfish feed-transcripts`. Assistant replies, tool output, and subagent turns are excluded.
  - **`codex`**: last 30 days of user prompts typed to the Codex CLI (`~/.codex/sessions` or `$CODEX_HOME/sessions`, plain `.jsonl` rollouts) via `fatfish feed-codex`. Assistant, developer, tool, reasoning, injected context, and subagent rollouts are excluded.
  - **`cursor`**: last 30 days of user prompts typed to the Cursor CLI (`~/.cursor/projects` or `$CURSOR_CONFIG_DIR/projects`, `agent-transcripts` `.jsonl`) via `fatfish feed-cursor`. Assistant, tool, harness notifications, and `subagents/` are excluded.
  - **`window`**: explicit front-window capture up to 30 KB with per-app extraction rules and password suppression:
    - **macOS:** `⌃⌥⌘F` or the `fatfish.app` menu bar action; optional redacted visual snapshots (**Appshots**) when `fatfish source enable window --images` is enabled (4-layer exclusion & `#080808` secure-field redaction, 512 MiB ring cap).
    - **Linux:** `fatfish capture-window` via `fatfish-walker` on X11 and Wayland (see [docs/linux-capture.md](linux-capture.md)).
- **Guided `/onboard` task briefings:** `fatfish onboard` + the native macOS orb companion record a human-started walkthrough or short interview in an encrypted `hot.db`, segment scenes deterministically, compact keyframes, draft a structured **Task Brief v1** (`onboard:<slug>`), and commit atomically on explicit human confirmation (`⌘↩` or TTY confirm) before crypto-shredding raw hot session data.
- **Bounded work sessions:** `fatfish session start|stop|status` tracks explicit time-capped capture sessions (up to 2 hours, optional app allowlist).
- **Fast local recall:** `fatfish recent` (including `--moments`), `search` (BM25 + prefix matching), `show --id [--image]`, and `fatfish context` (token-budgeted markdown briefs for coding agents). Optional local dense retrieval via EmbeddingGemma 2 + ONNX Runtime (see [docs/embeddings.md](embeddings.md)).
- **Health & irreversible deletion:** `fatfish status` reports journal continuity, coverage gaps, and configured source states (`live`, `idle`, `failed`, `enabled`, `paused`, `off`); `fatfish forget` permanently deletes by `--id`, `--feeder`, or `--all --yes` (with `--dry-run` preview).
- **Native macOS 26 SwiftUI app (`fatfish.app`):** Zero-WebKit Dock + menu bar app with a 3-step first-run Liquid Glass setup (journal init, drag-and-drop Accessibility/Screen Recording permissions + native Microphone prompt, opt-in source switches), calm timeline + reading view, search, note entry, Appshot HUD, `/onboard` companion, and double-confirmed forget preview.
- **Agent plugins:** Ships Claude Code, Codex, and Agent Skills packages in [`plugins/fatfish`](../plugins/fatfish) covering both `fatfish` context recall and `/onboard` briefings.

## Key file and threat model

The journal is encrypted with SQLCipher using 32 random bytes stored in `agents.key` (`~/.config/fatfish/agents.key` by default, or under `$XDG_CONFIG_HOME/fatfish/agents.key` / `--home DIR`).

- **Atomic creation and recovery:** `fatfish init` creates the key directory `0700`, writes the key to a temp file created with `O_EXCL` and mode `0600`, `fsync`s it, and publishes it via `link(2)` so an existing key is never overwritten. Stale temp files from crashed runs (`.agents.key.<pid>.<nonce>`) are reaped only when owned by you, mode `0600`, ≤ 32 bytes, and the PID is dead. Concurrent `init` calls settle cleanly.
- **Strict permission checks:** Every command refuses a key file that is not a regular file, is a symlink, is not owned by you, is not 32 bytes, or has group/other permissions, and refuses a key directory accessible to group/others. Errors print the exact `chmod 600` / `chmod 700` fix; fatfish never `chmod`s keys silently.
- **Backups:** On macOS, `init` sets the Time Machine exclusion attribute on `agents.key` (best effort). On Linux, exclude `~/.config/fatfish/agents.key` in your backup tool (e.g., `restic`/`borg` `--exclude`). The encrypted journal is safe to back up and unreadable without the key; keep your own copy of the key (e.g., in a password manager) if you want backup recovery.

This protects your journal against other local users on a shared machine. It does **not** protect against:

- malware or any process running as your user account (which can read `agents.key`);
- root or system administrators;
- an unencrypted stolen or imaged disk.

Enable full-disk encryption (FileVault on macOS, LUKS on Linux). Also note that anything an agent reads via `fatfish context` or `onboard frame --export` is governed by that agent's provider and retention rules.

## What fatfish does not do yet

- **Automatic all-app background capture:** Window capture is currently explicit (`⌃⌥⌘F` on macOS, `fatfish capture-window` on Linux). Opt-in automatic active-window capture with an extensible adapter registry is designed as the next major milestone — see [docs/architecture.md](architecture.md#planned-opt-in-automatic-all-app-capture--extensible-adapters).
- **Automatic polling for shell/agent feeders:** Git commits can auto-feed via post-commit hooks (`feed-git hook install --global`), while `feed-shell`, `feed-transcripts`, `feed-codex`, and `feed-cursor` are run on demand.
- **Additional sources:** Fish shell history, Cursor IDE SQLite (`state.vscdb` / `store.db`), and browser/editor extensions are not shipped yet.
- **Linux GUI app:** Linux currently ships the CLI + `fatfish-walker` (`capture-window`), without a desktop timeline window.
- **Sync / sharing / MCP server:** fatfish is single-machine by design; agents connect through the CLI and skills rather than an MCP server.

## Platforms

- **macOS (Apple Silicon arm64):** Prebuilt releases include `fatfish` CLI and `fatfish.app` (macOS 26+, ad-hoc signed, no Apple Developer account required). Source builds require Rust 1.91.1+, Xcode Command Line Tools, plus Xcode and XcodeGen for `fatfish.app`.
- **Linux (x86_64):** Prebuilt releases include `fatfish` CLI and `fatfish-walker` (requires glibc 2.30+ — Debian 11, Ubuntu 20.04, and newer). Source builds require Rust 1.91.1+, `cc`, `make`, and `perl`.
- **Other OSes:** Windows is not supported.
