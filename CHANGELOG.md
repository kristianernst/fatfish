# Changelog

High-level notes. This file moves when a meaningful chunk lands (milestone, merge cluster, or release). Day-to-day M1 work is in [docs/changelog/m1.md](docs/changelog/m1.md).

No generator. Only record what shipped.

## 2026-12-07: native SwiftUI app (FAT-32)

- `fatfish.app` is now a native SwiftUI app for macOS 26 (`native/FatfishApp`, Swift 6): a calm timeline with a reading column, a glass HUD that says what a capture did, and a settings sheet with a consent switch for each source, permission status, and forget behind a preview and two confirmations. It links no WebKit. It talks to the installed CLI only: over `fatfish rpc` when the CLI has it, else one `fatfish <command> --json` run per request.
- `scripts/build-app.sh` builds it with Xcode and XcodeGen, and `scripts/check.sh` runs its Swift tests on a Mac. `--synthetic` runs the app over made-up data; `--snapshot-dir DIR` writes every surface as a PNG and exits.
- The app's minimum is macOS 26, up from 14. `native/App.swift`, the WebKit window over `ui/space`, is no longer built.

## 2026-11-08: FAT-1 key temp reap and init race

- Key temp reap (FAT-1 follow-up): a crash during `init`'s key publish could leave a 0600 `.agents.key.<pid>.<nonce>` temp behind (before the `link(2)`, or as a second hard link to the published key). Once that pid is gone, the next `init` — and any command that opens the key — deletes temps it can prove are its own (matching name, regular file owned by you, no group/other bits, at most 32 bytes, dead pid); a live publisher's temp is never reaped, and the published key is never touched. Racing `init`s now all exit 0: the `link(2)` loser and anyone who saw the key before the journal reports `already_initialized` (the journal is waited for, up to `--wait`) instead of `internal` or `journal_missing`.

## 2026-11-06: owner-only key file (FAT-1)

- Key file (FAT-1): every command now refuses a key folder that group or others can open, or that isn't yours, as well as a loose key file, like ssh. The message names the path and the fix (`chmod 700 <folder>` or `chmod 600 <key>`) on every command, not only `init`; nothing is chmodded for you. `init` refuses such a folder before writing the key, and writes the key whole or not at all (an `O_EXCL` 0600 temp file, fsynced, then `link(2)`, which never replaces an existing key). On macOS `init` excludes the key from Time Machine; for a key made earlier, run `tmutil addexclusion ~/.config/fatfish/agents.key`. Model and runtime installs and the global git hook folder no longer create the key folder 0755. Threat model in [docs/scope.md](docs/scope.md#key-file-and-threat-model).
- The Keychain / Personal Team continuity path is retired (FAT-1): the SP-03 Swift probe (`FatFishProbe.app`), its Keychain isolation fixture, the Personal Team provisioning and re-sign checks, the Rust FFI behind them and their evidence scripts are deleted. No migration: no released build keyed a journal via Keychain; SP-03 harness only. `fatfish.app` signing is unchanged.

## 2026-11-06: search-eval opt-in hybrid mode (FAT-5)

- `examples/search-eval.rs` / `scripts/search-eval.sh`: opt-in `--mode hybrid` (or `FATFISH_EVAL_MODEL`+`FATFISH_EVAL_RUNTIME`) installs an on-disk EmbeddingGemma + ORT, backfills, and scores hybrid search. Default stays lexical for `check.sh`. Report header is `search-eval v1 mode=<lexical|hybrid> model=<name+hash|none>`. `ORT_DISABLE_TELEMETRY=1` in the script and before ORT init. Docs: `docs/design/search-eval.md`.

## 2026-11-06: FAT-1 migration CLI test coverage

- Fixtures and CLI behaviour tests for the owner-only keyfile path (FAT-1): Keychain-era refuse, loose/symlink/truncated keys, O_EXCL non-overwrite, mid-init SIGKILL invariant (never `journal.db` without `agents.key`). Ryan-only folder-mode cases stay `#[ignore]` until `ryan/fat-1-keyfile` merges. Plan: `docs/design/fat1-migration-test-plan.md`.

## 2026-11-06: search-quality eval harness (FAT-5)

