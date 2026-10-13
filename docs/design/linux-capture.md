# Linux window capture design note

Ticket: BRA-280. Status: design only. Nothing here is implemented, and this note adds no capture code.

fatfish on Linux today is the CLI only. `docs/scope.md` says it plainly: no window capture on Linux. This note says how Linux can reach parity with the macOS window capture from #225 without weakening default-deny or the privacy fence, and in what order.

## What the Mac does today

The design below copies the Mac's split, so it is worth being exact about it.

| Piece | Where | What it does |
| --- | --- | --- |
| Trigger | `native/App.swift` | Control-Option-Command-F or "Capture front window". Only when pressed, never in the background. |
| Tree walk | `captureTree()` in `native/App.swift` | Front app, focused window, depth-first walk, at most 20,000 nodes. Sets `AXManualAccessibility` so Chromium and Electron build their web tree. Skips its own app. |
| Fence in the walker | `captureTree()` | A node with subrole `AXSecureTextField` never has its value read. Values are cut to their last 1,000,000 characters. |
| Wire format | stdin of `fatfish capture` | `{"v":1,"app":NAME,"bundle":ID,"nodes":[{"depth":0,"role":"AXWindow",...}]}`, flat, document order, with `subrole`, `title`, `description`, `value`, `url`, `selected`, `focused`. |
| Lens | `src/engine/lens.rs` | Picks content by app kind (`APPS`, keyed by bundle id): Page, Terminal, Editor, Document, Chat, Agent, Mail, Finder, Design. Drops `CHROME` and `CONTROLS` roles. Keeps at most 30 KB (`MAX_TEXT`). |
| Secret gate | `looks_secret()` in `src/engine/ingest.rs` | Rejects the whole line (`secret_detected`) on GitHub, Anthropic, OpenAI, Slack, AWS and Google key shapes and PEM private keys. Rejected, never redacted. |
| Storage | the journal | Feeder `window`. `fatfish forget --feeder window` deletes them all. |

The key property: the native walker is dumb and the Rust lens decides. Linux should keep exactly that split, so every rule lives once in `lens.rs` and is tested once.

## 1. Text capture through AT-SPI

AT-SPI2 is the Linux accessibility bus. It is a separate D-Bus bus (found through `org.a11y.Bus` on the session bus), and each app exposes its tree as objects with the `Accessible`, `Text`, `Component`, `Action` and related interfaces. A client reads roles, names, descriptions, states and text over D-Bus. That maps closely onto the AX attributes the Mac walker reads.

| AX field (Mac) | AT-SPI source |
| --- | --- |
| `role` | `Accessible.GetRole` (or `GetRoleName`) |
| `subrole` | no equivalent; use `object-attributes` (for example `xml-roles`, `tag`) where present |
| `title` | `Accessible.Name` |
| `description` | `Accessible.Description` |
| `value` | `Text.GetText(0, -1)` on objects with the `Text` interface; `EditableText` for fields |
| `url` | `Hyperlink`/`Document` attributes (`DocURL`) in browsers |
| `selected` / `focused` | `GetState` bits `SELECTED` / `FOCUSED` |
| secure field | role `PASSWORD_TEXT`, never read |

### What is reachable, by toolkit

