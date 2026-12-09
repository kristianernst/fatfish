# fatfish

**Local, encrypted work memory for you and your coding agents.**

[![CI](https://github.com/kristianernst/fatfish/actions/workflows/ci.yml/badge.svg)](https://github.com/kristianernst/fatfish/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platforms](https://img.shields.io/badge/platforms-macOS%2026%20%7C%20Linux%20x86__64-555)
![Zero Network](https://img.shields.io/badge/network-zero--network-2e7d32)
![Encryption](https://img.shields.io/badge/storage-SQLCipher%204.19-333)

fatfish captures the work you explicitly choose to record on your machine, seals it in an encrypted local SQLCipher journal, and serves token-budgeted context back to your agents through a fast CLI and native macOS app. Nothing leaves your machine. Everything starts off until you enable a source.

![fatfish on macOS](docs/images/fatfish-app.png)

## 30-second quickstart

### 1. Install

Install a prebuilt release on **Apple Silicon macOS** or **Linux x86_64** (glibc 2.30+ — Debian 11 / Ubuntu 20.04 and newer) with no Rust toolchain or Apple Developer account required:

```sh
curl -fsSL https://github.com/kristianernst/fatfish/releases/latest/download/install-release.sh | sh
```

This verifies the release SHA-256 and installs `fatfish` to `~/.local/bin`, plus `fatfish.app` to `~/Applications` on macOS or `fatfish-walker` beside `fatfish` on Linux. Override with `FATFISH_VERSION`, `FATFISH_BIN_DIR`, or `FATFISH_APP_DIR`. Add `~/.local/bin` to your `PATH` if prompted.

> Prefer building from source? Run `sh scripts/install.sh` and `sh scripts/build-app.sh`.

### 2. Set up your encrypted journal

- **macOS (`fatfish.app`):** Open `~/Applications/fatfish.app` for the 3-step Liquid Glass setup:
  1. Click **Set up fatfish** to create your encrypted journal and `0600` key (never auto-created at launch).
  2. Grant permissions as needed — drag the **Drag app** chip straight into System Settings for Accessibility / Screen Recording, or click **Allow** for on-device Microphone in `/onboard`.
  3. Toggle only the sources you want on (all start off). Enabled file-backed sources (`Shell`, `Claude Code`, `Codex`, `Cursor`) sync automatically in the background while `fatfish.app` is open (on launch, every 2 minutes, on wake, and on `⌘R`), and `Git` offers a 1-click **Install global Git hook** control.

  Right-click the Dock icon → **Options → Keep in Dock** to pin it. Closing the window keeps the menu bar fish icon, background feeder sync, and global shortcuts running. Customize **Capture front window** (default: press **Left ⌥ + Right ⌥** simultaneously) and **Explain a task** (default: `⌃⌥⌘O`) anytime in **Settings → Shortcuts**.

- **Linux / CLI:**
  ```sh
  fatfish init
  ```
  Creates `~/.config/fatfish/agents.key` (mode `0600`) and `~/.local/share/fatfish/agents/` (override with `--home DIR`, `FATFISH_HOME`, or `XDG_*`).

### 3. Connect your coding agents

Install the plugin to give your agents both **context recall** (`fatfish context` + note taking) and **`/onboard` guided task briefings** (record a quick screen/voice walkthrough into a durable, encrypted Task Brief v1):

```sh
# Claude Code
claude plugin marketplace add kristianernst/fatfish
claude plugin install fatfish@fatfish

# Codex
codex plugin marketplace add kristianernst/fatfish
codex plugin add fatfish@fatfish

# Any other agent (Agent Skills)
npx skills add kristianernst/fatfish --skill fatfish
npx skills add kristianernst/fatfish --skill onboard
```

See [plugins/fatfish/skills/fatfish/SKILL.md](plugins/fatfish/skills/fatfish/SKILL.md) and [plugins/fatfish/skills/onboard/SKILL.md](plugins/fatfish/skills/onboard/SKILL.md). Agents never run `init` or toggle sources on their own.

## Sources

Every source is **default-deny** (`off` until enabled with `fatfish source enable <source>`). Pause keeps consent without recording (`fatfish source pause <source>`); disable revokes it.

| Source | Enable | Capture / feed | What is stored |
|---|---|---|---|
| **Notes** | `fatfish source enable notes` | `fatfish ingest --feeder note --ref <id> --locator <repo> --text "..."` (or in `fatfish.app`) | Decisions, dead ends, next steps, and committed `/onboard` Task Briefs |
| **Git** | `fatfish source enable git` | `fatfish feed-git <repo>...` or auto-feed via `fatfish feed-git hook install --global` | Last 30 days of non-merge commits, deduplicated by SHA (per-repo hooks support `--chain`) |
| **Shell** | `fatfish source enable shell` | `fatfish feed-shell` *(auto-synced in `fatfish.app`)* | Last 30 days of zsh/bash history, filtering trivial commands (`ls`, `cd`) and secret-shaped lines |
| **Claude Code** | `fatfish source enable transcripts` | `fatfish feed-transcripts` *(auto-synced in `fatfish.app`)* | User prompts typed in `~/.claude/projects` (replies, tool output, and subagents excluded) |
| **Codex CLI** | `fatfish source enable codex` | `fatfish feed-codex` *(auto-synced in `fatfish.app`)* | User prompts typed in `~/.codex/sessions` `.jsonl` rollouts (developer/tool/subagent turns excluded) |
| **Cursor CLI** | `fatfish source enable cursor` | `fatfish feed-cursor` *(auto-synced in `fatfish.app`)* | User prompts inside `<user_query>` in `~/.cursor/projects` transcripts (`subagents/` excluded) |
| **Window** | `fatfish source enable window` *(add `--images` / **Pictures** for redacted Appshots)* | **macOS:** **Left ⌥ + Right ⌥** *(customizable in Settings → Shortcuts)* or menu bar · **Linux:** `fatfish capture-window` (`--grab` on X11) | Front-window title, URL, and up to 30 KB of text with per-app rules, password suppression, and optional `ScreenCaptureKit` redacted snapshots (512 MiB ring cap) |

## Privacy & security

- **Encrypted at rest (SQLCipher 4.19.0):** All text, FTS indexes, vectors, and snapshots live in an AES-256 encrypted journal keyed by 32 random bytes in `~/.config/fatfish/agents.key` (`0600` in a `0700` folder, Time Machine excluded on macOS). fatfish refuses loose key permissions rather than modifying them silently.
- **Default-deny & fail-closed redaction:** Nothing is stored until you explicitly enable a source. Password fields (`AXSecureTextField`), excluded apps/private tabs, and secret-shaped payloads are redacted (`#080808`) or dropped whole before hitting SQLCipher. Global capture shortcuts never monitor keystrokes (`.flagsChanged` modifier chord or registered hotkey only), and decrypted image views in `<cache>/views/` and `/onboard` auto-expire after 15 minutes.
- **Verified zero-network engine & opt-in app updates:** Network crates are banned across the Rust dependency graph ([deny.toml](deny.toml)), TCP/UDP/IP sockets and network commands are banned in Rust sources ([scripts/no-network.sh](scripts/no-network.sh)), and Linux `unshare -rn` proofs verify zero outbound calls at runtime. `fatfish.app` also makes zero network calls on a fresh install: update checks against GitHub Releases (`github.com/kristianernst/fatfish/releases`, SHA-256 verified with archive inspection and atomic app swap) run only when you click **Check for updates** or opt in to automatic checks in Settings. Note: anything you hand an agent via `fatfish context` goes wherever that agent sends it.
- **Optional offline hybrid search:** Works out of the box with FTS5 BM25. For semantic + BM25 hybrid retrieval, install the SHA-256-pinned EmbeddingGemma 2 (`int8`, 256-dim) model (`scripts/fetch-model.sh`) and ONNX Runtime 1.31.0 (`scripts/vendor-ort.sh`) manually (`ORT_DISABLE_TELEMETRY=1` is enforced before load; a detached keyless `embed --worker` starts automatically on demand and exits when idle).

## CLI reference

Output is human-readable in a terminal and JSON when piped or given `--json` (`context` always prints markdown). Run `fatfish <command> --help` for full options.

```sh
# Recall & inspect
fatfish recent --since 1d [--has-image]     # newest items (--moments groups them)
fatfish search sqlite index --limit 5       # every term, prefix match, exit 1 on miss (--has-image)
fatfish context "auth token refresh"        # token-budgeted brief (--budget 800, --with-images)
fatfish context --since 1d                  # catch-up brief with no query terms
fatfish show --id <id> [--id <id>...] [--image]  # full text and optional 15m view copies (1-8 ids)

# Guided walkthroughs & health
fatfish onboard start --mode walkthrough    # start an encrypted /onboard session (⌃⌥⌘O on macOS)
fatfish status                              # journal continuity, coverage gaps, source states
fatfish version                             # release version, git SHA, cipher self-check

# Irreversible deletion (always preview with --dry-run first)
fatfish forget --feeder window --dry-run
fatfish forget --feeder window              # or --id <id>, or --all --yes
```

## Uninstall

Remove the binaries and macOS app bundle:

```sh
rm -f ~/.local/bin/fatfish ~/.local/bin/fatfish-walker
rm -rf ~/Applications/fatfish.app
```

Your key (`~/.config/fatfish/agents.key`) and journal (`~/.local/share/fatfish/agents/`) are preserved so upgrades never risk data loss. To wipe stored items first, run `fatfish forget --all --yes` before uninstalling, or delete those directories manually.

## Documentation

- [Changelog](CHANGELOG.md) · [Security](SECURITY.md) · [License (MIT)](LICENSE)
