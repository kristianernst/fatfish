# Changelog

High-level notes for shipped releases.

## Unreleased

- **Agent multimodal recall & 15-minute views cache TTL (`context`, `show`, `search`, `recent`, `rpc`, `SKILL.md`):**
  - Added `fatfish context ... --with-images [--max-images N]` (`1..=8`, default `3`), materializing owner-only (`0600`) Time-Machine-excluded view files in `<cache>/views/` and appending `  image: <abs_path> (<w>x<h>, <mime>)` beneath pictured bullets while strictly accounting for image-line bytes inside the `budget * 4` cap (leaving text-only `context` byte-identical).
  - Extended `fatfish show --id A --id B --image` to materialize 1–8 retained images in caller order as JSONL or TTY blocks (keeping `--out PATH` single-ID only and preserving single-ID output byte-for-byte).
  - Wired `--has-image` (`Filter.images_only` and RPC `"has_image": true`) across `recent`, `search` (BM25 + typo fallback), `context`, and hybrid vector scoring so only observations with live retained images are returned.
  - Added a symlink-safe 15-minute TTL sweep (`VIEW_TTL_SECS = 900`) for `<cache>/views/` at CLI startup and in `fatfish rpc`, plus `O_NOFOLLOW` `mtime` refresh when reusing cached views, and updated the `fatfish` agent skill with the `## Pictures` workflow.

## v0.2.4 (2026-12-09)

- **Preserve macOS permissions across updates & instant permission refresh (`fatfish.app`, `install-bin.sh`):**
  - `scripts/install-bin.sh` now detects your existing `fatfish.app`'s local code-signing identity (e.g. `"fatfish"` or `Apple Development`) and re-signs ad-hoc release bundles with that exact identity and preserved XML entitlements before swapping them in — so macOS TCC keeps Accessibility, Screen Recording, and Microphone permissions across updates instead of silently rejecting the new binary (never touching Developer ID signed releases, and rolling back cleanly if signing fails).
  - `fatfish.app` now reads live macOS permissions synchronously at launch and refreshes immediately on app activation (`applicationDidBecomeActive`) and system wake, plus shows a clear Reset hint in Settings → Permissions when running an ad-hoc build with missing capture permissions.
- **Linear-inspired divider-free UI & full-width responsive scroll panes (`fatfish.app`):**
  - Removed vertical and horizontal dividing lines (`RowDivider`, pane hairlines) and the white `SelectionBar` strip across Timeline, Reading Column, Settings, First-Run Setup, and `/onboard`, replacing them with calm whitespace rhythm, tonal surface contrast, quieter metadata typography, and aligned SF Symbol icons (enforced mechanically by `noDividerLinesInSwiftUIViews`).
  - Fixed floating mid-window scrollbars and narrow fixed-width content caps: `ReadingColumn`, `/onboard` `BriefColumn`, `TimelineColumn`, and `SettingsSheetView` scroll views now expand cleanly edge-to-edge across wide monitors (`1440×900` `NSScrollView` width verified in QA).
- **Search, storage & EmbeddingGemma speedups (`src/storage`, `src/journal`, `src/bin/fatfish/rpc.rs`):**
  - **Prepared-statement LRU & persistent `rpc` cache:** Added a 64-entry bounded prepared-statement LRU inside SQLCipher `Connection`, a persistent `PRAGMA data_version`-checked read-only `ReaderCache` in `fatfish rpc` (cutting warm 8k-DB `search` **3.54×** `13.14 → 3.71 ms`, `recent` **2.99×** `1.09 → 0.36 ms`, `show` **4.34×** `0.87 → 0.20 ms`, and `status` **7.06×** `0.76 → 0.11 ms` while never holding `writer.lock` idle), and single-open `backfill_batches`.
  - **SoA SIMD vector scan:** Replaced AoS `VecRow` with contiguous `SoaVectors`, an 8-way ARM64 NEON `sdot`-friendly `dot_i8`, and `select_nth_unstable_by` partial top-K (`30k` 256-d filtered scan **2.20×** faster, `540.9 → 246.0 µs`) while preserving exact norm-preserving `int8` scale calibration, corpus-cone centering, and MAD extreme-value gating.
  - **Zero-overhead lexical typo expansion & smarter hybrid routing:** Added `src/journal/typo.rs` (128-bit character-multiset signatures + bounded Damerau-Levenshtein on 0-hit FTS5 queries), lifting `search-eval` `typo` from `0.00` to **`1.00 / 1.00 / 1.00`** and overall lexical recall/MRR from `0.53` to **`0.74`** (`0.76` at `p50 = 1.02 ms` on v2 with 2k distractors) with `no-answer` untouched at `1.00 / 1.00`.
  - **Faster EmbeddingGemma & hardened `embed --worker`:** Upgraded ORT `intra_threads` (`1 → 1..=4`), added length-sorted batching and `title:` prompt support in `gemma.rs`, split IPC timeouts (`500 ms` interactive queries + 60 s circuit breaker + query-over-document priority), confined macOS workers under `/usr/bin/sandbox-exec` (`(deny default) (deny network*)`), and hardened `verify_model_pins` / `verify_runtime_pin` with `O_NOFOLLOW` + `fstat` ownership/mode checks.

