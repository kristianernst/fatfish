# Architecture

fatfish is a local-first, encrypted work journal built around a single Rust core (`fatfish`), a Linux accessibility walker (`fatfish-walker`), and a native macOS 26 SwiftUI app (`fatfish.app`).

```text
  macOS fatfish.app (SwiftUI, zero WebKit) ── stdio JSONL ──► fatfish rpc
  Linux desktop shortcut / CLI             ── subprocess  ──► fatfish-walker ──► fatfish capture-window
  Coding agents (Claude Code, Codex, ...)  ── CLI / skill ──► fatfish context / search / ingest / onboard
                                                                     │
                                              ┌──────────────────────▼──────────────────────┐
                                              │  Rust Engine (src/engine/, src/appshot/)    │
                                              │  Consent · Exclusions · Redaction · Secrets │
                                              └──────────────────────┬──────────────────────┘
                                                                     │
                                              ┌──────────────────────▼──────────────────────┐
                                              │  SQLCipher 4.19.0 Journal (src/journal/)    │
                                              │  AES-256 · FTS5 BM25 · int8 Vectors · Ring  │
                                              └─────────────────────────────────────────────┘
```

## Shipped core architecture

### 1. Encrypted storage & trust boundary (`src/journal/`, `src/storage.rs`)
- **SQLCipher 4.19.0 (Format 6):** Compiled statically from the SHA-256-pinned vendored amalgamation (`vendor/sqlcipher-4.19.0/sqlite3.c` via `build.rs`), using Apple CommonCrypto on macOS and vendored OpenSSL 3.5 LTS on Linux.
- **Key isolation:** 32 random bytes stored in `~/.config/fatfish/agents.key` (`0600` in a `0700` folder, atomic `O_EXCL` + `link(2)` publish, Time Machine excluded on macOS).
- **Single-writer safety:** Advisory `writer.lock` coordinates CLI commands, background git hooks, and `fatfish rpc` without database corruption.
- **Zero-network verification:** Three layered controls guarantee nothing leaves the machine: crate bans in [`deny.toml`](../deny.toml), lexical source + `include_*!` guards in [`scripts/no-network.sh`](../scripts/no-network.sh) (allowing local Unix domain sockets only in `src/journal/embed_ipc.rs` and `src/onboard/ipc.rs`), and Linux `unshare -rn` runtime checks (`scripts/unshare-smoke.sh`, `scripts/ort-no-network.sh`).

### 2. Capture, redaction & consent (`src/engine/`, `src/appshot/`, `walker/`)
- **Default-deny consent (`src/engine/consent.rs`):** Per-source consent (`git`, `notes`, `window`, `shell`, `transcripts`, `codex`, `cursor`) plus `window_images` is persisted in `schema_meta['source_consent']`. Every feeder refuses ingest until explicitly enabled; pausing suspends capture without losing consent.
- **4-layer window redaction:** Window captures pass through app/private-tab exclusions, `AXSecureTextField` suppression and `#080808` pixel masking, per-app extraction (`src/engine/lens.rs`), and `looks_secret` rejection before any byte reaches SQLCipher.
- **Bounded media ring (`src/appshot/ring.rs`):** Unpinned Appshot images are automatically evicted by utility score to stay within a 512 MiB cap; tiled 4×4 `dHash` + AX token-delta helpers (`src/appshot/dhash.rs`) detect visual and textual change.

### 3. Hybrid retrieval (`src/journal/hybrid.rs`, `src/engine/context.rs`)
- **BM25 primary path:** FTS5 `unicode61` with prefix matching and transactional `secure_delete`.
- **Optional dense retrieval:** Pinned EmbeddingGemma 2 (`int8`, 256-dim) via ONNX Runtime 1.31.0 (`ORT_DISABLE_TELEMETRY=1`), fused with BM25 via RRF + query-local MAD extreme-value gating. A keyless `0600` UDS worker (`fatfish embed --worker`) keeps the model warm for queries and exits idle so steady-state RSS drops to 0 MB.
- **Agent briefs:** `fatfish context` packs top-ranked snippets (boosting committed `/onboard` briefs) into a markdown brief within `--budget` tokens.

### 4. Guided `/onboard` briefings (`src/onboard/`, `native/FatfishApp/Sources/FatfishOnboard/`)
- Captures a human-started screen/pointer/on-device-speech walkthrough into an isolated encrypted `hot.db`, segments deterministic scenes, compacts keyframes via submodular selection, exchanges live turns over a `0600` UDS bridge (`src/onboard/ipc.rs`), and commits a validated **Task Brief v1** (`onboard:<slug>`) to the main journal only on human TTY confirmation before crypto-shredding `hot.db`.

