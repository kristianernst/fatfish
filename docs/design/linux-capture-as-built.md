# Linux window capture as-built

FAT-6. What main ships today for Linux window capture (PRs #233, #245, #246, #247, #249). The design note in #229 was written before any code and no longer describes main.

## What ships

`fatfish-walker` is a separate Linux binary. `fatfish capture-window` runs it, then feeds the JSON through the same `lens.rs` as the Mac. The core `fatfish` binary does not link D-Bus, X11 or Wayland.

### X11 path

1. Read `_NET_ACTIVE_WINDOW` on the local display (`x11rb`). Refuse a remote `host:N` display.
2. From that window: `_NET_WM_PID`, `_NET_WM_NAME` / `WM_NAME`, `WM_CLASS`, `_GTK_APPLICATION_ID`, `_KDE_NET_WM_DESKTOP_FILE`.
3. Skip fatfish's own window (`WM_CLASS` / instance `fatfish` or `fatfish-walker`).
4. On the a11y bus, find the app whose D-Bus pid matches, then a `FRAME`/`WINDOW`/`DIALOG` that is `ACTIVE` or titled like the X11 window. Sandboxed apps (Flatpak/Snap) match by active frame + title when the bus pid differs.
5. Walk that frame's AT-SPI tree. Cap 20,000 nodes. Batch 32 concurrent node reads.

`--grab` waits for Control-Alt-Super-F (`XGrabKey`), then captures once. X11 only.

### Wayland path

There is no global focus API. When `WAYLAND_DISPLAY` is set or `XDG_SESSION_TYPE=wayland`:

1. Do not use X11 `_NET_ACTIVE_WINDOW` (XWayland would lie).
2. Scan every a11y app for frames with state `ACTIVE`.
3. Exactly one active accessible frame → that is the window in front. None → exit 2, "No window in front has accessibility. Nothing was read." Several active frames from different apps → refuse, "More than one window says it is in front." Within one app, `find_frame` takes the first active frame.
4. `--grab` refuses: bind `fatfish capture-window` to a desktop shortcut instead.

No GNOME Shell extension, KWin script, or wlroots foreign-toplevel. AT-SPI `ACTIVE` only.

### AT-SPI walk

- Roles map to Mac AX names (`AXWindow`, `AXTextArea`, `AXLink`, …) in `walker/src/rules.rs`.
- Password / protected nodes: never call `GetText`. Emit blank with subrole `AXSecureTextField`.
- `Role::Terminal`: the walker stops and returns title-only (`walk` → `title_only`); the lens never sees terminal scrollback. Scrollback is never read.
- Text values: last 1,000,000 characters. U+FFFC embedded-object marks are dropped (Chromium keeps child text; Firefox keeps the de-marked value) (#245).
- Links: `Hyperlink.GetURI`, else an http(s) description (GTK 4.14), else `Document` `DocURL`.
- The walker never turns accessibility on. If it is off, it prints the gsettings how-to and stores nothing.

### App identity and lens

`bundle` resolution order: Flatpak/Snap id → GTK / KDE desktop-file id when that `.desktop` exists → lowercased X11 class. `app` is desktop `Name`, else a11y name, else instance, else class.

`lens.rs` `APPS` keys those ids beside the Mac ones. Unlisted apps read as Page. File managers are not listed, so they read as Page (see differences). Terminals are title-only because the walker drops the tree on a terminal role, not because of the lens. A Document app (gedit) with an empty text area falls back to the whole window, so sidebar labels like "Plain Text" can survive in that case.

### Consent and refusal

`window` source, same as the Mac (BRA-277):

| State | Behaviour |
| --- | --- |
| never enabled / `off` | CLI refuses before starting the walker. "Window capture is off…" Exit 1. |
| `paused` | Same refusal. "Window capture is paused…" |
| `on` | Walk once, then re-check consent before ingest. A pause mid-walk stores nothing. |

Ingest still runs `looks_secret`: a key-shaped capture is rejected whole (`secret_detected`), never stored. fatfish's own window is skipped. Non-`unix:` D-Bus addresses are refused.

### Exit codes

| Walker stderr / case | Walker exit | `capture-window` exit |
| --- | --- | --- |
| Success | 0 | 0 (or 1 if dry-run/ingest rejects / empty text) |
| No focused window (X11) / no accessible window (Wayland) | 2 (`EXIT_NO_WINDOW`) | 1 (2 is reserved for engine errors) |
| Unknown option | 64 | 64 |
| Could not run fatfish-walker (binary missing / spawn failed) | — | 64 (`Fail::Usage`) |
| Other errors (a11y off, tcp bus, chord in use, …) | 1 | 1 |

From a non-terminal stdout (desktop shortcut), Linux also posts a transient notification: captured, nothing captured, or capture off. The window title is not in it (#260).

### `scripts/linux-capture-proof.sh`

Opt-in only (`FATFISH_LINUX_PROOF=1`). Private `Xvfb`, session bus, `at-spi-bus-launcher`, temp `HOME`. `unshare -rn` (no network). Never a real session or journal.

Covers: consent off/paused; tcp bus refused; GTK fixture content (heading, link URL, toolbar/buttons absent, password canary absent); fake key → `secret_detected`; pause during walk; xterm title-only (no screen scrape); optional Wayland headless Sway (grab refused, GTK golden match, weston-terminal in front → accessibility refusal); a11y left off when off; canary/key not searchable. Goldens in `tests/fixtures/linux-capture/`.

## Wayland limits (what the user sees)

| Can | Cannot |
| --- | --- |
| Capture the one window AT-SPI marks active, when a11y is on and that app exposes a tree | Know focus for apps with no accessibility tree |
| Store title-only when the active frame has no readable text (e.g. some terminals) | Use `--grab` / the Control-Alt-Super-F chord |
| Refuse cleanly when none or several windows claim active | Fall back to XWayland `_NET_ACTIVE_WINDOW` (would name the wrong window) |
| | Use GNOME/KWin/wlroots focus helpers (not shipped) |

What the user sees: with `window` on, `fatfish capture-window` either stores the front accessible window or prints why not (a11y off, nothing in front has accessibility, more than one active, capture off/paused). On Wayland they bind that command to a shortcut themselves.

## Real-app checks (FAT-6, this box)

Synthetic content only (lorem files, local HTML, empty folder). Xvfb + private a11y bus. No raw dumps committed.

| App | Version | Lens rule (bundle) | Result | Fix |
| --- | --- | --- | --- | --- |
| gnome-text-editor | 48.3 | Document (`org.gnome.TextEditor`) | Bundle correct; AT-SPI exposed title only, no body text on this box | Finding (toolkit tree empty); no code change |
| gedit | 48.1 | was Page (`org.gnome.gedit`) | Walker got lorem + language-list chrome; Page kept the chrome | Added `org.gnome.gedit` / `gedit` to Document + trimmed synthetic test |
| xterm | 398 | Terminal (`xterm`) | Title-only; screen canary absent | Pass. Title containing the word `xterm` used to go empty via `parts()`; fixed |
| google-chrome-stable | 156.0.8078.47 | was unlisted class `google-chrome-stable` | Title-only; renderer a11y tree never appeared under this headless/no-sandbox run | Added `google-chrome-stable` to Page. Tree gap recorded as finding |
| thunar | 4.20.2 | Page (`thunar`, unlisted as Finder) | Title + a root warning; file names not in the tree | Finding; file managers stay Page per `docs/scope.md` |
| xfce4-terminal | 1.1.4 | was Page (`xfce4-terminal`) | Title-only (terminal role stops the walk) | Added `xfce4-terminal` to Terminal |

Blocked / limited on this box: Debian apt HTTP was broken (installed debs over HTTPS curl); Firefox not installed; Chrome and gnome-text-editor did not expose a full AT-SPI content tree here. Prior FAT-6 cloud-agent transcript was not on this box.

## Differences from #229

1. #229's design doc never landed on main; this as-built is what ships.
2. Wayland is AT-SPI `ACTIVE` only — no wlroots foreign-toplevel, no GNOME/KWin helpers (#249).
3. Terminals with role `Terminal` are title-only even when VTE exposes text; #229 allowed visible VTE text.
4. Linux file managers (Nautilus, Dolphin, Thunar) are not in `APPS` Finder; they read as Page. #229 listed Nautilus/Dolphin under Finder.
5. No app denylist yet (#229 phase 2a).
6. No `fatfish status` a11y/focus health beyond ordinary source health (#229 phase 4).
7. Walker uses concurrent per-node D-Bus reads (batch 32); #229 suggested `Cache.GetItems` and a one-second Mac-like timeout (not shipped as such).
8. U+FFFC handling shipped (#245); #229 did not describe it.
9. Install places `fatfish-walker` beside `fatfish` (#246); #229 assumed the split but not the install path.
10. Linux desktop notification on non-tty capture (#260) is after #229.
11. Consent is checked in the CLI before/after the walk, not inside the walker twice as #229 sketched.
12. Proof script matches #229's opt-in shape; Wayland proof is optional when sway/weston-terminal/wtype exist.
13. `google-chrome-stable`, `gedit` / `org.gnome.gedit`, and `xfce4-terminal` ids were missing until FAT-6 real-app checks.