## v0.2.3 (2026-12-08)

- **Customizable shortcuts, automatic feeder sync & real Window `Pictures` (`fatfish.app`):**
  - **Capture front window** now defaults to pressing **Left ⌥ + Right ⌥ simultaneously** (strictly `.flagsChanged`-only globally — zero global keystroke monitoring), and both **Capture front window** and **Explain a task** (`/onboard`, default `⌃⌥⌘O`) are customizable in Settings → **Shortcuts** with live menu updates.
  - Enabled file-backed feeders (`Shell`, `Claude Code`, `Codex`, `Cursor`) now sync automatically in the background on launch, every 120 s, on source toggle-on, on wake, and on Refresh (`⌘R`), with an opt-in **Install global Git hook** control for `Git`.
  - Enabling `Pictures` now captures real front-window PNGs via `ScreenCaptureKit` (stripped via `StrippedPNGEncoder`) and surfaces `"image": true` on `Hit` end-to-end.
- **Performance breakthroughs across Rust core, `/onboard`, and macOS app:**
  - **Journal & bulk operations:** Fixed 1,000-row query-cap failures in expiry, forget, gaps, and image-ring eviction; cut 1-line ingest at 30k notes **~60×** (`78–84 ms → 1.2–1.4 ms`), 30k ranked search **~1.9×** (`305–334 ms → 165–169 ms`), bulk expiry stalls at 10k rows **~67×** (`24.29 s → 0.36 s`), and `forget --all` at 30k rows **~47×** (`115.15 s → 2.44 s`) while eliminating 15 s RPC deadline livelocks and hourly-throttling physical expiry.
  - **Context, feeders & embedder:** Bounded single-pass `context` snippet collapse (`37.4 ms → 16.3 ms`), released `writer.lock` during transcript walks/parsing (dropping concurrent reader lock contention from `86.5% → 2.1%`), auto-started the detached keyless `embed --worker` on demand, and switched to single-open `Engine::backfill`.
  - **`/onboard`, appshots & Linux walker:** Moved hot frame PNGs into `hot_frame_px` (v2), enabled zero-reencode PNG pass-through, cut 4,000-frame keyframe selection **~82×** (`3,070 ms → 37.51 ms`), upgraded ring eviction to $O(N \log N)$, added 8-way concurrent AT-SPI walker discovery with a wall-clock deadline, and removed **−3,412 net LOC** of unwired dead code.
  - **macOS app & cold-init:** Eliminated the 19-minute `sqlcipher_cold_init` stall (`~19 min → 6.0 s`, full `check.sh` `~21 min → <2 min`), replaced `FatfishTransport` exit polling (`17.8 ms → 3.9 ms`) and head-of-line blocking, added a persistent `BoundedLRU` picture/icon cache, shrank `/onboard` edge glow to four 20 pt perimeter strips (~94% fewer shaded fragments), and stripped `fatfish.app` symbols (`6.76 MB → 2.76 MB`, `-59.1%`, dSYM preserved).
- **Security, privacy & crash-safety hardening:**
  - Enforced 15-minute plaintext `/onboard` view TTL sweeping across CLI commands, unlinked decrypted child image views on `forget --id <brief>`, confined `SecureImageLoader` to the canonical views directory before `unlink`, and hardened `ReleaseUpdater` (streaming downloads, pre-extraction `tar` + recursive `lstat` inspection, async pipe draining, atomic `.fatfish.app.old` swap) and helper executable ownership/mode verification.
  - Tightened `looks_secret` across core/lens/feeders (catching 13/13 token classes and embedded NULs), restricted Linux `DBUS_SESSION_BUS_ADDRESS` to Unix transports, gated `feed-shell` pre-consent, added `-c core.fsmonitor=false` to git calls, hardened `/onboard` `PipeRecorder` (oversize drops, per-item `SAVEPOINT`, linear speech scan) and `taint_range` completeness, eliminated `rpc` zombie children and `embed_ipc` busy-spins, and made `init` and model installation atomic.

