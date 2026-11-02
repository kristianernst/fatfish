# Scope

What fatfish does on main today, what it doesn't do yet, and where it runs.

## What fatfish does now

- Keeps one journal per machine, encrypted with a key that `fatfish init` creates. Your journal stays on this machine, encrypted with your key. fatfish itself never sends anything over the network.
- Stores five kinds of item, each only when you or an agent asks:
  - Git commits: `fatfish source enable git`, then `fatfish feed-git <repo>` (or `sh <fatfish clone>/scripts/feed-git.sh` inside a repo) for the last 30 days. Run it again to add new ones. `fatfish feed-git hook install --global` feeds every repo on each commit, through git's global `core.hooksPath`. Ingest is refused until git is enabled.
  - Shell commands: `fatfish source enable shell`, then `fatfish feed-shell` for the last 30 days of zsh or bash history. Commands that may hold a secret are skipped, and so are ones like `ls` and `cd`.
  - Prompts typed to Claude Code: `fatfish source enable transcripts`, then `fatfish feed-transcripts` for the last 30 days of `~/.claude/projects`. Only the prompts are kept: not Claude's replies, tool output or subagent turns.
  - Notes: `fatfish source enable notes`, then `fatfish ingest --feeder note --text "..."`, from you or from an agent. Ingest is refused until that source is enabled.
  - Window captures (macOS): the fatfish menu bar app stores the front window's title and text, up to 30 KB, when you press Control-Option-Command-F or choose Capture front window. Browsers, terminals, editors, document, chat and agent apps, Mail, Finder and Figma each have their own rule for what is kept. Password fields are skipped.
  - Window captures (Linux): `fatfish source enable window`, then `fatfish capture-window` stores the window in front, on X11 or Wayland. It is off until then. `fatfish source pause window` pauses it and `fatfish source disable window` turns it off. Nothing is stored while it is off or paused. Browsers, terminals, editors, document, chat and mail apps get the same per-app rules as on macOS, found by their Flatpak or desktop-file id or X11 class; file managers read like a page. A terminal stores its title only. On Wayland the window in front is the one AT-SPI marks active; if it has no accessibility tree, nothing is stored, and `--grab` is X11 only, so bind `capture-window` to a desktop shortcut. Run from a shortcut (stdout not a terminal), it also posts a desktop notification saying whether it captured; the window title is not in it. The walker is a separate program and does not turn accessibility on.
- Serves it back: `fatfish recent`, `search`, `show --id` and `context`. Search ranks by bm25, and a term matches words that start with it. `fatfish context` prints a short markdown brief for an agent. What you hand an agent with `fatfish context` goes wherever that agent sends it.
- Reports health: `fatfish status` shows whether the journal is continuous or has a gap, and lists each source you have enabled, paused, or turned off. A source that was never configured, and has no retained items, is left out. An open gap on one of those still shows, without listing it as consented. Items with no consent row are listed as off, and status names `fatfish source enable` for each; opening the journal does not enable them. `Capture is off until you connect a source` shows only when nothing is consented. Paused and off are not coverage gaps. `capture_enabled` is that consent (enabled or paused), not a sign that an item is stored. Status JSON stays `v` 1. `sources[].state` is `live`, `idle`, `failed`, `enabled`, `paused`, or `off`.
- Deletes for good: `fatfish forget`, by item, by feeder or everything, with a dry run first.
- Optional local embeddings: install an EmbeddingGemma model and ONNX Runtime by hand with `fatfish embed --install-model DIR` and `--install-runtime FILE`, and search and context fuse bm25 with vector search. fatfish never downloads either one; until both are installed, search is bm25 only. Once they are, `ingest`, `capture` and `feed-git` embed new items in the background, and `fatfish embed --backfill` embeds older ones.
- Ships an agent skill (`plugins/fatfish`) for Claude Code, Codex and other agents.
- The macOS menu bar app also opens a window over the CLI: journal health and sources, a timeline of recent items, search, and adding a note.

## Key file and threat model

The journal is SQLCipher, keyed by 32 random bytes in `agents.key` (`~/.config/fatfish/agents.key` by default). There is no OS key store: no released build ever keyed a journal via Keychain; only the retired SP-03 test harness did (FAT-1).

- `fatfish init` creates the key with `O_EXCL` and mode 0600 at creation, never a chmod afterwards, in a folder it makes 0700. An existing folder that group or others can open is refused before the key is written.
- Every command refuses a key file that is not a regular file, is a symlink, is not owned by you, is not 32 bytes, or has any group or other bits; and a key folder (symlinks followed) that is not yours or has any group or other bits. The error names the path and the `chmod 600` or `chmod 700` fix. fatfish never chmods it for you.
- Backups: on macOS `init` marks the key excluded from Time Machine (the attribute `tmutil addexclusion` sets), best effort. A key made before this change isn't marked; run `tmutil addexclusion ~/.config/fatfish/agents.key` once. Linux has no standard flag: exclude `~/.config/fatfish/agents.key` in your backup tool (for example restic or borg `--exclude`, or Déjà Dup's ignore list). The journal can be backed up; it is unreadable without the key. Keep a copy of the key yourself (a password manager) if you want to restore from a backup.

It protects against other local users: they can't read your key, so they can't open your journal. It does **not** protect against:

- malware or any process running as your user, which can read the key like fatfish does;
- root or an administrator;
- a stolen or imaged disk that isn't encrypted, since the key sits on it in the clear.

Use full-disk encryption: FileVault on macOS, LUKS on Linux.

## What it doesn't do yet

- No background or continuous capture. Nothing is recorded unless you or an agent asks.
- Git commits are fed automatically only after `fatfish feed-git hook install --global`, or a per-repo hook. A repo with its own `core.hooksPath` needs `fatfish feed-git <repo>`. Shell history and transcripts aren't fed automatically: you run `feed-shell` and `feed-transcripts`.
- No other sources: no fish history, no transcripts from agents other than Claude Code, no editor extension or browser extension.
- No Linux menu bar app or window. Linux capture is the `capture-window` command only, one window at a time. Later: `fatfish open` serves the same page in the default browser.
- The per-app capture rules are checked on synthetic accessibility trees, not yet on real dumps from each app.
- No sync between machines, no sharing and no MCP server. No model ships with fatfish or is downloaded by it; the embedding model is optional and installed by hand.

## Platforms

- Linux and macOS: the `fatfish` CLI. A prebuilt release installs with one line on Linux x86_64 (glibc 2.30 or newer) and Apple silicon Macs; see the README. Elsewhere you build it from a clone with `sh scripts/install.sh`, which needs Rust 1.91.1 or newer (see the README for what else the build needs). Other operating systems aren't supported; the install script stops on them.
- macOS 14 or newer: the fatfish menu bar app. The prebuilt release installs it to `~/Applications`; from a clone, build it with the Xcode command line tools by `sh scripts/build-app.sh`. It needs Accessibility permission to capture windows. No Apple developer account is needed.

The original M1 specification and milestone docs are kept, unchanged, in `docs/archive/`, `contracts/`, `acceptance/` and `spikes/`. They describe the plan at the time, not what main does now.
