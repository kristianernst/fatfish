# fatfish

**Local, encrypted work memory for you and your coding agents.**

[![CI](https://github.com/kristianernst/fatfish/actions/workflows/ci.yml/badge.svg)](https://github.com/kristianernst/fatfish/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platforms](https://img.shields.io/badge/platforms-macOS%2026%20%7C%20Linux%20x86__64-555)
![Offline engine](https://img.shields.io/badge/engine-offline-2e7d32)
![Encryption](https://img.shields.io/badge/storage-SQLCipher%204.19-333)

fatfish captures work you choose to record, stores it in an encrypted local SQLCipher journal, and gives agents the context they need through a fast CLI and native macOS app. Capture, search and interviews work offline. On Mac, review the capture switch in setup and choose **Start capturing** when you're ready. You control what you share with an agent or the optional ChatGPT interviewer.

![fatfish on macOS](docs/images/fatfish-app.png)

## 30-second quickstart

### 1. Install

Install a prebuilt release on **Apple Silicon macOS** or **Linux x86_64** (glibc 2.30+ — Debian 11 / Ubuntu 20.04 and newer) with no Rust toolchain or Apple Developer account required:

```sh
curl -fsSL https://github.com/kristianernst/fatfish/releases/latest/download/install-release.sh | sh
```

This verifies the release SHA-256 and installs `fatfish` to `~/.local/bin`, plus `fatfish.app` to `~/Applications` on macOS or `fatfish-walker` beside `fatfish` on Linux. Override with `FATFISH_VERSION`, `FATFISH_BIN_DIR`, or `FATFISH_APP_DIR`. Add `~/.local/bin` to your `PATH` if prompted.

> Prefer building from source? Run `sh scripts/install.sh` and `sh scripts/build-app.sh`.

The steps below describe the **0.4.0 alpha**. The default installer and Mac update checks follow stable releases. To try the [alpha](https://github.com/kristianernst/fatfish/releases/tag/v0.4.0-alpha.1), select it explicitly. This replaces the installed Fatfish binaries.

```sh
curl -fsSL https://github.com/kristianernst/fatfish/releases/download/v0.4.0-alpha.1/install-release.sh | FATFISH_VERSION=v0.4.0-alpha.1 sh
```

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

Fatfish looks for related work across recent apps, even when your timeline is filtered. If it finds a likely task, choose **Review work** to inspect the excerpts. Only the ones you add become notes in your brief. Choose **Something else** to see another suggestion or start from scratch.

Use the floating blue orb to add a note, pause, or choose **Done**. A soft blue glow marks active capture and fades during privacy holds. If you lock your Mac, switch users or put the display to sleep, choose **Resume** when you're ready to continue. If macOS ends the share, Fatfish opens the review instead. The orb can ask what you expected after a repeated click. During review, local questions can point to an error message, a changed control or a picture you pinned.

Step through the before and after pictures, inspect the click location, and compare what changed with what you said. Choose **Clarify this step** to explain why it matters or what should happen. A question can point to a specific picture. Notes written in the orb stay separate from interview answers. Removing a picture keeps your words. You can edit or leave out an answer separately.

Choose **Copy link** in the window or right-click the floating orb and choose **Copy Link**. A local agent can ask questions while you work. Once you stop, it can read `fatfish onboard review "fatfish://onboard/<slug>/<uuid>" --json` or MCP `get_item(link=...)`. The first read returns text. An agent can request a particular retained picture with `get_item(link=..., frame_seq=2, with_image=true)` for a reference like `[f-0002]`. Reopen a stopped link on this Mac to review it with capture off.

**Save brief…** opens a Mac confirmation dialog. Check the text and picture count. Fatfish saves the approved brief, selected pictures with their screen text, scene references and links to related work. The raw transcript and draft scene notes stay out of the journal. Terminal users can still confirm interactively.

After saving, **the same link** opens the approved task on this Mac, including after the temporary recording is removed. Find it under **Saved tasks…** in the Fatfish menu. Give a new agent the link to resume with a short, text-only summary. The brief lasts up to 30 days and pictures up to 7 days. Deleting a brief removes access through its link.

```sh
fatfish onboard saved
fatfish onboard resume "fatfish://onboard/<slug>/<uuid>"
fatfish onboard review "fatfish://onboard/<slug>/<uuid>" --json
```

MCP `get_item(link=...)` returns the same short summary for a saved task. Pass `full=true` to read the full text or request one retained picture by its frame number.

### Optional ChatGPT questions on Mac

Choose **Ask ChatGPT** in the interview or the orb's menu, then **Continue with ChatGPT**. Sign-in pauses an active walkthrough. [Eligible ChatGPT plans](https://developers.openai.com/siwc/token-sharing-open-source) can power a follow-up question without an API key. Usage counts against the selected account's allowance or credits.

Review and edit the text first. You can include one picture from the selected step. Inspect the entire picture before sending it. Only **Send text** or **Send text and picture** submits that material to OpenAI. Fatfish never streams your screen or microphone to ChatGPT. Switch accounts or sign out in the same sheet or under **Settings → Sources → ChatGPT → Manage**. See [account storage and privacy](SECURITY.md).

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
- **Verified offline engine and opt-in connections.** Network crates are banned across the Rust dependency graph ([deny.toml](deny.toml)), Rust sources are checked by [scripts/no-network.sh](scripts/no-network.sh), and Linux `unshare -rn` tests verify zero outbound calls at runtime. The Mac app only checks GitHub Releases manually or when you opt in to automatic updates. A separate helper handles optional ChatGPT sign-in, model selection and approved questions. Anything you hand an agent via `fatfish context` can go wherever that agent sends it.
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

If you connected ChatGPT, sign out under **Settings → Sources → ChatGPT → Manage** before removing the app. This removes the local tokens and requests revocation. Fatfish keeps the registration for future sign-ins. See [account storage and privacy](SECURITY.md) for its location.

Remove the binaries and macOS app bundle:

```sh
rm -f ~/.local/bin/fatfish ~/.local/bin/fatfish-walker
rm -rf ~/Applications/fatfish.app
```

Your key (`~/.config/fatfish/agents.key`) and journal (`~/.local/share/fatfish/agents/`) are preserved so upgrades never risk data loss. To wipe stored items first, run `fatfish forget --all --yes` before uninstalling, or delete those directories manually.

## Documentation

- [Changelog](CHANGELOG.md) · [Security](SECURITY.md) · [License (MIT)](LICENSE)

### Measuring interview performance

On a Mac with Xcode and XcodeGen, run the [synthetic benchmark](scripts/bench-onboard.sh) from the repository root.

```sh
cargo build --locked --release --bin fatfish
FATFISH_CODESIGN_IDENTITY=- sh scripts/build-app.sh
sh scripts/bench-onboard.sh --samples 30 --cli-samples 10 --idle-ms 3500
```

The app runs offscreen with synthetic data. The CLI and MCP tests use a temporary journal. The report separates app layout, time to a ready interview, idle CPU, physical memory footprint, and saved task retrieval. Device capture, live speech and ChatGPT requests are outside these measurements. Pass `--skip-app` for the engine alone.
