# fatfish

**Local, encrypted work memory for you and your coding agents.**

[![CI](https://github.com/kristianernst/fatfish/actions/workflows/ci.yml/badge.svg)](https://github.com/kristianernst/fatfish/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platforms](https://img.shields.io/badge/platforms-macOS%2026%20%7C%20Linux%20x86__64-555)
![Zero Network](https://img.shields.io/badge/network-zero--network-2e7d32)
![Encryption](https://img.shields.io/badge/storage-SQLCipher%204.19-333)

fatfish captures the work you explicitly choose to record on your machine, seals it in an encrypted local SQLCipher journal, and serves token-budgeted context back to your agents through a fast CLI and native macOS app. Nothing leaves your machine. On Mac, review the capture switch in setup and choose **Start capturing** when you're ready.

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
  1. Click **Create journal** to create your encrypted journal and `0600` key (never auto-created at launch).
  2. Grant permissions as needed — drag the **Drag app** chip straight into System Settings for Accessibility / Screen Recording, or click **Allow** for on-device Microphone in `/onboard`.
  3. **Capture** is selected by default. Choose **Start capturing** to enable active window text and screenshots, shell history, supported agent conversations, Git and notes. Switch it off before finishing to keep collection off. You can change this later in the toolbar or **Settings → Sources**.

  The app checks macOS permissions before reading windows or taking screenshots. Installing a Git hook, choosing folders and using the microphone are separate actions. File sources sync while the app is open, on launch, every two minutes, on wake and on `⌘R`.

  Upgrading keeps existing settings. If only some sources are enabled, **Enable all** applies the new choice. Turning capture on for all apps replaces old app exclusions. Built-in exclusions for sensitive apps and private browsing still apply. Turning it off stops sync and window capture without deleting existing entries.

  Click the fish in the menu bar or right-click its Dock icon to switch capture on or off, pause or resume automatic window capture, capture the front window, explain a task or open Capture settings. A 30-minute window pause leaves file sync running. Use **Options → Keep in Dock** to pin the app. Closing the window keeps the menu bar fish icon, background feeder sync, and global shortcuts running. Customize **Capture front window** (default: press **Left ⌥ + Right ⌥** simultaneously) and **Explain a task** (default: `⌃⌥⌘O`) anytime in **Settings → Shortcuts**.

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

### Show an agent how a task works

Start `/onboard` from your agent or choose **Explain a task** in the Mac app (⌃⌥⌘O). Both open a local draft with recording off. Type an answer and choose **Review answers** for a text-only interview. To demonstrate, share one window or choose apps in the system picker. Narration is optional.

Use the floating blue orb to add a note, pause, or choose **Done**. A soft blue glow marks active capture and fades during privacy holds. If you lock your Mac, switch users or put the display to sleep, choose **Resume** when you're ready to continue. If macOS ends the share, Fatfish opens the review instead.

Step through the before and after pictures, inspect the click location, and compare what changed with what you said. Choose **Clarify this step** to explain why it matters or what should happen. A question can point to a specific picture. Notes written in the orb stay separate from interview answers. Removing a picture keeps your words. You can edit or leave out an answer separately.

Choose **Copy link** in the window or right-click the floating orb and choose **Copy Link**. A local agent can ask questions while you work. Once you stop, it can read `fatfish onboard review "fatfish://onboard/<slug>/<uuid>" --json` or MCP `get_item(link=...)`. The first read returns text. An agent can request a particular retained picture with `get_item(link=..., frame_seq=2, with_image=true)` for a reference like `[f-0002]`. Reopen a stopped link on this Mac to review it with capture off.

**Save brief…** prepares a command for Terminal. Check the brief and the number of pictures before confirming. Fatfish saves the approved brief, selected pictures with their screen text, and references to those pictures. The raw transcript and draft scene notes stay out of the journal. If the brief changes, review it again. Draft links expire when the temporary recording is removed. If that happens while the window is open, you can still copy your local text.

See [plugins/fatfish/skills/fatfish/SKILL.md](plugins/fatfish/skills/fatfish/SKILL.md) and [plugins/fatfish/skills/onboard/SKILL.md](plugins/fatfish/skills/onboard/SKILL.md). Agents never run `init` or toggle sources on their own.

## Sources

A new CLI journal has capture off. Use `fatfish source enable all` for all text sources and supported agent readers. Add `--images` to include window pictures. `fatfish source disable all` stops all sources and revokes image and adapter consent in one transaction. These commands do not start a window monitor. You can still manage sources separately from the CLI.

For window capture, Fatfish reads the active window’s accessibility tree. For example, it keeps the newest turns in Slack and ChatGPT, the active document in Joplin and the open file in Code Insiders. In supported web apps, it keeps the title and URL while skipping navigation. Other apps use the text they expose. This does not read browser history or import private app databases.

| Source | Enable | Capture / feed | What is stored |
|---|---|---|---|
| **Notes** | `fatfish source enable notes` | `fatfish ingest --feeder note --text "..." [--image <file.png>]`, watched folders via `fatfish feed-markdown <dir> --watch`, or Quick Note in `fatfish.app` (text, pasted/dropped EXIF-stripped images, and opt-in on-device voice dictation) | Decisions, dead ends, next steps, Markdown sections with revision tracking, 30-day pinned image notes with on-device OCR, and committed `/onboard` Task Briefs |
| **Git** | `fatfish source enable git` | `fatfish feed-git <repo>...` or auto-feed via `fatfish feed-git hook install --global` | Last 30 days of non-merge commits, deduplicated by SHA (per-repo hooks support `--chain`) |
| **Shell** | `fatfish source enable shell` | `fatfish feed-shell` / `fatfish feed-sync` *(auto-synced in `fatfish.app`)* | Last 30 days of zsh/bash/fish history, filtering trivial commands (`ls`, `cd`) and secret-shaped lines |
| **Claude Code** | `fatfish source enable transcripts` | `fatfish feed-transcripts` / `fatfish feed-sync` *(auto-synced in `fatfish.app`)* | User prompts typed in `~/.claude/projects` (replies, tool output, and subagents excluded; optional opt-in Aider `.aider.input.history` adapter via `feed-sync --enable-adapter aider`) |
| **Codex CLI** | `fatfish source enable codex` | `fatfish feed-codex` / `fatfish feed-sync` *(auto-synced in `fatfish.app`)* | User prompts typed in `~/.codex/sessions` `.jsonl` rollouts (developer/tool/subagent turns excluded) |
| **Cursor CLI** | `fatfish source enable cursor` | `fatfish feed-cursor` / `fatfish feed-sync` *(auto-synced in `fatfish.app`)* | User prompts inside `<user_query>` in `~/.cursor/projects` transcripts (`subagents/` excluded) |
| **Window** | `fatfish source enable window` *(add `--images` for redacted Appshots)* | **macOS:** **Left ⌥ + Right ⌥** *(customizable in Settings → Shortcuts)* or menu bar · **Linux:** `fatfish capture-window` (`--grab` on X11) | Front-window title, URL, and up to 30 KB of text with per-app rules, password suppression, on-device Vision OCR (pixels dropped fail-closed if OCR fails or sees a secret), and optional `ScreenCaptureKit` redacted snapshots (512 MiB ring cap) |

### Optional file imports

The Mac capture switch includes all current agent readers. Extra readers share the Claude Code transcript source. Pausing transcripts from the CLI stops them together. Use `fatfish feed-sync --list-adapters --json` to see available and enabled IDs, and `--enable-adapter <id>` or `--disable-adapter <id>` to change one.

| Adapter IDs | Local files read |
|---|---|
| `cline`, `roo`, `kilo` | Each extension’s own task `ui_messages.json` where present in VS Code, Code OSS, VSCodium, Cursor, Windsurf, Kiro, Positron, Antigravity, Trae, Void and compatible preview builds |
| `copilot` | Workspace `chatSessions/*.json` in those editors. This includes other participants in VS Code Chat. JSONL edit logs are unsupported. |
| `amp`, `continue` | Amp `threads/T-*.json` and Continue `sessions/*.json` |
| `pi`, `droid`, `goose` | Pi and Factory session JSONL files and legacy Goose JSONL logs. SQLite sessions are unsupported. |

These adapters keep user text and plain-text replies. JSON documents are limited to 8 MiB, JSONL records to 8 MiB each. For undated JSON turns, sync uses the session creation time or file modification time.

For PowerShell (`*_history.txt`), Nushell (`history.txt`), tcsh (`.history`) and ash (`.ash_history`), pass the file to `fatfish feed-shell <file>`. These paths are not added to automatic discovery. In **Settings → Sources**, **Find Markdown folders in Documents** checks for folders named Bear, Craft, iA Writer, Logseq, Notion and Zettlr. Only **Watch** starts syncing Markdown files. Native app databases are never imported by this action.

## Privacy & security

- **Encrypted at rest (SQLCipher 4.19.0):** All text, FTS indexes, vectors, visual `tiled_dhash` fingerprints, and snapshots live in an AES-256 encrypted journal keyed by 32 random bytes in `~/.config/fatfish/agents.key` (`0600` in a `0700` folder, Time Machine excluded on macOS). fatfish refuses loose key permissions rather than modifying them silently.
- **Default-deny, on-device OCR/voice & fail-closed redaction:** Nothing is stored until you explicitly enable a source. Password fields (`AXSecureTextField`), excluded apps/private tabs, and secret-shaped payloads (in accessibility text or on-device Vision OCR) are redacted (`#080808`) or dropped whole before hitting SQLCipher; Quick Note voice dictation is **off by default**, runs strictly on-device, and never writes audio to disk. Global capture shortcuts never monitor keystrokes (`.flagsChanged` modifier chord or registered hotkey only), forgotten feeder items record keyed tombstones so background sync does not re-import them, and decrypted image views in `<cache>/views/` and `/onboard` auto-expire after 15 minutes.
- **Verified zero-network engine & opt-in app updates:** Network crates are banned across the Rust dependency graph ([deny.toml](deny.toml)), TCP/UDP/IP sockets and network commands are banned in Rust sources ([scripts/no-network.sh](scripts/no-network.sh)), and Linux `unshare -rn` proofs verify zero outbound calls at runtime. `fatfish.app` also makes zero network calls on a fresh install: update checks against GitHub Releases (`github.com/kristianernst/fatfish/releases`, SHA-256 verified with archive inspection and atomic app swap) run only when you click **Check for updates** or opt in to automatic checks in Settings. Note: anything you hand an agent via `fatfish context` goes wherever that agent sends it.
- **Optional offline hybrid search:** Works out of the box with FTS5 BM25. For semantic + BM25 hybrid retrieval, install the SHA-256-pinned EmbeddingGemma 2 (`int8`, 256-dim) model (`scripts/fetch-model.sh`) and ONNX Runtime 1.31.0 (`scripts/vendor-ort.sh`) manually (`ORT_DISABLE_TELEMETRY=1` is enforced before load; a detached keyless `embed --worker` starts automatically on demand and exits when idle).

## CLI reference

Output is human-readable in a terminal and JSON when piped or given `--json` (`context` always prints markdown). Run `fatfish <command> --help` for full options.

```sh
# Recall & inspect
fatfish recent --since 1d [--has-image]          # newest items (--moments groups them)
fatfish search sqlite index --limit 5            # every term, prefix match, exit 1 on miss (--has-image)
fatfish context "auth token refresh"             # token-budgeted brief (--budget 800, --with-images)
fatfish context --since 1d                       # catch-up brief with no query terms
fatfish show --id <id> [--id <id>...] [--image]  # full text and optional 15m view copies (1-8 ids)
fatfish similar --id <id> [--limit 8]            # visually similar screens from the last 30 days

# Capture, notes & feeder sync
fatfish ingest --feeder note --text "..." [--image <file.png>]  # store a note or EXIF-stripped image note
fatfish feed-sync [--budget-ms 250]              # streaming incremental sync of enabled file feeders
fatfish feed-markdown <dir> --watch              # ingest and watch a folder of Markdown notes (--list/--unwatch)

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
