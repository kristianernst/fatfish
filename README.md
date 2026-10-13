# fatfish

Local, Rust-first, single-person work capturer. Text and optional images are first-class evidence. Memory interpretation, model inference, synchronization, company sharing, and autonomous action are outside this milestone.

**Software on main:** M1.1 policy, M1.2 encrypted journal, M1.3 native text through one-app live AX. Capture stays synthetic and default-deny. No real-work recording. The operator `live_ax` class, physical lifecycle, and personal-session authorization stay NOT_RUN.

**Frozen handoff:** revision 0.1, September 11, 2026. The package table below is that handoff, not the current tree.

## Install and first run

fatfish keeps a local, encrypted journal of your work on this machine and serves it back to your agents as context. You add notes; an agent reads them back with `fatfish context`.

Your journal stays on this machine, encrypted with your key. fatfish itself never sends anything over the network.

What you hand an agent with `fatfish context` goes wherever that agent sends it.

### Install

You need Rust 1.91.1 or newer, installed with [rustup](https://rustup.rs): rustup picks up the version this repo pins in `rust-toolchain.toml`. A distro `cargo` (for example from apt) is usually too old and the install stops. On Linux you also need `cc`, `make` and `perl` (Debian/Ubuntu: `sudo apt install build-essential perl`). On macOS you need the Xcode command line tools (`xcode-select --install`).

If your Rust is too old, the install script stops with exit 1 before it builds and prints, for example:

```text
install: Rust 1.85.1 is older than the required 1.91.1 (rust-toolchain.toml). Install rustup (https://rustup.rs) and run: rustup toolchain install 1.91.1
```

```sh
git clone https://github.com/kristianernst/fatfish.git
cd fatfish
sh scripts/install.sh
```

The script builds fatfish from this checkout with cargo (the first build takes a few minutes) and installs one file, the `fatfish` binary, to `~/.local/bin`. The build downloads Rust crates from crates.io; the installed binary itself never uses the network. It doesn't need sudo, doesn't edit your shell files, and never touches your key or journal. To install somewhere else, set `FATFISH_BIN_DIR`, for example `FATFISH_BIN_DIR="$HOME/bin" sh scripts/install.sh`. To upgrade, pull and run it again. A failed install leaves your current fatfish in place.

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

### Add a note and read it back

```sh
fatfish ingest --feeder note --ref first-note \
  --locator my-project --text "Chose SQLite for the index because it needs search"
```

`--ref` is a new id for the note. `--locator` is the repo folder name, not a full path. A ref that is already stored is a duplicate and isn't stored again.

```sh
fatfish recent                  # the newest items, newest first
fatfish search sqlite index     # items that contain every term
fatfish context "index search"  # a short markdown brief for an agent
```

`context` prints one header line, then one line per item, best match first, packed to fit `--budget` (default 800 tokens). With `--since 1d` and no terms, it lists the newest items. Every command has `--help`.

### Feed git commits

`fatfish feed-git` stores the last 30 days of commits from one or more repos. Merge commits are skipped. A re-run stores nothing new. An interrupted run stores the commits it missed: each commit is kept once, by its sha. Paths work from any directory.

```sh
fatfish feed-git ~/src/widgets ~/src/other
```

It does not install a git hook. To feed on each commit, install one yourself:

```sh
fatfish feed-git hook install ~/src/widgets
fatfish feed-git hook status ~/src/widgets
```

`status` prints `installed`, `absent`, or `foreign`. If the repo already has a post-commit hook, install leaves it alone. `fatfish feed-git hook install --chain ~/src/widgets` runs that hook, then fatfish. The fatfish hook runs in the background, logs errors, and does not fail the commit. `uninstall` removes only the fatfish hook. A `core.hooksPath` setting is honored.

`scripts/feed-git.sh` feeds the current repo. It calls `fatfish feed-git`.

### The fatfish window (macOS)

A menu-bar app shows your journal's health, sources and recent items, searches them, and adds notes. It runs the installed `~/.local/bin/fatfish` for everything, so install that first. It can't run `init` or `forget`, and it opens no network port. Build it with the Xcode command line tools and install it into `~/Applications`:

```sh
sh scripts/build-app.sh ~/Applications/fatfish.app
open ~/Applications/fatfish.app
```

The fish icon in the menu bar reopens the window. The app is ad-hoc signed on your Mac, so no Apple developer account is needed.

Press Control-Option-Command-F, or choose Capture front window from the fish menu, to store the front window's title and text as a window capture. It captures only when you ask, never in the background, skips password fields, and keeps at most 30 KB. It needs Accessibility permission: System Settings, Privacy & Security, Accessibility. To keep that permission across rebuilds, create a self-signed certificate once: Keychain Access, Certificate Assistant, Create a Certificate, name `fatfish`, type Code Signing. `build-app.sh` signs with it when it's there; without it every rebuild needs the permission granted again. `fatfish forget --feeder window` deletes every window capture.

### Forget

`fatfish forget` deletes stored items for good. There is no undo. Do a dry run first:

```sh
fatfish forget --feeder note --dry-run
fatfish forget --feeder note
```

Pick one selector: `--id ID` (the `id` in `fatfish recent --json` or `fatfish search --json`), `--feeder note`, or `--all --yes` (preview it with `--all --dry-run`). `fatfish forget --help` covers what else it deletes and what stays on disk.

### Uninstall

The install script installs one file, the binary. Remove it:

```sh
rm ~/.local/bin/fatfish
```

If you installed with `FATFISH_BIN_DIR`, remove `fatfish` from that folder instead. The build itself stays in the clone's `target/` folder (or `$CARGO_TARGET_DIR`, if you set it) until you delete it.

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
- M1.1 policy: [contracts/policy-authority.md](contracts/policy-authority.md)
- M1.2 journal: [contracts/m12/README.md](contracts/m12/README.md), [storage plan](docs/test-plans/m1.2-storage.md)
- M1.3 classes: [docs/acceptance/README.md](docs/acceptance/README.md)
- Notes: [docs/changelog/m1.md](docs/changelog/m1.md)
- M1.0 probes: [spikes/M1.0/](spikes/M1.0/)

## Frozen handoff

Read **docs/archive/FatFish_M1_Capturer_Specification.html** for the self-contained, illustrated document with navigation. It opens locally without a server, JavaScript, external stylesheets, or external image/font downloads. Source-reference hyperlinks only navigate when clicked.

**docs/archive/FatFish_M1_Capturer_Specification.pdf** is the paginated reading copy with a linked contents page. **docs/archive/FatFish_M1_Capturer_Specification.md** is the editable canonical prose source; its diagram links point to the root `assets/` directory.

## Frozen handoff package

| Path | Purpose |
|---|---|
| `docs/archive/FatFish_M1_Capturer_Specification.md` | Canonical developer specification: requirements, interfaces, threat model, defaults, acceptance gates and primary sources. |
| `docs/archive/FatFish_M1_Capturer_Specification.html` | Self-contained, offline reading copy with navigation and embedded diagrams. |
| `docs/archive/FatFish_M1_Capturer_Specification.pdf` | Paginated reading copy. |
| `assets/` | Five editable SVG diagrams, PNG copies and a Mermaid architecture source. |
| `contracts/observation.schema.json` | Observation envelope, source identity and text/image representations. |
| `contracts/text-payload.schema.json` | Ordered approved text blocks and visibility metadata. |
| `contracts/gap.schema.json` | Content-free coverage-gap record. |
| `contracts/001_journal.sql` | Illustrative SQL schema for a connection already keyed and verified as SQLCipher. |
| `contracts/README.md` | Contract status, semantic checks that JSON Schema cannot enforce, storage caveats. |
| `examples/` | Synthetic text, image and paired observation records, a matching synthetic PNG, a gap and default-off TOML policy. |
| `acceptance/test-matrix.csv` | 33 security, fidelity, reliability, performance, usability and native-feasibility checks. |
| `acceptance/spec-validation-report.md` | Checks actually performed on this handoff and explicit limitations. |
| `acceptance/release-report-template.md` | Template for native implementation evidence and release sign-off. |
| `decisions/README.md` | Initial architecture decisions and change-control guidance. |

## Status and boundaries

M1.1–M1.3 software is on main: policy authority, an encrypted journal, and bound live-AX software for `com.apple.TextEdit`. The operator `live_ax` class stays NOT_RUN. Physical lifecycle and personal-session authorization are not implemented. The frozen handoff package is a specification, not a release. There is no browser extension or model.

The schema examples and synthetic image have been checked. Linux portable encryption checks ENC-01–04 pass. That does not establish signed-host Keychain lifecycle, permission behavior, or application performance. Native release gates remain unpassed.

No Python runtime is proposed for the product. Document-generation and specification-checking tools are not product dependencies. No font files are included.

## Change discipline

When a default, modality, or permission rule changes, update the prose, contracts, examples and acceptance matrix together. Treat performance numbers as targets until a measured release report replaces them. Do not weaken an invariant merely to increase apparent capture coverage.

## Repo

- [Changelog](CHANGELOG.md)
- [Contributing](CONTRIBUTING.md)
- [Security](SECURITY.md)
- [License](LICENSE)
