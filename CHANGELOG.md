# Changelog

High-level notes for shipped releases.

## v0.4.0-alpha.1 (2026-12-14)

- **Explain a task** suggests related work across recent apps, even when your timeline is filtered. Review the excerpts and choose which ones to add as notes.
- The blue orb can ask a follow-up when you repeat an action or point something out. Review questions refer back to the picture and distinguish unreadable text from an unchanged screen.
- **Ask ChatGPT** can use an eligible ChatGPT plan. Check the editable text and optionally add one picture before sending it to OpenAI. Local questions work without signing in. The helper keeps the session in a private, unencrypted file on your Mac. See [account storage and privacy](SECURITY.md).
- **Save brief** and **Discard** now ask for confirmation on the Mac. **Saved tasks** and the same **Copy link** work after saving. Use `fatfish onboard resume LINK` or MCP `get_item(link=LINK)` on this Mac to resume with a short text brief. Ask for retained pictures individually.
- Capture handles microphone changes, interrupted sharing and Accessibility permission changes. The Mac app defers hidden timeline reads and loads larger walkthrough pictures only on demand.

This alpha is available by explicit download. The default installer and in-app update checks continue to follow stable releases.

## v0.3.5 (2026-12-14)

- Start **Explain a task** from the fish menu or run `/onboard` in your agent. Answer questions by typing, or share a window or selected apps and narrate on your Mac. Recording starts only when you choose to share or turn on the microphone.
- The floating blue orb lets you add notes, read agent questions, pause and finish. The glow fades during privacy holds. Locking your Mac, switching users or putting the display to sleep pauses the walkthrough until you choose **Resume**.
- Review clicks alongside before and after pictures, changes to visible text and the words you spoke. Clarify a step or remove a picture without losing your explanation.
- **Copy link** gives a local agent access through the CLI or MCP. The initial review is text only. An agent can request an individual retained picture by its reference.
- **Save brief…** asks you to check the brief and picture count in Terminal before saving. Raw narration and draft scene notes stay out of the journal.

## v0.3.4 (2026-12-13)

- Click the menu bar fish or right-click the Dock icon to switch capture on or off, pause windows for 30 minutes, capture a window, explain a task or open capture settings.
- New Mac setups preselect all supported sources. **Start capturing** enables window text and screenshots where permitted, shell history, agent chats, Git and notes. Updates preserve your existing settings. Choosing **Enable all** replaces previous app exclusions. Built-in privacy protections still apply.
- The active timeline filter expands in the title bar with the macOS selection color. Permission reminders appear as dismissible notifications with a shortcut to Settings.
- More desktop and web apps keep the current document or latest conversation in focus. Compatible editor chat imports now include additional locations such as Kiro, Positron and Antigravity.
- The CLI supports `fatfish source enable all` and `fatfish source disable all`. Add `--images` when enabling to include screenshots.

## v0.3.3 (2026-12-13)

- Window capture recognizes more editors, browsers, design tools, terminals and workspaces. It handles split panes and slow-loading accessibility trees, and the Mac timeline can use icons from installed apps.
- **Settings → Sources → Additional agents** adds opt-in file imports for Amp, Cline, Continue, VS Code Chat (including Copilot), Droid, legacy Goose, Kilo Code, Pi and Roo Code. These adapters require the Claude Code transcript source. Turning that source on also collects Claude Code history.
- **Notes** can suggest six common Markdown export folders in Documents on request. Choose **Watch** to start syncing a folder.
- **Shell** accepts explicit PowerShell, Nushell, tcsh and ash history files. Automatic history discovery stays unchanged.

