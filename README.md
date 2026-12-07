# fatfish

fatfish keeps an encrypted journal of your work on this machine and serves it back to your agents as context. It stores git commits you feed it, shell history and Claude Code prompts when you run their feeders, notes you or your agents add, and captures of the front window that you take from the macOS menu bar app or with `fatfish capture-window` on Linux. It records nothing in the background: an item is stored only when you or an agent asks.

What fatfish does now, what it doesn't do yet, and the platforms it runs on: [docs/scope.md](docs/scope.md).

## Install and first run

fatfish keeps a local, encrypted journal of your work on this machine and serves it back to your agents as context. You add notes; an agent reads them back with `fatfish context`.

Your journal stays on this machine, encrypted with your key. fatfish itself never sends anything over the network. (Until FAT-5, the optional ONNX Runtime used for embeddings had its own telemetry; see [docs/scope.md](docs/scope.md).)

What you hand an agent with `fatfish context` goes wherever that agent sends it.

### Install

On Linux x86_64 or an Apple silicon Mac you can install a prebuilt release, with no Rust or compiler:

```sh
curl -fsSL https://github.com/kristianernst/fatfish/releases/latest/download/install-release.sh | sh
```

It downloads the release for your machine, checks its sha256, and installs it the same way as the build below: `fatfish` in `~/.local/bin`, plus `fatfish-walker` on Linux and `fatfish.app` in `~/Applications` on macOS. Set `FATFISH_VERSION` to a release tag to pick one. The Linux build needs glibc 2.30 or newer (Debian 11, Ubuntu 20.04 and later). macOS runs it without an Apple developer signature because curl does not mark what it downloads as quarantined; a browser download would be.