### 5. Native macOS app (`native/FatfishApp/`)
- Pure Swift 6 / SwiftUI app targeting macOS 26+ (zero WebKit, verified by `otool -L` in `scripts/build-app.sh`). Communicates with the `fatfish` CLI strictly over stdio JSON-lines (`fatfish rpc`), with a deterministic `--synthetic` mode for tests and visual snapshots.

---

## Planned: Opt-In Automatic All-App Capture & Extensible Adapters

The next architectural milestone turns fatfish from hotkey-only window capture into opt-in, event-driven automatic capture across all desktop apps while making new app and agent adapters drop-in extensions — **with zero SQLite schema migration and zero dynamic code loading**.

### 1. Extensible Adapter & Extension Seams
Dynamic `.dylib`/`.so` plugins conflict with hardened runtimes and the zero-network boundary. Instead, every source normalizes into a single pre-gate `CaptureRecord` feeding the existing consent, exclusion, redaction, and secret pipeline:

- **`WindowAdapter` trait + priority registry:** Replaces the static `lens.rs` app table with scored adapters (`Exact(200)` → `Category(100)` → `UniversalFallbackAdapter = Fallback(10)`). Every desktop app works automatically out of the box; specialized app adapters (e.g., Figma, Finder, Slack, IDEs) enrich or override cleanly and fall through on `None`. Layer-1 exclusions always execute *before* adapter lookup so no adapter can ever rescue an excluded app or private tab. All window adapters emit `Feeder::Window` and tag `adapter.name` inside `envelope_json`.
- **`BatchFeeder` trait:** Unifies `git`, `shell`, `transcript`, `codex`, and `cursor` behind one consent-first runner that verifies `source_hold` before touching disk.
- **Zero-recompile extensions:**
  - *Declarative window profiles* (`~/.config/fatfish/adapters/*.json`, verified `0700`/`0600` owner-only) declare bundle IDs and extraction rules (`Category(150)`) with no scripting engine and no ability to bypass exclusions.
  - *External push adapters* (future browser/IDE/agent exporters) pipe schema-v1 JSON into `fatfish capture` or `fatfish ingest`, passing through the single Rust gate.
- **Canonical exclusion table:** Consolidates the Rust, Linux walker, and Swift Layer-1 denylists into a single shared table verified in CI.

### 2. Event-Driven Automatic Capture Loop (macOS & Linux)
- **Upgrade-safe consent:** Adds a separate `window_auto` key to `source_consent` (default `None` / off) so existing hotkey-only `window` users are never silently enrolled on upgrade. Disabling `window` atomically clears `window_auto` and `window_images`; pausing halts automatic and manual capture immediately while preserving preferences. `fatfish rpc` enforces `window_auto_allowed()` server-side for `trigger: "auto"` requests.
- **Zero busy-polling:**
  - *macOS (`AutoCaptureController`):* `NSWorkspace` app activation + per-front-PID `AXObserver` (attached only after Layer-1 exclusion checks) subscribed strictly to focused-window and title changes — never keystroke taps or `AXValueChanged`.
  - *Linux (`fatfish-walker --watch`):* X11 `_NET_ACTIVE_WINDOW` / `_NET_WM_NAME` property events and Wayland AT-SPI active-window signals.
- **Debounce, backoff & 2-stage dedup:** `1500 ms` trailing focus debounce, `≥ 5 s` same-window cooldown, `15s → 30s → 60s` same-window active refresh, and full sleep at `≥ 60 s` OS idle. A 4-window `Zeroizing` LRU `DedupCache` in `fatfish rpc` runs `evaluate_dedup` (`src/appshot/dhash.rs` — AX token delta + 4×4 tiled `dHash`) so unchanged frames skip with zero DB writes.
- **Fail-closed safety:** Hard stops on screen lock, sleep, fast user switch, focused secure text fields, and active `/onboard` sessions (ambient capture auto-mutes while you explain a task). Silent background operation never pops HUD toasts or writes coverage gaps for excluded/deduped windows.

### 3. Simplified Sources UX (`fatfish.app`)
Both Step 3 of first-run setup and Settings reorganize into two clear groups using existing `DesignTokens` / `Palette` primitives:
- **All apps:** One **Capture all apps** opt-in switch (no per-app toggle clutter) with a nested **Include snapshots** toggle (512 MiB cap), plus a 1-click **Pause / Resume capture** item in the menu bar.
- **Agent & dev adapters:** Individual opt-in switches for Claude Code, Codex, Cursor, Git, Shell, and Notes, alongside the distinct `/onboard` walkthrough action.
