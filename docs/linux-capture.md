# Linux window capture

Linux front-window capture runs through `fatfish-walker`, a separate Linux-only binary installed beside `fatfish`. `fatfish capture-window` checks consent, spawns `fatfish-walker`, and feeds the returned JSON tree through the same extraction pipeline (`src/engine/lens.rs`) used on macOS. The core `fatfish` binary does not link X11 or Wayland libraries.

## X11 path

1. Read `_NET_ACTIVE_WINDOW` on the local display (`x11rb`). Remote `host:N` displays are refused.
2. Inspect `_NET_WM_PID`, `_NET_WM_NAME` / `WM_NAME`, `WM_CLASS`, `_GTK_APPLICATION_ID`, and `_KDE_NET_WM_DESKTOP_FILE`.
3. Skip fatfish's own window (`WM_CLASS` / instance `fatfish` or `fatfish-walker`).
4. Match the application on the AT-SPI accessibility bus by D-Bus PID, then locate a `FRAME`, `WINDOW`, or `DIALOG` that is `ACTIVE` or matches the X11 title. Sandboxed apps (Flatpak/Snap) fall back to active frame + title matching when bus PIDs differ.
5. Walk the AT-SPI tree concurrently (32 batched node reads, hard cap 20,000 nodes).

Passing `--grab` waits once for `Control-Alt-Super-F` (`XGrabKey`) and captures that window. `--grab` is X11-only.

On X11, `fatfish-walker --with-image` also captures the active window's pixels, applies Layer-1 exclusions and `#080808` redaction masks over password/protected fields before computing the tiled dHash and encoding PNG, and drops pixels completely if secret detection triggers.

## Wayland path

Wayland provides no global focus query. When `WAYLAND_DISPLAY` is set or `XDG_SESSION_TYPE=wayland`:

1. X11 `_NET_ACTIVE_WINDOW` is never consulted (XWayland can report stale focus).
2. `fatfish-walker` scans accessible applications for frames with AT-SPI state `ACTIVE`.
3. Exactly one active accessible frame is captured. Zero active accessible frames exit cleanly without reading anything; multiple active frames across distinct apps refuse rather than guessing.
4. `--grab` is refused — bind `fatfish capture-window` to a keyboard shortcut in your desktop environment settings instead.
5. `--with-image` degrades cleanly to text-only AX (`modality_status.image = "unavailable"`) without triggering interactive portal popups.

No GNOME Shell extension, KWin script, or wlroots foreign-toplevel helper is required or used.

### Wayland capabilities and limits

| Supported | Not supported |
|---|---|
| Capture the single active window exposed via AT-SPI when accessibility is enabled | Detect focus for apps with no AT-SPI accessibility tree |
| Title-only capture when the active frame exposes no readable body text | Global hotkey grab (`--grab` / `Control-Alt-Super-F`) |
| Clean refusal when zero or multiple windows report `ACTIVE` | XWayland `_NET_ACTIVE_WINDOW` fallback |
| Text-only degradation on `--with-image` without portal dialogs | Window pixel capture on Wayland |

## AT-SPI walk and redaction

- Roles map to the shared `AX*` vocabulary (`AXWindow`, `AXTextArea`, `AXLink`, …) in `walker/src/rules.rs` and `walker/src/walk.rs`.
- Password and protected nodes are never read with `GetText`; they emit an empty node with subrole `AXSecureTextField`.
- `Role::Terminal` stops the tree walk and returns title-only so terminal scrollback is never scraped.
- Text values keep up to the last 1,000,000 characters and strip `U+FFFC` embedded-object placeholders.
- Links resolve via `Hyperlink.GetURI`, else an `http(s)` description, else `Document.DocURL`.
- `fatfish-walker` never turns desktop accessibility on automatically. If accessibility is off, it prints the `gsettings` command and stores nothing.

## App identity and extraction rules

Bundle resolution order: Flatpak/Snap ID → GTK/KDE `.desktop` ID (when the `.desktop` file exists) → lowercased `WM_CLASS`. Display name resolves from `.desktop` `Name`, else AT-SPI app name, else X11 instance/class.

Per-app extraction rules in `src/engine/lens.rs` share Linux IDs alongside macOS bundle IDs across browsers, editors, document apps, chat apps, and mail clients. Unlisted apps and Linux file managers read through the general page rule.

## Consent, refusal, and notifications

`capture-window` enforces the `window` source consent state both before starting the walker and again before committing to the journal:

| Consent state | Behaviour |
|---|---|
| Never enabled / `off` | Refuses before launching `fatfish-walker` (exit 1). |
| `paused` | Refuses before launching `fatfish-walker` (exit 1). |
| `enabled` | Walks once, re-checks consent before ingest; pausing mid-walk stores nothing. |

Ingest still runs `looks_secret` over the extracted payload and rejects secret-shaped captures whole (`secret_detected`). Non-`unix:` D-Bus addresses are refused.

When `capture-window` runs from a desktop shortcut (non-terminal stdout), it sends a transient desktop notification indicating whether capture succeeded, skipped, or is off; window titles are never included in notifications.

## Exit codes

| Case | `fatfish-walker` | `fatfish capture-window` |
|---|---|---|
| Captured | `0` | `0` (`1` if dry-run / rejected / empty) |
| No focused or accessible window | `2` | `1` (`2` is reserved for engine errors) |
| Unknown option or missing walker binary | `64` | `64` |
| Other errors (a11y off, non-unix D-Bus, grab conflict) | `1` | `1` |

## Synthetic verification

`FATFISH_LINUX_PROOF=1 sh scripts/check.sh` runs `scripts/linux-capture-proof.sh` inside a private `Xvfb`, session D-Bus, `at-spi-bus-launcher`, temp `HOME`, and `unshare -rn` network namespace (never touching a real desktop session or journal). It verifies consent refusals, non-unix D-Bus refusal, GTK content goldens, password canary suppression, `--with-image` `#080808` mask pixels, secret rejection, mid-walk pause cancellation, `xterm` title-only isolation, accessibility left off when disabled, and optional headless Sway Wayland checks when `sway`, `weston-terminal`, and `wtype` are installed.