| Toolkit | Reachable | Gaps |
| --- | --- | --- |
| GTK 3 | Full tree through ATK's bridge (`at-spi2-atk`), text on labels, entries and text views. | The bridge loads only when accessibility is on (`toolkit-accessibility` gsetting or the bus already running). Custom-drawn widgets expose nothing. |
| GTK 4 | Full tree, built into GTK (no ATK). Good text on `GtkTextView`, labels, entries. | Newer and less exercised. Some list and column views expose rows lazily, so off-screen rows are missing. |
| Qt 5 and 6 | Tree and text through Qt's AT-SPI bridge. | Bridge turns on only when the a11y bus says a client is listening (or `QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1`). Item views and QML can be sparse. |
| Chromium, Chrome, Electron (VS Code, Cursor, Slack, Discord, Obsidian, Notion) | Web content tree with text, headings, links and URLs, once accessibility is on. | Chromium builds its tree only when it sees an AT. Like the Mac's `AXManualAccessibility`, we need a switch: launch flag `--force-renderer-accessibility`, or the bus's `ScreenReaderEnabled`/`IsEnabled` properties being true when the app starts. Electron apps started before that may need a restart. Monaco's text area exposes only the visible region. |
| Firefox | Full web tree and URL. | Same start-time sensitivity, and `GNOME_ACCESSIBILITY=1` may be needed on some sessions. |
| GNOME Terminal, Console, Tilix, Terminator (VTE) | VTE exposes the visible screen as `Text`. | Visible text only, not scrollback. |
| Konsole | Text through Qt. | Visible screen only. |
| xterm, urxvt, Alacritty, kitty, WezTerm, Ghostty, foot | Little or nothing: no AT-SPI, or a bare window with no text. | Real gap. The Terminal lens would get only the title. Do not scrape the PTY or screen; a title-only capture is the honest result. |
| Java (Swing), Tk, games, canvas apps | Java only with the ATK wrapper installed. | Treat as title-only. |

### Gaps that matter for parity

- No guaranteed "on" switch. AT-SPI is opt-in at the session and app level; the capture can only be as good as the running apps' bridges. `fatfish status` should say when the a11y bus is off rather than return a silent empty capture.
- Turning accessibility on is a session-wide side effect (other apps may change behavior, screen-reader hints appear). It must be an explicit, named step for the owner, not something fatfish flips quietly.
- Calls are per-object D-Bus round trips. A 20,000-node walk can take seconds. Use `Cache.GetItems` where the app supports it, a per-call timeout like the Mac's one second, and the same 20,000-node cap.
- Wayland does not restrict AT-SPI, but some sandboxed (Flatpak) apps reach the a11y bus only through the portal-proxied socket. That is normally allowed.

## 2. Active window and focus tracking

The Mac asks for the frontmost app and its focused window. Linux has to answer "which window is in front" separately from "what is in it", and the answer depends on the display server.

### X11

EWMH makes this easy. The root window's `_NET_ACTIVE_WINDOW` property names the active window; on that window, `_NET_WM_PID`, `WM_CLASS`, `_NET_WM_NAME` and `_GTK_APPLICATION_ID` (GTK) or `_KDE_NET_WM_DESKTOP_FILE` (KDE) give the process and app identity. One read at capture time is enough; no event subscription is needed for a press-to-capture design. Any X client can read any other client's properties, which is exactly why capture must stay consent-gated.