- Fixed synthetic search eval: `tests/fixtures/search-eval/` corpus and 40 labelled queries (exact-term, paraphrase, typo, recency, no-answer), ingested through the real ingest path under a pinned clock. `scripts/search-eval.sh` / `cargo run --example search-eval` prints recall@5, recall@10 and MRR (report only in `check.sh`). Docs in `docs/design/search-eval.md` (FAT-5).

## 2026-11-06: Cursor timestamp P3s and zbus deny reasons (FAT-10 / FAT-12)

- `feed-cursor` only reads `<timestamp>` from the harness prefix before the first `<user_query>` (a quoted tag inside the typed prompt no longer sets its time and stays in the stored text). Leading untagged prompts before the first tag are skipped as `old session` when birth time is older than the 30-day window; young or unavailable birth keeps the prior first-parsed carry (FAT-10).
- `deny.toml` RUSTSEC-2026-0370/0371/0372 ignore reasons now point at the atspi zbus 6 block, tracked in FAT-12.

## 2026-11-06: Codex CLI prompts feeder (FAT-10)

- Opt-in Codex source: `fatfish source enable codex` then `fatfish feed-codex` stores the last 30 days of user prompts from plain `~/.codex/sessions/**/rollout-*.jsonl` (or `$CODEX_HOME`). Assistant, tool, reasoning, images, injected context and sub-agent rollouts are dropped. Compressed `.jsonl.zst` rollouts are a known gap and are not read. Off by default; `forget --feeder codex` clears only that feeder (FAT-10).


## 2026-11-06: Cursor CLI prompts feeder (FAT-10)

- Opt-in Cursor CLI source: `fatfish source enable cursor` then `fatfish feed-cursor` stores the last 30 days of user prompts from `~/.cursor/projects/**/agent-transcripts/**/*.jsonl` (or `$CURSOR_CONFIG_DIR`). Assistant, tool_use, turn_ended, harness notifications, attachment-only lines and `subagents/` trees are dropped. IDE SQLite (`state.vscdb`, `chats/**/store.db`) is a known gap and is not read. Off by default; `forget --feeder cursor` clears only that feeder (FAT-10).


## 2026-11-06: Cursor CLI timestamp parse and birth-time gate (FAT-10)

- `feed-cursor` parses the exact English `<timestamp>…(UTC±H[:MM])</timestamp>` harness prefix when present (weekday must match the date; mismatch rejects the tag). Prompts without their own time take the last parsed time before them, or the first parsed time if they appear before any tag. Sessions with no parsed times keep mtime, but when birth time is available and older than the 30-day window the session's prompts are skipped as `old session` so a still-written file cannot revive older prompts (FAT-10).

## 2026-11-06: recent follows captured time (BRA-241)