To build from source instead, you need Rust 1.91.1 or newer, installed with [rustup](https://rustup.rs): rustup picks up the version this repo pins in `rust-toolchain.toml`. A distro `cargo` (for example from apt) is usually too old and the install stops. On Linux you also need `cc`, `make` and `perl` (Debian/Ubuntu: `sudo apt install build-essential perl`). On macOS you need the Xcode command line tools (`xcode-select --install`).

If your Rust is too old, the install script stops with exit 1 before it builds and prints, for example:

```text
install: Rust 1.85.1 is older than the required 1.91.1 (rust-toolchain.toml). Install rustup (https://rustup.rs) and run: rustup toolchain install 1.91.1
```

```sh
git clone https://github.com/kristianernst/fatfish.git
cd fatfish
sh scripts/install.sh
```

The script builds fatfish from this checkout with cargo (the first build takes a few minutes) and installs the `fatfish` binary to `~/.local/bin`. On Linux it also installs `fatfish-walker` beside it, which `fatfish capture-window` runs. The build downloads Rust crates from crates.io; the installed binary itself never uses the network. It doesn't need sudo, doesn't edit your shell files, and never touches your key or journal. To install somewhere else, set `FATFISH_BIN_DIR`, for example `FATFISH_BIN_DIR="$HOME/bin" sh scripts/install.sh`. To upgrade, pull and run it again. A failed install leaves your current fatfish in place.

Without cargo, the script stops with exit 1 and prints:

```text
install: cargo not found. Install Rust with rustup, then rerun:
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

If the install folder isn't on your PATH, the script says so and prints the line to add, and where to add it. For the default folder the line is:

```sh
export PATH="$HOME/.local/bin:$PATH"
```

`fatfish version` shows which release is running.

### Set up

```sh
fatfish init
```

This creates your key and your journal, and prints where they are:

- Key: `~/.config/fatfish/agents.key`
- Journal: `~/.local/share/fatfish/agents/`

If `XDG_CONFIG_HOME` is set (an absolute path), the key goes to `$XDG_CONFIG_HOME/fatfish/agents.key`; if `XDG_DATA_HOME` is set, the journal goes to `$XDG_DATA_HOME/fatfish/agents/`. With `--home DIR` or `FATFISH_HOME`, both live under DIR. Running `fatfish init` again changes nothing. `fatfish status` exits 0 once you're set up.

The key file is yours alone: mode 0600, in a folder that is 0700. Like ssh, fatfish refuses to use a key file or key folder that group or others can open, and tells you the fix (`chmod 600` for the file, `chmod 700` for the folder); it never changes the mode itself. On macOS the key is excluded from Time Machine. Keep your own copy somewhere safe: a backup of the journal is unreadable without it. What this does and doesn't protect against is in [docs/scope.md](docs/scope.md#key-file-and-threat-model).

### Add a note and read it back

Capture stays off until you enable a source. `fatfish source` turns one source on, off, or pauses it. Pause keeps consent; disable revokes it.

A journal that already has items, and no consent row, stays off. `fatfish status` lists those sources as off and names `fatfish source enable` for each one. Opening the journal does not turn them on.

```sh
fatfish source enable notes
fatfish ingest --feeder note --ref first-note \
  --locator my-project --text "Chose SQLite for the index because it needs search"
```

`--ref` is a new id for the note. `--locator` is the repo folder name, not a full path. A ref that is already stored is a duplicate and isn't stored again.

```sh
fatfish recent                  # the newest items, newest first
fatfish search sqlite index     # every term, best match first
fatfish context "index search"  # a short markdown brief for an agent
```

`context` prints one header line, then one line per item, best match first, packed to fit `--budget` (default 800 tokens). With `--since 1d` and no terms, it lists the newest items. A term matches a longer word that starts with it (`sqlit` finds sqlite) in `search` and `context`. No search hits is exit 1: stdout stays empty and a hint goes to stderr. Every command has `--help`. For optional local semantic + bm25 hybrid search, see [docs/embeddings.md](docs/embeddings.md).

### Feed git commits

Enable git first (`fatfish source enable git`). `fatfish feed-git` stores the last 30 days of commits from one or more repos. Merge commits are skipped. A re-run stores nothing new. An interrupted run stores the commits it missed: each commit is kept once, by its sha. Paths work from any directory.

```sh
fatfish feed-git ~/src/widgets ~/src/other
```

`feed-git` never installs a git hook on its own. To feed one repo on each commit, install its hook:

```sh
fatfish feed-git hook install ~/src/widgets
fatfish feed-git hook status ~/src/widgets
```

`status` prints `installed`, `absent`, or `foreign`. If the repo already has a post-commit hook, install leaves it alone. `fatfish feed-git hook install --chain ~/src/widgets` runs that hook, then fatfish. The fatfish hook runs in the background, logs errors, and does not fail the commit. `uninstall` removes only the fatfish hook. A `core.hooksPath` setting is honored.

To feed every repo on this machine without setting each one up:

```sh
fatfish feed-git hook install --global
```

It sets git's global `core.hooksPath` to fatfish's hooks, which run each repo's own hooks first and then feed the commit. A repo's first commit after install stores its last 30 days. A repo that sets its own `core.hooksPath` (husky, for example) is skipped, and so is a repo hook that is fatfish's own forwarder (a copy, or `.git/hooks` linked to fatfish's hooks), so it never runs itself. If a global `core.hooksPath` is already set, install leaves it alone. `fatfish feed-git hook uninstall --global` unsets it. Nothing is stored until git is enabled; install warns while it is off, and `fatfish status` shows the hook while it is installed.

`scripts/feed-git.sh` feeds the current repo. It calls `fatfish feed-git`.

### Feed shell history and agent transcripts

Both are off until you enable them, and both keep the last 30 days. A re-run stores nothing new.

```sh
fatfish source enable shell
fatfish feed-shell
fatfish source enable transcripts
fatfish feed-transcripts
```

`feed-shell` reads `$HISTFILE`, else `~/.zsh_history` and `~/.bash_history`, or the files you name. It skips commands that may hold a secret (a token, key, password or auth word, a `user:password@` URL, a mysql `-p` password) and ones like `ls` and `cd`, and says how many secrets it skipped. Don't rely on that filter alone: start a command with a space to keep it out of your history.

`feed-transcripts` reads Claude Code's transcripts in `~/.claude/projects` (or `$CLAUDE_CONFIG_DIR/projects`, or the folder you name) and stores only the prompts you typed, one item per prompt, under the project's folder name. Claude's replies, tool output and subagent turns are left out.

### The fatfish window (macOS)

A native macOS app for macOS 26 or newer shows a timeline of what was captured, searches it, adds notes, explains tasks in `/onboard`, and walks you through first-time setup without needing a terminal. Prebuilt macOS releases install `~/Applications/fatfish.app` automatically alongside `~/.local/bin/fatfish` (override with `FATFISH_APP_DIR`). On a brand-new Mac, opening `fatfish.app` shows a welcome screen that creates your encrypted journal when you click **Set up fatfish** (never automatically at launch), lets you drag the `fatfish.app` icon straight into macOS System Settings for permissions, and lets you choose which sources to turn on (everything starts off). It forgets only after showing what would go and asking twice, and it opens no network port.

If you build from source instead, you need Xcode and [XcodeGen](https://github.com/yonaskolb/XcodeGen) (`brew install xcodegen`):

```sh
sh scripts/build-app.sh ~/Applications/fatfish.app
open ~/Applications/fatfish.app
```

`fatfish.app` shows in the Dock (right-click → **Options → Keep in Dock** to pin it) and also keeps a fish icon in the menu bar so closing the window keeps hotkeys running; clicking either icon reopens the window. A lime dot on the menu bar fish means capture is on; an amber dot means something needs you, and its menu says what. Prebuilt release bundles are ad-hoc signed, so no Apple developer account is needed. `fatfish.app/Contents/MacOS/fatfish --synthetic` runs it over made-up data, without reading your journal.

Press Control-Option-Command-F, or choose Capture front window from the fish menu, to store the front window's title and text as a window capture. It captures only when you ask, never in the background, skips password fields, and keeps at most 30 KB. To grant **Accessibility** or **Screen Recording** (for window pictures and `/onboard`), open **Settings → Permissions** in `fatfish.app`, click **Open Settings** on a row, and **drag the `Drag app` icon chip straight into the macOS Privacy list**—the row flips to Allowed automatically as soon as macOS grants it. To keep permissions across local source rebuilds, create a self-signed certificate once in Keychain Access (`Certificate Assistant → Create a Certificate`, name `fatfish`, type Code Signing); local `build-app.sh` signs with it automatically when present. `fatfish forget --feeder window` deletes every window capture.

### Forget

`fatfish forget` deletes stored items for good. There is no undo. Do a dry run first:

```sh
fatfish forget --feeder note --dry-run
fatfish forget --feeder note
```

Pick one selector: `--id ID` (the `id` in `fatfish recent --json` or `fatfish search --json`), `--feeder note`, or `--all --yes` (preview it with `--all --dry-run`). `fatfish forget --help` covers what else it deletes and what stays on disk.

### Uninstall

The install script installs the binary, and on Linux `fatfish-walker`. Remove them:

```sh
rm -f ~/.local/bin/fatfish ~/.local/bin/fatfish-walker
```

A macOS release also installed `~/Applications/fatfish.app`; remove it too.

If you installed with `FATFISH_BIN_DIR`, remove them from that folder instead. The build itself stays in the clone's `target/` folder (or `$CARGO_TARGET_DIR`, if you set it) until you delete it.

Your key and journal stay where `fatfish init` put them: `~/.config/fatfish/agents.key` and `~/.local/share/fatfish/agents/` by default. To delete your stored items as well, run `fatfish forget --all --yes` before you remove the binary. The key and journal files stay either way.

### Using fatfish from an agent

Install the fatfish skill into your agents. It tells them when to call `fatfish context` and how to add a note. After `fatfish init`:

```sh
claude plugin marketplace add kristianernst/fatfish   # Claude Code
claude plugin install fatfish@fatfish
codex plugin marketplace add kristianernst/fatfish    # Codex
codex plugin add fatfish@fatfish
npx skills add kristianernst/fatfish --skill fatfish  # any other agent
```

These read the plugin from GitHub, not from your clone, so switching branches in the clone doesn't break them.

The skill is [plugins/fatfish/skills/fatfish/SKILL.md](plugins/fatfish/skills/fatfish/SKILL.md). It never runs `init` and tells the agent to carry on without fatfish when it isn't set up.

## Start here

- [AGENTS.md](AGENTS.md) and `sh scripts/check.sh`

## Change discipline

When a default, modality, or permission rule changes, update the prose, contracts, examples and acceptance matrix together. Treat performance numbers as targets until a measured release report replaces them. Do not weaken an invariant merely to increase apparent capture coverage.

## Repo

- [Changelog](CHANGELOG.md)
- [Contributing](CONTRIBUTING.md)
- [Security](SECURITY.md)
- [License](LICENSE)