## v0.2.2 (2026-12-08)

- **Calm macOS 26 Liquid Glass UI refactor (`fatfish.app`):** Replaced stark dark backgrounds with calm **Soft-Graphite** dark and **Pure White** light palettes backed by real behind-window vibrancy (`WindowBackdrop`), non-opaque window hosting, subtle glass navigation chrome, and automatic solid fallbacks for Reduce Transparency and Increase Contrast.
- **Zero borders-in-borders & icon-forward controls:** Stripped all nested card/button/tab strokes across Settings, First-Run Setup, Timeline, Reading Column, Quick Note, HUD, and `/onboard` (enforced by mechanical `strokeBorder` and WCAG 2.1 AA contrast guard tests). Replaced redundant button prose with crisp `IconButton` controls and native hover tooltips.
- **Layout, clipping, and accessibility fixes:** Compact `580×440` tabbed Settings sheet strictly below the toolbar at `820×520`, untruncated `Update` action with icon-only Release Notes, single-line Sources rows fitting without scrolling, pixel-locked borderless First-Run Setup, full-window empty canvas fixing the 0-width reading-column collapse, keyboard/VoiceOver-reachable `/onboard` filmstrip tools, `InspectOverlay` Close/Esc/focus restoration, and `Motion.adaptive(_:)` for Reduce Motion.

## v0.2.1 (2026-12-08)

- **Opt-in release updates & 1-click Update & Relaunch (`fatfish.app`):** Fresh installs remain strictly zero-network (`Check automatically` defaults to off). You can check manually anytime from Settings → **Updates**, the menu bar (**Check for updates…**), or the app menu (**Check for Updates…**), or opt in to startup + 24-hour + wake checks via a zero-body `HEAD` redirect check against GitHub Releases. When a newer release is available, **Update & Relaunch** downloads the tarball + `.sha256` from pinned GitHub hosts, verifies SHA-256 with `CryptoKit`, updates both `~/.local/bin/fatfish` and `fatfish.app` atomically, and relaunches.
- **Reliable Screen Recording Quit & Reopen (`fatfish.app`):** Intercepts `kAEQuitApplication`, `⌘Q`, and menu-bar Quit to cleanly dismiss open modal sheets (Settings / New note) before terminating instead of AppKit vetoing quit with an error beep, while still protecting uncommitted `/onboard` drafts. Added **Quit & Reopen** and **Reset Screen Recording** (`tccutil reset ScreenCapture`) recovery controls in Settings → **Permissions**.

## v0.2.0 (2026-12-07)

- **Hardened zero-network enforcement:** Removed the legacy localhost HTTP exception from `scripts/no-network.sh` and `scripts/test-supply-chain.sh`, banning TCP/UDP/IP sockets unconditionally across all Rust sources while keeping local Unix domain sockets allowlisted strictly for `embed_ipc` and `onboard/ipc`.
- **Repository & core cleanup:** Removed retired early spike modules, frozen handoff directories (`assets/`, `contracts/`, `schemas/`, `docs/design/`), obsolete example fixtures, and duplicate shell wrappers, and removed hardcoded paths from `scripts/linux-capture-proof.sh` so the Linux capture proof runs on standard hosts.
- **Automated public CI:** Rewrote `.github/workflows/ci.yml` to run automatically on `push` to `main` and `pull_request` across Ubuntu 24.04 (full offline Rust + guard + script test suite) and macOS 15.
- **Executable CI guards & pruned agent instructions:** Added `scripts/check-docs-and-hygiene.sh` (tested by `scripts/test-hygiene.sh`) and `DesignTokensGuardTests.swift` to mechanically enforce legacy-name hygiene, Markdown link/path integrity, synthetic-only tests, Swift zero-network/WebKit/Keychain & design-token invariants, RPC serialization error propagation, and deterministic headless AppKit menu tests; pruned redundant contributor prose and skills down to minimal root instructions (`AGENTS.md` + `CLAUDE.md`) and updated `README.md` and `SECURITY.md`.