- `recent` and the context newest-first fallback now follow captured time (BRA-241, #275). A wall-clock rollback reorders recent. That is intended: a backfill should not bury newer notes. A future `captured` is still refused at intake by the journal clock (BRA-238), so a future commit date cannot pin a row to the top.

## 2026-11-02: global git hook, Linux capture notification, window design fixes

- Privacy fix: with the optional embedding model installed, the ONNX Runtime 1.31 library queued telemetry under `~/.cache/Microsoft/DeveloperTools/.onnxruntime/` and tried to send it to Microsoft despite `with_telemetry(false)`. fatfish now sets `ORT_DISABLE_TELEMETRY=1` at the top of `main` and on the background `embed --backfill`, refuses to load the runtime without it, and `scripts/check.sh` proves the model path makes no network call under `unshare -rn` when the model is present (FAT-5).
- `fatfish feed-git hook install --global` feeds every commit in every repo through git's global `core.hooksPath`, forwarding to each repo's own hooks. A repo's first commit after install stores its last 30 days. `hook status --global` and `hook uninstall --global` check and undo it (#252).
- The global hook no longer loops when a repo's `.git/hooks` links to fatfish's hooks or holds a copy of them: a forwarder skips a repo hook that is itself or lives in its dir, and `FATFISH_HOOK_FORWARDED` (fatfish forwarders only) stops a copied forwarder feeding twice. A user hook shared by several repos still runs, and still blocks, in a commit it makes in another repo. Repo hooks keep their exit codes. Install warns while git is off or its state can't be read, and `fatfish status` shows the hook while it is installed (FAT-4).
- Linux `fatfish capture-window` posts a desktop notification when stdout is not a terminal, as from a desktop shortcut: captured, nothing captured, or window capture off. The window title is not in it; cards are transient and low urgency. Without a notification service, output and exit codes are unchanged (FAT-7, #260).
- Window design fixes: selected timeline rows use the soft control fill with the focus ring only for keyboard focus, keyboard hints are gone from rows, search and the palette, the timeline is a centered 720 px column, and the empty state shows the fish (FAT-7, #261).
- The rekey tests no longer depend on today's date; `sh scripts/check.sh` had started failing on main once the wall clock passed mid-October 2026 (FAT-2, #259, #260).
- Dependencies: sha2, libc, tokenizers 0.23.2 and ort 2.0.0-rc.13 in one lockfile update (FAT-2, #262, superseding #254, #255, #256, #258); serde_json 1.0.154 (#253); Swatinem/rust-cache 2.9.3 (#257).

## 2026-10-15: prebuilt release, Wayland capture, background embedding, timeline redesign

- Prebuilt release: on Linux x86_64 (glibc 2.30 or newer) or an Apple silicon Mac, `curl -fsSL https://github.com/kristianernst/fatfish/releases/latest/download/install-release.sh | sh` installs `fatfish`, plus `fatfish-walker` on Linux and `fatfish.app` on macOS, after a sha256 check. Building from a clone still works (#250).
- `fatfish capture-window` works on Wayland: the walker reads the one window AT-SPI marks active, and stores nothing when none or several are (#249).
- With the embedding model and runtime installed, `ingest`, `capture` and `feed-git` start `fatfish embed --backfill` in the background. With no model installed nothing is spawned (#244).
- CLI: `fatfish help [command]` prints the `--help` screen; `ingest` and `capture` with a terminal on stdin exit 64 with a hint instead of waiting (#248).
- Window redesign (BRA-282): app type scale, row heights, background and switch tokens (#235); one full-width timeline of 15-minute buckets with a "Capturing · N sources" pill (#236); a full-screen bucket page with Copy context, and the Space preview (#237).

## 2026-10-14: Linux window capture, hybrid search, shell history and Claude Code prompts

- Linux window capture: `fatfish-walker` reads the focused X11 window's AT-SPI tree and `fatfish capture-window` stores it through the same lens as the Mac. Consent is `fatfish source enable window` (BRA-281, #233). `scripts/install.sh` installs the walker beside fatfish on Linux (#246). Linux app ids get the Mac's per-app rules (#247). Chromium's U+FFFC marks are dropped (#245).
- Hybrid search, journal format 5: an `embedding` table inside the encrypted journal, and search and context fuse bm25 with cosine by RRF. The EmbeddingGemma model and ONNX Runtime are optional, installed by hand with `fatfish embed --install-model` and `--install-runtime`; fatfish never downloads them (BRA-276c, #234).
- Two new opt-in sources. `fatfish source enable shell` then `fatfish feed-shell` stores the last 30 days of zsh or bash commands, skipping ones that may hold a secret. `fatfish source enable transcripts` then `fatfish feed-transcripts` stores the prompts typed to Claude Code, one item per prompt. Ingest lines for both may carry `captured` (#251).
- Dependencies: serde_json 1.0.152, zeroize 1.9.1, jsonschema 0.58.6, libc 0.2.190, cc 1.8.0 (#238–#242).

## 2026-10-13: git feeder, search ranking, per-app captures, consent upgrade is loud

- `fatfish feed-git` stores the last 30 days of commits from one or more repos, from any directory, deduped by sha. `fatfish feed-git hook install` adds an opt-in post-commit hook; feed-git never installs one by itself (BRA-275, #227).
- Search and context rank by bm25, then newest (BRA-276, #230; design note #228). A term matches words that start with it, and no hits is exit 1 with a hint on stderr (BRA-276b, #232).
- Per-app window captures: browsers, terminals, editors, documents, chat and mail each have their own rule; a native window design; the fish as app icon and menu bar mark; and stable code signing so the Accessibility grant survives rebuilds (#225).
- Docs and status truth: a new README header and `docs/scope.md`; `fatfish status` lists only sources that are configured (BRA-278, #226).
- An existing journal with items and no consent row stays off. `fatfish status` lists those sources as off and names `fatfish source enable` for each one. Opening the journal does not enable them.
- `Capture is off until you connect a source` shows only when nothing is consented (BRA-277, #231).

## 2026-10-11: agent plugin, the fatfish window, window captures

- The fatfish agent skill ships as a Claude Code and Codex plugin (`plugins/fatfish`), replacing the pasted agent snippet (#217).
- Read commands work when the journal directory is read-only, as in agent sandboxes (#218).
- The fatfish window: a macOS menu bar app showing journal health, sources, recent items, search and adding a note, through the installed CLI (#219).
- Window captures: Control-Option-Command-F or the menu's Capture front window stores the front window's title and text as a `window` item, plus the timeline and context view (#220, #221). `fatfish capture` reads the accessibility tree like a page, per app (#222). `fatfish show --id` prints one item in full (#223).
- The window redesigned: columns that scroll on their own, a small search field, and a ⌘K palette (#224).
- Tests: raw-key journal fixtures and one integration test binary (#215, #216).

## 2026-10-09: SPACE source rows match the CLI

- The ui/space Sources panel shows an idle source the way `fatfish status` does: its detail, with "Idle, last event" and the time on the right. A source that is not connected now has a chevron, like a failed one, so it reads as a row you open to connect it (BRA-268, #206).

## 2026-10-09: CLI stdout write errors

- A closed stdout pipe now makes fatfish exit 2 instead of 0. An existing non-zero exit (e.g. a 64 usage error) is now kept when stdout also fails.

## 2026-10-08: static SQLCipher, SPACE UI, hygiene sweep

- Platform-neutral engine started (BRA-166): PR1a statically links the pinned SQLCipher 4.19.0 behind `Connection` with a fail-closed self-check (#121). PR1b drops the dlopen loader, the per-platform artifact pins and `build-sqlcipher.sh` (BRA-169). PR1c makes the C ABI and probe refuse a non-empty `library` path (exit 64) and drops it from the signed harnesses (BRA-170). The self-check now names a failed key or provider read with a `selfcheck_*` code, and a failed provider-version read blocks the build where it used to stay ELIGIBLE (BRA-194, #139). SQLite/SQLCipher now initialize once before the first open, so threads opening together in a fresh process no longer fail the self-check with `selfcheck_key_status_1`; a failed init fails closed as `sqlite_initialize_N` (BRA-201).
- SPACE `ui/space/` primitives and static demos: Row, Section label, Icon button, Text field, Panel, Together panel, Session detail. BRA-152–155, BRA-157, BRA-159, BRA-161, BRA-162 (#99, #101, #103, #105, #112, #113, #115, #116).
- Journal writer lock released on failed open and drop (BRA-150, #118). SQLCipher test build and `journal_contract` fixes (BRA-147, BRA-158, BRA-164; #108, #109, #119).
- Hygiene and docs sweep: src helper collapses (BRA-95, BRA-135–138), living-doc stamps (BRA-94, BRA-96, BRA-103, BRA-104, BRA-139–145, BRA-151, BRA-156, BRA-163), Linux `check.sh` prerequisites (BRA-165, BRA-167). PRs #88–#94, #96–#98, #100, #102, #104, #106, #107, #110, #111, #114, #117, #120, #122.
- Refusing a newer journal (`forget --dry-run` and open) still prints the upgrade line, and that read now goes through the snapshot view so it no longer leaves an empty `-wal` and a 32 KiB `-shm` beside the store (BRA-206, #152).

## 2026-09-30: M1.1–M1.3 on main

- Two-layer changelog (this file plus [M1 notes](docs/changelog/m1.md)). BRA-34.
- M1.1 policy authority and synthetic capture runtime (BRA-41 A0/A1, BRA-43 B1/B2). Native capture gates remain blocked.
- Native adversarial boundaries: pause/revoke races and journal fail-closed (BRA-62). Later main landings: BRA-67, BRA-70–76, BRA-86, BRA-89.

## 2026-09-14: M1.0 scaffolding on main

Specification handoff, synthetic native probes, CI, and repo hygiene. Native session, visual, and encryption release gates remain blocked. No real-work recording.

- Native feasibility spikes. PR [#1](https://github.com/kristianernst/fatfish/pull/1), BRA-27 (CI path fix BRA-28). Squash `1c6d6fb`.
- CI maturity: rustfmt, clippy, test, cache, timing. PR [#2](https://github.com/kristianernst/fatfish/pull/2), BRA-29. Squash `49a9d4f`.
- Repo hygiene: license, contributing, CODEOWNERS, Dependabot, SECURITY stub. PR [#3](https://github.com/kristianernst/fatfish/pull/3), BRA-30. Squash `04dd6ba`.