See [Optional file imports](README.md#optional-file-imports) for supported formats and limits.

## v0.3.2 (2026-12-12)

- **First-class `Copy link` & `fatfish://` URIs across CLI, MCP, and `fatfish.app` (`src/bin/fatfish/main.rs`, `src/bin/fatfish/mcp.rs`, `fatfish.app`):**
  - Replaced `Send to agent` app-picker menus and buttons across the moment header, Inspect overlay, Lightbox inspector, multi-selection bar, `/onboard` brief header, and Liquid Glass right-click menus with one-click **Copy link** (`⇧⌘L`) emitting canonical `fatfish://item/<id>` and `fatfish://items/<id1>,<id2>` links.
  - Added first-class URI resolution to `fatfish show <fatfish://...>` (positional or `--id`), MCP `get_item(link=...)` / `find_similar_screens(link=...)`, and native MCP resources (`resources/templates/list` + sanitized `resources/read` for `fatfish://item/{id}` and `fatfish://items/{ids}`).
  - Registered the `fatfish://` macOS URL scheme in `fatfish.app` so opening a copied link jumps directly to the targeted moment or capture.
- **Reliable in-app updates, code-signing preservation & existing permission recovery (`scripts/install-bin.sh`, `fatfish.app`):**
  - Preserved the exact previous leaf signing certificate (`certificate leaf = H"<sha1>"`) across in-app tarball upgrades, cleared `com.apple.quarantine` on staged bundles, forwarded full user session env to `install-bin.sh`, and failed closed (`FATFISH_REQUIRE_CODESIGN_PRESERVE=1`) rather than silently downgrading a cert-signed app to ad-hoc.
  - Dropped `open -n` on relaunch (adding a 0.3s settle delay) so updates never leave duplicate `fatfish.app` instances fighting over TCC grants, and surfaced duplicate-bundle warnings in **Settings -> Updates**.
  - Inspected the running bundle's static code signature in **Settings -> Permissions** (zero Keychain calls) and always offered one-click stale-grant **Reset** + **Quit & Reopen** recovery whenever macOS still reports missing capture permissions after an update.

## v0.3.1 (2026-12-12)

- **Git folder scan backfill & one-click MCP agent setup (`src/bin/fatfish/feed_git.rs`, `src/bin/fatfish/mcp.rs`, `fatfish.app`):**
  - Added `fatfish feed-git --scan <dir>...` to discover non-symlink local git repos up to depth 2 (skipping hidden folders, vendor/build directories, and unborn-HEAD repos), backfill their last 30 days of commits with consent enforcement and deduplication, and emit concise text or JSON summary counts.
  - Added `fatfish mcp --print-config` to print the zero-network local stdio `mcpServers.fatfish` JSON configuration without requiring prior journal initialization.
  - Added **Backfill local repos (`Scan folder…`)** under **Settings -> Sources -> Git** and a **Local MCP server (`Copy JSON` / `Claude CLI`)** setup card under **Settings -> Sources -> Agent access**.
- **Interactive `/onboard` recent-context seeding & one-click brief handoff (`fatfish.app`):**
  - Made `/onboard`'s **Recent** sidebar interactive (up to 8 recent moments in a compact scroll view): clicking any moment seeds a sanitized, user-confirmed context sentence directly into the live `TaskBrief` without duplicating entries.
  - Added one-click **Copy brief** and **Send to agent** controls right in `/onboard`'s `BriefColumn` header whenever confirmed brief sentences exist, reusing the native Liquid Glass `SendToAgentPopoverMenu` and on-device `ContextEgressSanitizer`.
- **Per-app auto-capture exclusions, 30-minute pause & opt-in Obsidian vault suggestions (`fatfish.app`):**
  - Added user-managed per-app auto-capture exclusions persisted in `UserDefaults`, surfaced as **Exclude `<App>` from auto-capture** / **Allow `<App>` in auto-capture** in window capture right-click menus and removable items under **Settings -> Sources -> Windows -> Auto-capture**.
  - Added timed **Pause 30m** / **Resume** controls for passive window auto-capture in both **Settings -> Sources -> Windows** and the toolbar **Sources** Liquid Glass dropdown, skipping AX inspection completely while paused.
  - Added read-only `ObsidianVaultDiscovery` (parsing local `obsidian.json` metadata only outside synthetic mode, never reading vault files or auto-watching) to offer one-click **Watch** suggestions for unwatched local Obsidian vaults under **Settings -> Sources -> Notes**.

## v0.3.0 (2026-12-12)

- **Native zero-network MCP stdio server & shared Rust egress sanitizer (`src/engine/egress.rs`, `src/bin/fatfish/mcp.rs`):**
  - Added `fatfish mcp`, a zero-network, stdio-only JSON-RPC 2.0 Model Context Protocol server exposing 6 local tools (`recall_context`, `search_memory`, `recent_activity`, `get_item`, `find_similar_screens`, `save_note`), reusing the warm zeroizing `ReaderCache` / `LineReader` / `BackgroundEmbed` / `ViewSweeper` infrastructure and honoring user consent and fail-closed secret gates.
  - Added a std-only on-device egress sanitizer (`src/engine/egress.rs`) that collapses near-duplicate lines, scrubs credentials/tokens/PEM keys/JWTs/HTTP auth/URL credentials/KV secrets, and de-identifies home paths (`/Users/<name>` -> `~`), emails (`[EMAIL_1]`), non-loopback IPs, Luhn payment cards, and international phones. Enabled by default in `fatfish mcp` and opt-in on the CLI via `fatfish context --sanitize` and `fatfish show --sanitize` (plus `fatfish context --has-image`).
- **Richer Mac daily-work collection & `/onboard` context (`src/bin/fatfish/feed`, `src/bin/fatfish/onboard`, `fatfish.app`):**
  - Added opt-in calm **Auto-capture active windows** (default OFF, toggled under Settings -> Sources -> Windows and in the toolbar Sources dropdown) with `AutoCapturePolicy` + `AutoCaptureMonitor`: 2.5s app-switch settle dwell, 30s active-tab poll, 8s global floor, 120s same-window cooldown, 60s refusal backoff, 60s idle pause, screen-lock / display-sleep pause, and Layer-1 app/private-window exclusion checks before touching Accessibility or ScreenCaptureKit.
  - Added opt-in local collectors for **Gemini CLI** (`~/.gemini/{tmp,history}/*/chats/session-*.json`) and **OpenCode** (`$XDG_DATA_HOME/opencode/storage/message/...` + `part/...`) capturing user prompts and plain-text assistant replies (`Gemini:` / `OpenCode:`), plus `fatfish feed-sync --list-adapters` and opt-in adapter toggles (Gemini CLI, OpenCode, Aider) in Settings -> Sources -> Agents.
  - Added **Watched folders** (`Add folder…` / remove) under Settings -> Sources -> Notes for one-click Obsidian vault and local Markdown folder syncing.
  - Expanded `fatfish onboard start` initial journal context from 2h/6 lines to sanitized 24h/16 lines (`budget: 800`) and increased `/onboard` sidebar recent moments to up to 6.
- **Chronological coding-agent threads & multi-select moment handoff (`fatfish.app`):**
  - Ordered multi-turn coding-agent conversations (Claude Code, Codex, Cursor, Gemini CLI, OpenCode) chronologically oldest-to-newest in `ReadingColumnView` with a subtle `Thread` pill and `You` vs agent speaker badges.
  - Added `⌘`-click multi-select and `⇧`-click range selection in the timeline sidebar with a floating native macOS 26 Liquid Glass action bar (`N moments · Copy context · Send to agent · Clear`) that combines, chronologically orders, deduplicates, and sanitizes all selected moments in one click.

## v0.2.9 (2026-12-12)

- **Full coding-agent conversations & on-device egress sanitization (`src/bin/fatfish/feed`, `src/engine/moments.rs`, `fatfish.app`):**
  - Captured plain-text assistant replies across **Claude Code**, **Codex**, and **Cursor** (capped at 4 KiB per reply and prefixed `Claude:` / `Codex:` / `Cursor:`), while continuing to skip `thinking`/`reasoning`, `tool_use`/`tool_result`, `function_call`/`function_call_output`, subagents, injected-only sessions, and secrets via the fail-closed scanner. Bumped parser cache revisions so the last 30 days of assistant replies backfill cleanly on sync without altering existing user-prompt refs.
  - Kept human prompts prioritized over assistant replies when titling timeline moments and added speaker-aware reply styling in the reading column.
  - Added on-device egress sanitization (`ContextEgressSanitizer`) on `Send to agent` and `Copy context` handoffs: collapses near-duplicate lines and items, scrubs API keys/JWTs/PEM blocks/credential assignments, normalizes `/Users/<name>` paths to `~`, and de-identifies emails (`[EMAIL_1]`), non-loopback IPs, Luhn payment cards, and international phone numbers with redaction-count feedback in the toast.
- **Full-page detail view beside live sidebar & right-aligned icon header toolbar (`fatfish.app`):**
  - Opened **Lightbox** and **Inspect** full-page inside the right detail column alongside the live, clickable sidebar (instead of dimming and covering the whole window), with a native macOS 26 Liquid Glass circular `(×)` close button on the top-right and clickable item icons / expand buttons to jump straight into full-page view.
  - Moved all header toolbar controls to the right side as clean icon buttons with hover indication and status badge dots (including an icon-only Sources trigger with live/attention indicator).
  - Added one-click **Copy context** and **Send to agent** (Sidekicks companion mark) buttons on the moment header, Inspect header, and Lightbox header.

## v0.2.8 (2026-12-12)

- **Surface-aware Liquid Glass right-click menus (`fatfish.app`):**
  - Split right-click menus by the exact surface under the pointer (`CaptureMenuSurface`: `.image`, `.text`, `.card`, `.similarHit`) so clicking an image shows only image actions (**Copy image**, **Save image as…**, conditional **Copy text from image** when OCR text exists, **Open in lightbox** on thumbnails), **Send to agent**, app filter/open, and **Forget capture…** without generic text, Markdown, or item ID clutter.
  - Added dedicated text-scoped right-click menus on reading-column text bodies, `InspectOverlay` text, and the Lightbox right text pane (including **Copy text from image** first when right-clicking **Seen in the picture**).
  - Bound each Lightbox **Looks like** similar capture card to its own right-click menu targeting that specific capture.
  - Folded secondary copy formats on capture card headers and timeline moments into a compact cascading **Copy >** submenu and tightened vertical alignment for non-searchable submenus.

## v0.2.7 (2026-12-11)

- **First-class Liquid Glass right-click menus, capture screenshot actions & toolbar Sources dropdown (`fatfish.app`):**
  - Added native macOS 26 Liquid Glass dropdown panels (`GlassStyle.menu` and `.submenu` inside `GlassEffectContainer`), smart window-edge clamping with automatic submenu left-flip (`MenuPlacement`), and zero-interference secondary-click handling (`SecondaryClickOverlay`) so right-click works smoothly across the timeline, reading column, and Lightbox without disturbing left-click, scroll, hover, or text selection.
  - Added right-click context menus on timeline moments with **Open in lightbox / Inspect text**, cascading searchable multi-select **Filter by app** (with official true-color / live macOS app icons, monochrome checkboxes, and an active filter pill in `ScopeBar`), **Search scope**, **Capture source** toggles, **Copy screenshot**, **Copy text**, **Copy as Markdown**, **Open app**, **New note**, **Explain this moment**, and 2-step confirmed **Forget moment**.
  - Added right-click context menus on captures and screenshots (both in the reading column and inside Lightbox) with **Copy screenshot** (full-resolution PNG + TIFF to pasteboard, unlinking temporary view files immediately), **Save screenshot as…** (`NSSavePanel` with sanitized `.png` filename), **Open in lightbox**, **Inspect full text**, **Copy text**, **Copy visible screen text** (OCR), **Copy as Markdown**, **Copy item ID**, **Send to agent**, **Filter by app**, **Open app**, and 2-step confirmed **Forget capture**, plus `⇧⌘C` inside Lightbox to copy screenshots directly.
  - Added **Send to agent** (`⇧A`) using the Sidekicks companion agent mark (`AgentCompanionMark`) on both moment and capture right-click menus, resolving running and installed coding agents (Claude, Codex, Cursor, T3 Code, Antigravity, Gemini, Conductor, VS Code, Zed, Ghostty, Warp, iTerm) to copy structured paste-ready context briefs + `fatfish show` recall commands and focus the chosen agent cleanly.
  - Added a toolbar **Sources** Liquid Glass dropdown showing live source count, searchable `Workspace` and `Coding agents` toggles with official brand icons and status dots, quick capture actions, and a quiet Liquid Glass confirmation toast.

## v0.2.6 (2026-12-11)

- **macOS Accessibility permission persistence, live detection & recovery (`fatfish.app`, `scripts/install-bin.sh`, `scripts/build-app.sh`):**
  - Updated `scripts/install-bin.sh` and `scripts/build-app.sh` to resolve unambiguous 40-hex SHA-1 signing hashes (preventing ambiguous-cert failures when expired and valid certs share a CN) and fall back to valid `Developer ID Application` or `Apple Development` identities on ad-hoc installs/updates so macOS TCC keeps Accessibility, Screen Recording, and Microphone permissions across updates.
  - Subscribed to macOS's `com.apple.accessibility.api` distributed notification, added short follow-up permission checks on app activate/wake/TCC events, polled while the toolbar permission attention banner is visible, and refreshed permissions after window capture so Accessibility state updates in real time.
  - Checked `tccutil reset` exit status with a bounded 5 s timeout in `PermissionProbe`: re-prompts via `AXIsProcessTrustedWithOptions` when reset succeeds, and shows explicit `−` removal guidance when macOS blocks non-root reset of system `TCC.db`.
  - Added duplicate `fatfish.app` detection across `~/Applications` and `/Applications`, a direct `Reset` button for ad-hoc builds in Settings → Permissions, and `Ask macOS to Add fatfish` plus `Quit & Reopen` in the Accessibility troubleshoot menu.

## v0.2.5 (2026-12-11)

- **Official true-color app icons, collapsible raw text & resizable sidebar (`fatfish.app`):**
  - Added canonical supported-app lookup (`SupportedApps.swift`) covering every macOS bundle ID and coding agent in `src/engine/lens.rs` plus all feeders, upgraded LaunchServices Retina 64×64 `.app` icon resolution in `SecureImageLoader` and `MediaCache`, and bundled 42 authentic full-color brand icons (`AppIcons/`) for Chrome, Claude, OpenAI Codex, Cursor, Git, Figma, Linear, VS Code, Ghostty, Zed, Obsidian, Notion, Slack, Safari, Firefox, Arc, Discord, Gemini, Antigravity, and more (with native SF Symbols for generic sources and distinct per-feeder icon stacking).
  - Collapsed long/raw item bodies (`> 4` lines, `> 280` chars, or `## Visible screen text` blocks) behind a calm semi-visible gradient fade in `ReadingColumnView` with click-to-expand (`Show full text` / `Show less`), keeping short notes inline without clutter.
  - Lightened sidebar row and day-header typography (regular `13 pt` secondary ink at rest, medium primary ink only on selection, `11 pt` medium day headers) and added a divider-free draggable sidebar resize seam (`290`–`440 pt`, double-click to reset to `320 pt`, persisted in `UserDefaults`).
- **On-device Apple Vision OCR, user image notes & fail-closed secret gates (`fatfish.app`, `src/appshot`, `src/onboard`):**
  - Added canonical white-flattened sRGB `RedactedBitmap` (`<= 1568 px`, `#080808` masks painted before OCR/PNG/dHash, in-place `memset_s` scrubbing via `ScrubbedData`), bit-for-bit Swift `TiledDhash`, and on-device macOS Vision OCR rev 3 (`VNRecognizeTextRequest`, ~`108 ms` p50 warm on `1568x1045`, background Neural Engine warm-up at launch, headless `fatfish.app --ocr-stdin` CLI mode).
  - Added structured OCR wire ingest (`src/appshot/ocr.rs`) with pre- and post-filter wrapped-secret scanning (2–4 line sliding windows, split auth headers, junk/low-confidence/AX-dedup adjacency checks), icon-glyph filtering, raw-AX sidebar deduplication, fail-closed `ocr_required` (missing or non-`ok` OCR drops pixels to text-only), and a zero-decode stripped PNG validator with slice-by-8 IEEE CRC-32 (`3.17 MiB` `prepare_appshot` `15.05 ms` -> `1.999 ms`, **7.5× faster**).
  - Added `fatfish ingest --feeder note --image <FILE|->` with write-side `Feeder::Note` image envelopes (30-day pinned retention, Format 6 zero-DDL, backward compatible with `v0.2.4`), white alpha flattening, full metadata stripping, and validated `--ocr-stdin` subprocess execution (`FATFISH_OCR_PROVIDER` override, `lstat`/owner/mode checks, process-group kill on timeout).
  - Added Quick Note drag-and-drop, `⌘V` image paste, and file picker backed by `ImageNormalizer` (EXIF/GPS/IPTC/ICC stripping via ImageIO thumbnail decode, `lstat`/`O_NOFOLLOW`/32 MiB/33M px bomb guards, Vision OCR, and `ScrubbedData` scrubbing) plus opt-in, default-OFF on-device Quick Note voice dictation (**Settings → Sources → Voice dictation in New Note**, reusing `OnboardSpeechCapture` with zero audio written anywhere).
  - Added rate-limited (`<= 1 / 1.5 s`) keyframe Vision OCR in `/onboard` on exact `RedactedBitmap` pixels, fail-closed on attempted keyframe OCR/encode failure, taint-window purge of neighboring frames on OCR secret hits, folding under `## Visible screen text`, and `ocr_text` on `fatfish onboard frames --json`.
  - Evaluated pure-Rust `image-webp 0.2.5` against the `>= 3.0×` compression gate on a 10-image `1568x1045` UI corpus (`examples/bench-appshot.rs`); honestly rejected it and stayed on lossless stripped PNG (`+0` crates).
- **Visual similarity search, `Pictures` filter & zoomable multimodal Lightbox (`src/engine/similar.rs`, `src/journal/visual.rs`, `fatfish.app`):**
  - Added `fatfish similar --id ID [--limit N] [--max-distance D] [--since T] [--json]` and warm RPC `"similar"` over 128-byte `tiled_dhash` with empirically calibrated thresholds (`NEAR_DUPLICATE_DISTANCE = 0.02`, `DEFAULT_SIMILAR_DISTANCE = 0.22`; `2.52 ms` sequential / `6.96 ms` joined at 10,000 encrypted rows, 30-day hash survival past 7-day image eviction).
  - Wired submodular visual near-duplicate collapse into `context` packing and `near_duplicate_of` tagging onto `capture --image` and hydrated `moments`.
  - Added the `Pictures` scope chip (`--has-image` / `has_image: true`), near-duplicate disclosure stacking in `ReadingColumnView`, divider-free `LightboxView` + `ZoomableImageView` (1–8× zoom/pan, `⌘F` find with separate `"From the app"` / `"Note"` and `"Seen in the picture"` cards, on-demand Vision highlight boxes, clickable `"Looks like"` visual similarity strip), and Quick Note / Pictures / Lightbox snapshot & QA plates.
- **Agent multimodal recall, isolated ephemeral app views & 15-minute views TTL (`context`, `show`, `search`, `recent`, `rpc`, `SKILL.md`):**
  - Added `fatfish context ... --with-images [--max-images N]` (`1..=8`, default `3`), materializing owner-only (`0600`) Time-Machine-excluded view files in `<cache>/views/` and appending `  image: <abs_path> (<w>x<h>, <mime>)` beneath pictured bullets while strictly accounting for image-line bytes inside the `budget * 4` cap (leaving text-only `context` byte-identical).
  - Extended `fatfish show --id A --id B --image` to materialize 1–8 retained images in caller order as JSONL or TTY blocks (keeping `--out PATH` single-ID only and preserving single-ID output byte-for-byte).
  - Wired `--has-image` (`Filter.images_only` and RPC `"has_image": true`) across `recent`, `search` (BM25 + typo fallback), and hybrid vector scoring so only observations with live retained images are returned.
  - Isolated `fatfish rpc` `"show_image"` onto per-request ephemeral files (`<id>-rpc-<pid>-<nonce>.<ext>`) inside `<cache>/views/` so `fatfish.app`'s decode-and-unlink never removes CLI/agent 15-minute view files (`<id>.<ext>`), while `forget --id` and the symlink-safe 15-minute TTL sweep (`VIEW_TTL_SECS = 900`, including future `mtime`s + `O_NOFOLLOW` reuse refresh) clean up both.
- **Streaming feeder sync engine, universal collectors & forget tombstones (`src/bin/fatfish/feed/`, `src/journal`, `fatfish.app`):**
  - Added `fatfish feed-sync` and warm RPC `"sync"` 250 ms resumable slices backed by the HMAC-authenticated `feed-stat.v1` cache (zero plaintext paths/timestamps on disk; steady clean ticks `400 ms` -> `0.60 ms` in RPC with 0 subprocess spawns and 0 SQLite writer opens, streaming 256 KiB JSONL reader capping cold backfill RSS at `14.70 MiB`).
  - Added `fish` shell history ingestion, opt-in watched Markdown folders (`fatfish feed-markdown <dir> [--watch|--unwatch|--list]` with heading splitting, `-2`/`-3` revision tracking via persisted `mdhead` pointers, and encrypted `schema_meta['feed_roots']`), and default-OFF opt-in Aider `.aider.input.history` support (`schema_meta['agent_adapters']`).
  - Added keyed forget tombstones in `schema_meta` (30-day for timed feeders; permanent for untimed `note` and `shell`, plus keyed normalized Markdown body tombstones so forgotten Markdown sections stay buried across file renames and heading edits) and monotonic `feed_epoch` invalidation.
- **Stack-profiled performance, privacy parity & reliability hardening (`src/journal`, `src/engine`, `src/appshot`, `fatfish.app`, `walker`):**
  - Enabled `temp._ff_vocab` on read-only connections (eliminating 95.8% CPU `typo::load_vocab_fallback` full FTS scans: `1.581 ms` -> `0.204 ms`), added a 4 MiB WAL soft checkpoint, single-pass `Reads::recent_moments_with_items`, fast transient views without `fsync` (`9.82 ms` -> `0.87 ms`), stat-keyed `GlobalHookCache` in `rpc status` (`9.44 ms` -> `0.091 ms`), and indexed `forget --id` previews.
  - Synchronized Rust `src/appshot/redact.rs` with `WindowExclusion.swift` (with mechanical parity tests), expanded `lens.rs` modern app archetypes, fixed Linux `walker` reading `$XDG_RUNTIME_DIR/bus`, fixed `MediaCache` permanent thumbnail hiding and `FatfishTransport` cancel-kill, made `WindowCaptureBridge.selectWindowIndex` fail closed, introduced CoW-free `ScrubbedData` pixel zeroization, hardened vendor script SHA-256 verification order, and parallelized `scripts/check.sh` (~`1.9×` faster).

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