Matching the active window to the AT-SPI tree: find the AT-SPI application whose process id is `_NET_WM_PID` (from the application's D-Bus connection credentials), then the frame whose state has `ACTIVE`.

### Wayland

There is no global focus API by design. A normal client cannot learn which other window is active. The options:

| Option | Works on | What it gives | Cost |
| --- | --- | --- | --- |
| AT-SPI `ACTIVE` state | any session with a11y on | The active frame of each a11y app, so the frontmost a11y-enabled window. | Misses apps without a11y. Mostly good enough for capture, since a window with no tree has nothing to capture beyond a title. |
| GNOME Shell extension | GNOME (Mutter) | `global.display.focus_window`, with `get_wm_class()`, `get_gtk_application_id()`, `get_sandboxed_app_id()`, `get_pid()`, `get_title()`, exposed on a private D-Bus name. | The owner has to install and enable an extension. Extension APIs break across GNOME versions. Must reply only to fatfish's own process. |
| KWin script | KDE Plasma 6 | `workspace.activeWindow` with `resourceClass`, `desktopFileName`, `pid`, `caption`; sends to fatfish with `callDBus`. | Loaded through KWin's `Scripting` D-Bus interface; script API changed between Plasma 5 and 6. |
| `wlr-foreign-toplevel-management-unstable-v1` | wlroots compositors (Sway, Hyprland, river, labwc), also Wayfire | Every toplevel's `app_id`, title and `activated` state. | No pid. Not on GNOME or KDE. |
| `ext-foreign-toplevel-list-v1` | newer compositors (Sway, KWin, COSMIC, Mutter recent versions vary) | Toplevel `app_id`, title and an identifier. | No activated state, so no focus by itself. |
| `xdg-desktop-portal` | any session with portals | No focus or window-list API. Screencast and Screenshot give pixels, with a picker, and are out of scope (we capture text, not pixels). `org.freedesktop.portal.GlobalShortcuts` is the useful part: a consented global hotkey for the capture trigger. | GlobalShortcuts is not on every desktop yet (GNOME 48+, KDE 5.27+, Hyprland). |
| XWayland | X11 apps under Wayland | `_NET_ACTIVE_WINDOW` sees only X11 windows. | Wrong answer whenever a native Wayland window is in front. Do not rely on it. |

Recommendation for Wayland: use AT-SPI `ACTIVE` state as the portable baseline, with the compositor helper (GNOME extension, KWin script, wlroots protocol) as an optional precision source for the identity of the front window. When they disagree or nothing is active, capture nothing and say why.

The trigger: on X11, a global key grab (`XGrabKey`) for the same Control-Alt-Super-F chord; on Wayland, the GlobalShortcuts portal, falling back to a plain `fatfish capture-window` command the owner binds in their desktop's own shortcut settings. That fallback works everywhere and needs no special API.

## 3. Reusing the per-app lens rules

The lens should not fork. The Linux walker emits the same wire format, mapping AT-SPI roles onto the AX role names `lens.rs` already knows, and adding a Linux app identity in the `bundle` field.

### Role mapping (walker side)

| AT-SPI role | Emitted role |
| --- | --- |
| `FRAME`, `WINDOW`, `DIALOG` | `AXWindow` |
| `DOCUMENT_WEB`, `DOCUMENT_FRAME` | `AXWebArea` |
| `TEXT`, `ENTRY`, `TERMINAL` | `AXTextArea` / `AXTextField` |
| `LABEL`, `STATIC`, `PARAGRAPH` | `AXStaticText` |
| `HEADING` | `AXHeading` |
| `LINK` | `AXLink` |
| `IMAGE` | `AXImage` |
| `TOOL_BAR`, `MENU_BAR`, `MENU`, `PAGE_TAB_LIST`, `SCROLL_BAR` | `CHROME` roles |
| `PUSH_BUTTON`, `TOGGLE_BUTTON`, `CHECK_BOX`, `RADIO_BUTTON`, `COMBO_BOX`, `SLIDER`, `SPIN_BUTTON` | `CONTROLS` roles |
| `TREE`, `TREE_TABLE`, `LIST` in a side pane | `AXOutline` |
| `LANDMARK` with `xml-roles=navigation` | subrole `AXLandmarkNavigation` |
| `PASSWORD_TEXT` | node kept, value never read |

The mapping is a fixed table in the walker. Its correctness is checked by the goldens in section 7, not by reading real apps.

### App identity

`APPS` keys on macOS bundle ids. On Linux, the most stable id is the desktop-file id (`org.gnome.TextEditor`, `code`, `org.mozilla.firefox`), which is also what Wayland `app_id` and GTK's application id usually are. `WM_CLASS` is the X11 fallback and is less tidy (`Code`, `google-chrome`, `kitty`).

Resolve identity in this order and send the first hit as `bundle`:

1. Flatpak or Snap app id (from the sandbox info or `/proc/<pid>/cgroup`).
2. Wayland `app_id` or `_GTK_APPLICATION_ID` / `_KDE_NET_WM_DESKTOP_FILE`, when it names an installed desktop file.
3. X11 `WM_CLASS` (class part), lowercased.
4. Nothing: the app reads as Page, the default, like an unlisted Mac app.

Then add Linux ids to the existing `APPS` lists, beside the Mac ones, so a rule stays one row:

| Kind | Linux ids to add (examples) |
| --- | --- |
| Page | `google-chrome`, `chromium`, `org.chromium.Chromium`, `firefox`, `org.mozilla.firefox`, `brave-browser`, `microsoft-edge` |
| Terminal | `org.gnome.Terminal`, `org.gnome.Console`, `org.kde.konsole`, `com.mitchellh.ghostty`, `org.wezfurlong.wezterm`, `kitty`, `Alacritty`, `foot`, `xterm` |
| Editor | `code`, `code-oss`, `com.visualstudio.code`, `cursor`, `codium`, `dev.zed.Zed`, `sublime_text` |
| Document | `obsidian`, `md.obsidian.Obsidian`, `notion-app`, `org.gnome.TextEditor`, `org.kde.kate`, `libreoffice-writer`, `org.gnome.Papers`, `org.gnome.Evince`, `okular` |
| Chat | `slack`, `com.slack.Slack`, `discord`, `com.discordapp.Discord`, `org.telegram.desktop`, `signal` |
| Mail | `thunderbird`, `org.mozilla.Thunderbird`, `org.gnome.Evolution` |
| Finder | `org.gnome.Nautilus`, `org.kde.dolphin` |

A few rules lean on Mac-only structure (Finder's last list, Xcode's title). Each Linux id needs one synthetic tree test before it joins a list; an id without a test stays out and reads as Page.

## 4. Default-deny, gated on BRA-277 consent

BRA-277 makes `capture_enabled` track consent instead of stored data, and adds `fatfish source enable|disable|pause|resume <source>` with sources `git`, `notes` and `window`, states `on`, `off` and `paused`, and health `live`, `idle` or `failed`. Linux window capture is the `window` source, the same as the Mac's. No new source name.

| Consent state | Linux behavior |
| --- | --- |
| never enabled (default) | No a11y walk, no focus read, no hotkey registered. `fatfish capture` with a window tree is refused. |
| `on` | Capture runs only on the owner's hotkey or command, one window, once. |
| `paused` | Same as off for capture; the hotkey answers "window capture is paused". Resume brings it back without re-asking. |
| `off` | Hotkey unregistered, helper (extension, script) told to stop replying. |

Pause or disable stops capture immediately. Two checks make that true:

- The CLI checks consent at ingest, so a tree that was in flight when the owner paused is refused, not stored.
- The walker checks consent before it starts and again before it sends, so a long walk that straddles a pause is dropped.

Health: `live` after a capture succeeded with consent on, `idle` when on with nothing captured lately, `failed` when the a11y bus is unreachable or the focus source gave no answer. A failed capture never falls back to something broader.

Enabling the `window` source on Linux does not switch on session accessibility. That is a separate, explained step the owner takes.

## 5. Privacy fence and redaction, at parity with the Mac

Your journal stays on this machine, encrypted with your key. fatfish itself never sends anything over the network.

What you hand an agent with `fatfish context` goes wherever that agent sends it.

The Linux fence is the Mac's fence, with no Linux-only relaxations:

- Same rules. The Linux walker feeds the same `lens.rs`. `CHROME` and `CONTROLS` are dropped, sidebars stay out, and the 30 KB `MAX_TEXT` cut applies.
- Password and secure fields skipped. A `PASSWORD_TEXT` node, or any node with the `PROTECTED`/password object attribute, never has `GetText` called. The walker skips the read, not the lens; the secret never enters fatfish's memory.
- Same denylist. The ingest secret gate (`looks_secret`) is shared code, so a window capture with a key shape is rejected whole on Linux exactly as on the Mac. fatfish's own windows are skipped, as the Mac skips its own app.
- One active window per capture, never the whole desktop, never background windows.
- No pixels, no screenshots, no screencast portal, no keystroke logging, no clipboard.
- Value cap like the Mac's: at most the last 1,000,000 characters of any text object.
- The no-network guard covers the new code. D-Bus and Wayland are local Unix sockets; see section 6 for the one dependency risk.

`fatfish forget --feeder window` deletes Linux captures the same way.

## 6. Candidate crates

Versions and licenses read from crates.io on 2026-10-13. The repo's stance: MIT itself, `deny.toml` allows permissive licenses only (MIT, Apache-2.0, BSD, Zlib and a few more), bans `tokio`, `mio`, `socket2` and network clients (BRA-220), pins exact versions, and has no async runtime and no D-Bus or X11 crate today.

| Crate | Version | License | MSRV | Role | Fit |
| --- | --- | --- | --- | --- | --- |
| `atspi` | 0.30.0 | Apache-2.0 OR MIT | 1.77.2 | Typed AT-SPI2 proxies and events over zbus. | Good. Use proxies only, no event stream. |
| `zbus` | 5.19.0 | MIT | 1.87 | Pure-Rust D-Bus. | Good, with `default-features = false, features = ["async-io", "blocking-api"]`. Its `tokio` feature would trip the BRA-220 ban. |
| `x11rb` | 0.14.0 | MIT OR Apache-2.0 | 1.68 | Pure-Rust X11 protocol (EWMH props, key grab). | Good. The pure-Rust connection avoids linking libxcb. |
| `wayland-client` | 0.31.15 | MIT | 1.71 | Wayland client core. | Good, only for the wlroots path. |
| `wayland-protocols` | 0.32.13 | MIT | 1.86 | `ext-foreign-toplevel-list` and staging protocols. | Optional. |
| `wayland-protocols-wlr` | 0.3.12 | MIT | 1.71 | `wlr-foreign-toplevel-management`. | Optional, wlroots only. |
| `ashpd` | 0.13.13 | MIT | 1.87 | xdg-desktop-portal client (GlobalShortcuts). | Usable with `async-io` and no default features; check that its default runtime is not tokio before adding it. Phase 3 at the earliest. |
| `accesskit` | 0.25.1 | MIT OR Apache-2.0 | 1.87 | Accessibility provider for apps. | Not a fit: it exposes a tree, it does not read other apps. Listed to rule it out. |

All licenses are on the `deny.toml` allow list, and every MSRV is at or under the repo's toolchain (Rust 1.91.1). The cost is the transitive graph: zbus brings `async-io`, `polling`, `event-listener`, `serde_repr`, `zvariant` and `enumflags2`, which is a big jump for a crate that has eight direct dependencies today.

Two risks to settle before code:

- zbus can connect to TCP D-Bus addresses (`tcp:`), so it contains `std::net` use. The source guard scans fatfish's own code, not dependencies, but the promise is about behavior. The walker must connect only to the session and a11y Unix socket addresses it reads itself, and refuse any non-`unix:` address.
- Pinning: each crate goes in with `=` versions like the rest, and `sh scripts/supply-chain.sh` has to pass with the new graph.

Recommendation: `atspi` + `zbus` (blocking API, async-io only, no tokio) + `x11rb` for phase 1 and 2. Add `wayland-client` + `wayland-protocols-wlr` only if wlroots precision is wanted. Hold `ashpd` until GlobalShortcuts matters; the owner-bound `fatfish capture-window` command covers the trigger meanwhile. Put all of them behind a `linux-capture` cargo feature, target-gated to Linux, off by default, so the default CLI build and its no-network evidence do not change.

## 7. Synthetic-only proof plan

No real session, ever. No capture of the owner's desktop, and no capture of a CI or agent box's own session either. Every proof runs in a throwaway display with fixture content.

| Piece | Choice |
| --- | --- |
| X11 display | `Xvfb :99` started by the script, killed at the end |
| Wayland display | headless Weston (`weston --backend=headless`) or headless Sway (`WLR_BACKENDS=headless`), private `XDG_RUNTIME_DIR` |
| Buses | a private `dbus-daemon --session` plus `at-spi-bus-launcher` for that run only, `DBUS_SESSION_BUS_ADDRESS` pointing at it |
| Apps | a small synthetic GTK 4 test window (Python + PyGObject in `tests/` or a script) with fixture text: a heading, paragraphs, a link, a toolbar, buttons, a password entry holding a canary string, a text view holding a fake key shape; and `xterm` running `cat` on a fixture file |
| Home | a temp `HOME`, `XDG_CONFIG_HOME` and `XDG_DATA_HOME` per run; `fatfish init` there, never the real journal |
| Goldens | the walker's emitted JSON and the stored item text, compared byte for byte, with a sums file like `tests/fixtures/bra188/SHA256SUMS` |
| Runner | local scripts only, for example `scripts/linux-capture-proof.sh`; not added to CI (no Actions spend) and not to `check.sh` until it is fast and needs no extra packages |

Cases the goldens must prove:

1. The GTK window's text lands as a window item, headings and link in markdown, toolbar and buttons absent.
2. The password canary never appears in the walker's JSON, the item, or the journal (grep the decrypted output).
3. The fake key in the text view makes ingest reject the capture (`secret_detected`).
4. With `window` off or paused, the hotkey and command store nothing and the walker never touches the a11y bus.
5. Pausing during a walk stores nothing.
6. xterm gives a title-only item (the known gap), not an error and not a screen scrape.
7. On X11, the active window comes from `_NET_ACTIVE_WINDOW`; on headless Sway, from the wlroots protocol; a disagreement captures nothing.
8. The run uses no network: under `unshare -rn`, like the existing `scripts/test-unshare-smoke.sh`.

Lens rules for real Linux apps (VS Code, Slack and so on) get synthetic AT-SPI-shaped trees in `lens.rs` tests, the way the Mac rules do today. Real dumps from real apps wait for Kristian's explicit go.

## 8. Phased plan

X11 first. It has a real, documented focus API (`_NET_ACTIVE_WINDOW`), it runs headless under Xvfb with no compositor quirks, and the AT-SPI text path is the same on both display servers. That lets phase 1 prove the hard part, the walker and the fence, without the Wayland focus problem in the way. Wayland is the default on most current desktops, so it follows straight after rather than waiting.

| Phase | Scope | Exit criteria |
| --- | --- | --- |
| 0. This note | Design, crate check, open questions. | George's review; open questions answered. |
| 1. Walker on X11, synthetic | `linux-capture` feature; AT-SPI walker with the role table, password skip, caps; X11 active window; `fatfish capture-window` command; gated on BRA-277 `window` consent. | Section 7 cases 1 to 6 and 8 pass on Xvfb; `check.sh` exits 0 with the feature off and on; `supply-chain.sh` passes; default build's dependency graph unchanged. |
| 2. Linux app ids in the lens | Identity resolution order; Linux ids added to `APPS` with one synthetic tree test each. | Every added id has a passing test; unlisted ids read as Page. |
| 3. Wayland | AT-SPI `ACTIVE` baseline; optional wlroots foreign-toplevel; GNOME extension and KWin script as separate, opt-in helpers; GlobalShortcuts trigger where present. | Case 7 passes on headless Sway and headless Weston; with no helper, capture still works from the `ACTIVE` state or refuses with a reason. |
| 4. Status and health | `fatfish status` shows a11y bus off, helper missing, `live`/`idle`/`failed`. | Goldens for each state. |
| 5. Real apps | Only with Kristian's explicit go: owner-run dumps from named apps to replace synthetic trees. | Kristian's go recorded on the ticket. |

Windows (UI Automation) is later and out of scope here. The wire format and lens are meant to carry over to it unchanged.

## Open questions for George

1. Is a new D-Bus dependency graph (zbus and friends, about a dozen crates) acceptable behind an off-by-default `linux-capture` feature, or should the walker live in a separate binary like the Mac's Swift probe?
2. zbus can speak TCP D-Bus. Is a runtime check that refuses non-`unix:` bus addresses enough for BRA-220, or do we need a ruling (or a patched feature set) first?
3. "Same denylist": the Mac has no app denylist today, only the secure-field skip, its own-app skip and the ingest secret gate. Should BRA-280 add an explicit app denylist (password managers such as KeePassXC, 1Password, Bitwarden; banking) for both platforms, or keep parity with what exists?
4. Should fatfish ever turn session accessibility on for the owner (with a prompt), or only tell them how?
5. Is a title-only capture for terminals without AT-SPI (kitty, Alacritty, foot) acceptable, or should those be refused?
6. Will we ship or document the GNOME Shell extension and KWin script, given their per-version breakage, or rely on AT-SPI `ACTIVE` plus wlroots only?
7. Does the synthetic proof script join `check.sh` eventually (it needs Xvfb, Weston or Sway, dbus and PyGObject), or stay a separate local gate?
8. Does BRA-277 need a per-platform split of the `window` source (consent on the Mac but not on this Linux machine), or is one `window` consent per journal right, since a journal is per machine?