## v0.1.3 (2026-12-07)

- **Resume onboarding across Screen Recording Quit & Reopen:** First-run setup now persists its active step (`permissions` / `sources`) until you click **Start using fatfish**, so macOS quitting and reopening `fatfish.app` after granting Screen Recording returns you straight to Step 2 instead of skipping the rest of onboarding.
- **1-click native Microphone permission:** The Microphone row now shows an **Allow** button when never asked yet, triggering macOS's native system Allow dialog directly instead of opening an empty Microphone System Settings list (falling back to **Open Settings** only if previously denied).
- **Reliable Accessibility drag-and-drop & stale-entry reset:** Stopped pre-inserting an off Accessibility row on **Open Settings**, standardized `Drag app` file-URL drags with `[.copy, .generic]` operations, and added a **Reset Accessibility** action (`tccutil reset Accessibility <bundleID>`) to clear stale ad-hoc TCC entries after updates.

## v0.1.2 (2026-12-07)

- **macOS Dock icon & pinning (`fatfish.app`):** Removed `LSUIElement` so `fatfish.app` shows its desktop icon (`AppIcon.icns`) in the macOS Dock and `Cmd+Tab` switcher and can be pinned with right-click → **Options → Keep in Dock**, while keeping the menu bar fish icon and staying active when the window closes. `--background` and `--snapshot-dir` still stay out of the Dock.
- **LaunchServices registration & installer:** `scripts/install-bin.sh` now registers installed macOS app bundles with `lsregister -f`, bumps `CFBundleVersion` via `$(CURRENT_PROJECT_VERSION)`, supports `FATFISH_APP_DIR`, and directs first-time macOS installs straight to opening `fatfish.app`.

## v0.1.1 (2026-12-07)

- **In-app first-run setup (`fatfish.app`):** Opening `fatfish.app` on an uninitialized Mac now guides you through a 3-step Liquid Glass setup inside the app instead of telling you to run `fatfish init` in a terminal:
  1. **Journal:** explicit **Set up fatfish** button runs `fatfish init --json` (never auto-run at launch; broken existing setups stay on a separate `.journalUnavailable` error).
  2. **Permissions:** drag-and-drop **Drag app** chips for Accessibility and Screen Recording, Microphone link, **Show in Finder**, and 1-second live status polling.
  3. **Sources:** opt-in capture switches (every source starts off) and **Start using fatfish**.

## v0.1.0 (2026-12-07)

- **Encrypted local journal (Format 6):** SQLCipher 4.19.0 encrypted store with owner-only `0600` key file (`~/.config/fatfish/agents.key`, `O_EXCL` + `link(2)` atomic publish, dead-pid temp reaping, macOS Time Machine exclusion), default-deny per-source consent (`fatfish source enable|disable|pause`), and a compile-time no-network guard (`scripts/no-network.sh`).
- **Feeders & capture:** `note`, `git` (`feed-git` + per-repo and `--global` hooks), `shell` (`feed-shell` with secret filtering), `transcript` (Claude Code), `codex`, `cursor`, and explicit front-window + appshot capture (`capture-window`, 4-layer redaction, dHash deduplication, 512 MiB ring eviction) on macOS and Linux (X11/Wayland via `fatfish-walker`).
- **Native macOS 26 SwiftUI app (`fatfish.app`):** Calm timeline + reading column, floating appshot capture HUD, `/onboard` task-explanation companion with desktop orb, drag-and-drop `fatfish.app` permission setup chips with live polling, and double-confirmed forget preview. Zero WebKit.
- **Calibrated local hybrid search:** FTS5 bm25 (with ranked threshold cuts) plus optional local EmbeddingGemma 2 (`int8` 256-dim vectors stored inside SQLCipher) via NuGet ONNX Runtime 1.31.0 (`ORT_DISABLE_TELEMETRY=1`), raw-cosine MAD extreme-value gating + centered-cosine candidate ranking (`1.00` no-answer clean rate on v1 and v2), keyless `embed --worker` with idle exit, and `scripts/fetch-model.sh` / `scripts/vendor-ort.sh`.
- **Agent context & packaging:** `fatfish context` token-budgeted briefs, `fatfish rpc` JSON-lines bridge, Claude Code / Codex plugin (`plugins/fatfish`), and prebuilt release tarballs for `macos-arm64` and `linux-x86_64` (`GLIBC_2.30+`).
