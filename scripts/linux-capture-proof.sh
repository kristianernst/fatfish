#!/bin/sh
# BRA-280 synthetic X11 AT-SPI proof. A private Xvfb, D-Bus and AT-SPI bus,
# a temp home, and fixture windows only. Never a real session or journal.
# check.sh runs this only when FATFISH_LINUX_PROOF=1.
# The capture commands run under unshare -rn (no network).
set -eu
cd "$(dirname "$0")/.."

if [ "$(uname -s)" != Linux ]; then
  echo "linux-capture-proof: Linux only" >&2
  exit 1
fi
for cmd in Xvfb xterm xprop xdotool dbus-daemon dbus-send python3 unshare; do
  if ! command -v "$cmd" >/dev/null 2>&1; then
    echo "linux-capture-proof: missing $cmd" >&2
    exit 1
  fi
done
if [ ! -x /usr/libexec/at-spi-bus-launcher ]; then
  echo "linux-capture-proof: missing /usr/libexec/at-spi-bus-launcher" >&2
  exit 1
fi

# One namespace for the display, the buses and the walker, so peer
# credentials match. unshare -rn drops the network.
if [ "${FATFISH_PROOF_NS:-}" != 1 ]; then
  if ! unshare -rn true >/dev/null 2>&1; then
    echo "linux-capture-proof: unshare -rn unavailable" >&2
    exit 1
  fi
  exec unshare -rn env FATFISH_PROOF_NS=1 CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" \
    PATH="$PATH" HOME="$HOME" sh "$0" "$@"
fi

tmp="$(mktemp -d)"
pids=""
cleanup() {
  for pid in $pids; do
    kill -TERM -"$pid" 2>/dev/null || kill "$pid" 2>/dev/null || true
  done
  rm -rf "$tmp"
}
trap cleanup EXIT

start() {
  name="$1"
  shift
  setsid "$@" >"$tmp/$name.log" 2>&1 &
  pids="$pids $!"
}

export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export HOME="$tmp/home"
export XAUTHORITY="$HOME/.Xauthority"
export XDG_RUNTIME_DIR="$tmp/run"
export XDG_CONFIG_HOME="$tmp/home/.config"
export XDG_DATA_HOME="$tmp/home/.local/share"
export XDG_DATA_DIRS="$tmp/share:/usr/local/share:/usr/share"
export XDG_CACHE_HOME="$tmp/cache"
unset WAYLAND_DISPLAY XDG_SESSION_TYPE
mkdir -p "$HOME" "$XDG_RUNTIME_DIR" "$XDG_DATA_HOME/applications" "$XDG_DATA_DIRS" "$XDG_CACHE_HOME"
chmod 700 "$XDG_RUNTIME_DIR"

display=17
while [ -e "/tmp/.X11-unix/X$display" ]; do
  display=$((display + 1))
done
export DISPLAY=":$display"
start xvfb Xvfb "$DISPLAY" -screen 0 1280x800x24 -nolisten tcp
i=0
while [ ! -e "/tmp/.X11-unix/X$display" ]; do
  i=$((i + 1))
  [ "$i" -lt 50 ] || {
    echo "linux-capture-proof: Xvfb did not start" >&2
    exit 1
  }
  sleep 0.1
done

export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
start dbus dbus-daemon --session --nofork --nopidfile --nosyslog --address="$DBUS_SESSION_BUS_ADDRESS"
i=0
while ! dbus-send --session --dest=org.freedesktop.DBus --type=method_call --print-reply \
  /org/freedesktop/DBus org.freedesktop.DBus.Peer.Ping >/dev/null 2>&1; do
  i=$((i + 1))
  [ "$i" -lt 50 ] || {
    echo "linux-capture-proof: session bus did not start" >&2
    exit 1
  }
  sleep 0.1
done

i=0
while ! xprop -root >/dev/null 2>&1; do
  i=$((i + 1))
  [ "$i" -lt 50 ] || {
    echo "linux-capture-proof: display did not answer" >&2
    cat "$tmp/xvfb.log" >&2 || true
    exit 1
  }
  sleep 0.1
done
start a11y /usr/libexec/at-spi-bus-launcher --launch-immediately --a11y=1
# A call to org.a11y.Bus before the launcher owns it would D-Bus-activate a
# second launcher with accessibility off. Wait for the owner first.
i=0
while ! dbus-send --session --dest=org.freedesktop.DBus --print-reply \
  /org/freedesktop/DBus org.freedesktop.DBus.NameHasOwner \
  string:org.a11y.Bus 2>/dev/null | grep -q 'boolean true'; do
  i=$((i + 1))
  [ "$i" -lt 100 ] || {
    echo "linux-capture-proof: accessibility bus did not start" >&2
    cat "$tmp/a11y.log" >&2 || true
    exit 1
  }
  sleep 0.1
done
i=0
# Get can succeed while IsEnabled is still false. Wait until it is true.
while ! dbus-send --session --dest=org.a11y.Bus --print-reply \
  /org/a11y/bus org.freedesktop.DBus.Properties.Get \
  string:org.a11y.Status string:IsEnabled 2>/dev/null | grep -q 'boolean true'; do
  i=$((i + 1))
  [ "$i" -lt 100 ] || {
    echo "linux-capture-proof: accessibility bus did not start" >&2
    cat "$tmp/a11y.log" >&2 || true
    exit 1
  }
  sleep 0.1
done

cargo build --locked --offline --workspace --bins
target="${CARGO_TARGET_DIR:-target}"
ff="$target/debug/fatfish"
wl="$target/debug/fatfish-walker"
[ -x "$ff" ] && [ -x "$wl" ] || {
  echo "linux-capture-proof: binaries missing" >&2
  exit 1
}

"$ff" init --home "$tmp/ff" >/dev/null
journal="$tmp/ff/agents"
cat >"$XDG_DATA_HOME/applications/org.fatfish.Fixture.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Fixture
Exec=true
EOF
cat >"$XDG_DATA_HOME/applications/xterm.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=xterm
Exec=xterm
EOF

fail() {
  echo "linux-capture-proof: FAIL $*" >&2
  exit 1
}

# Off or paused: the CLI refuses before it starts the walker.
off="$("$ff" capture-window --home "$tmp/ff" 2>"$tmp/off.err" || true)"
[ -z "$off" ] || fail "consent off wrote stdout"
grep -qx 'Window capture is off. Run fatfish source enable window.' "$tmp/off.err" || fail "consent off message"
"$ff" source enable window --home "$tmp/ff" >/dev/null
"$ff" source pause window --home "$tmp/ff" >/dev/null
DBUS_SESSION_BUS_ADDRESS="unix:path=$tmp/no-such-bus" \
  "$ff" capture-window --home "$tmp/ff" >/dev/null 2>"$tmp/paused.err" || true
grep -qx 'Window capture is paused. Run fatfish source resume window.' "$tmp/paused.err" || fail "paused message"
"$ff" source resume window --home "$tmp/ff" >/dev/null
DBUS_SESSION_BUS_ADDRESS="tcp:host=127.0.0.1,port=9" \
  "$wl" >/dev/null 2>"$tmp/tcp.err" || true
grep -qx 'Refusing a bus address that is not a local unix socket.' "$tmp/tcp.err" || fail "tcp bus was not refused"

python="$PWD/tests/fixtures/linux-capture/window.py"
fixture() {
  mode="$1"
  rm -f "$tmp/xid"
  FIXTURE="$mode" FIXTURE_XID="$tmp/xid" setsid python3 "$python" >/dev/null 2>"$tmp/gtk.err" &
  pids="$pids $!"
  i=0
  while [ ! -s "$tmp/xid" ]; do
    i=$((i + 1))
    [ "$i" -lt 50 ] || {
      echo "linux-capture-proof: GTK window did not map" >&2
      cat "$tmp/gtk.err" >&2 || true
      exit 1
    }
    sleep 0.1
  done
}

stop_gtk() {
  for pid in $pids; do
    case "$(ps -p "$pid" -o comm= 2>/dev/null || true)" in
      python3 | python) kill -TERM -"$pid" 2>/dev/null || kill "$pid" 2>/dev/null || true ;;
    esac
  done
  i=0
  while pgrep -P "$$" python3 >/dev/null 2>&1; do
    i=$((i + 1))
    [ "$i" -lt 20 ] || break
    sleep 0.1
  done
}

golden="$PWD/tests/fixtures/linux-capture"
fixture content
"$wl" >"$tmp/gtk.walker.json" 2>"$tmp/gtk.walker.err" || {
  cat "$tmp/gtk.walker.err" >&2
  fail "walker"
}
mkdir -p /opt/cursor/artifacts/linux-proof
cp "$tmp/gtk.walker.json" "$tmp/gtk.walker.err" /opt/cursor/artifacts/linux-proof/ || true
grep -q 'pw-canary-bra280-secret' "$tmp/gtk.walker.json" && {
  echo "--- walker debug ---" >&2
  cat "$tmp/gtk.walker.err" >&2 || true
  fail "password was read"
}
"$ff" capture-window --dry-run --json --home "$tmp/ff" >"$tmp/gtk.dry-run.json" 2>"$tmp/gtk.dry.err"
grep -q 'pw-canary-bra280-secret' "$tmp/gtk.dry-run.json" && fail "password reached dry-run"
grep -q 'Release notes' "$tmp/gtk.dry-run.json" || fail "heading missing"
grep -q 'the note' "$tmp/gtk.dry-run.json" || {
  echo "--- dry-run ---" >&2
  cat "$tmp/gtk.dry-run.json" >&2
  echo "--- walker ---" >&2
  cat "$tmp/gtk.walker.json" >&2
  echo "--- walker debug ---" >&2
  cat "$tmp/gtk.walker.err" >&2 || true
  fail "link missing"
}
grep -q 'https://example.com/note' "$tmp/gtk.dry-run.json" || fail "link url missing"
grep -q 'Save' "$tmp/gtk.dry-run.json" && fail "toolbar was stored"
grep -q 'Close' "$tmp/gtk.dry-run.json" && fail "button was stored"
"$ff" capture-window --home "$tmp/ff" >"$tmp/stored.json"
grep -q '"status":"ok"' "$tmp/stored.json" || fail "content was not stored"
mkdir -p /opt/cursor/artifacts/linux-proof
cp "$tmp/gtk.walker.json" "$tmp/gtk.dry-run.json" /opt/cursor/artifacts/linux-proof/
cmp -s "$tmp/gtk.walker.json" "$golden/gtk.walker.json" || {
  diff -u "$golden/gtk.walker.json" "$tmp/gtk.walker.json" >&2 || true
  fail "gtk walker golden"
}
cmp -s "$tmp/gtk.dry-run.json" "$golden/gtk.dry-run.json" || {
  diff -u "$golden/gtk.dry-run.json" "$tmp/gtk.dry-run.json" >&2 || true
  fail "gtk dry-run golden"
}

# FAT-30: synthetic --with-image proof on the GTK content fixture (contains a
# PasswordEntry with pw-canary-bra280-secret). Runs after golden checks so
# existing goldens stay untouched.
"$wl" --with-image >"$tmp/gtk.image.walker.json" 2>"$tmp/gtk.image.walker.err" || {
  cat "$tmp/gtk.image.walker.err" >&2
  fail "walker --with-image"
}
grep -q 'pw-canary-bra280-secret' "$tmp/gtk.image.walker.json" && fail "password leaked into --with-image JSON"
grep -q 'pw-canary-bra280-secret' "$tmp/gtk.image.walker.err" && fail "password leaked into --with-image stderr"
python3 - "$tmp/gtk.image.walker.json" <<'PY' || fail "walker --with-image validation"
import base64
import json
import struct
import sys
import zlib

with open(sys.argv[1], "r", encoding="utf-8") as fh:
    raw_text = fh.read()
assert "pw-canary-bra280-secret" not in raw_text, "password canary in JSON"
payload = json.loads(raw_text)
assert payload["v"] == 1
assert payload["app"] == "Fixture"
assert payload["bundle"] == "org.fatfish.Fixture"

ms = payload.get("modality_status") or {}
assert ms.get("ax") == "ok", f"unexpected modality_status.ax: {ms!r}"
assert ms.get("image") == "ok", f"unexpected modality_status.image: {ms!r}"

img = payload.get("image")
assert isinstance(img, dict), "missing image payload"
assert img.get("mime_type") == "image/png", f"unexpected mime_type: {img.get('mime_type')!r}"
assert img.get("redacted_rects_count", 0) >= 2, f"expected >=2 redacted rects (hidden entry + password entry): {img!r}"
assert len(img.get("opaque_masks_in_stored_pixels") or []) >= 2

dhash = base64.b64decode(img["tiled_dhash_base64"], validate=True)
assert len(dhash) == 128, f"expected 128-byte dHash, got {len(dhash)}"

png_bytes = base64.b64decode(img["data_base64"], validate=True)
assert b"pw-canary-bra280-secret" not in png_bytes, "password canary in PNG bytes"
assert png_bytes[:8] == b"\x89PNG\r\n\x1a\n", "invalid PNG signature"

pos = 8
ihdr_w = ihdr_h = 0
idat = bytearray()
while pos < len(png_bytes):
    length = struct.unpack(">I", png_bytes[pos:pos + 4])[0]
    ctype = png_bytes[pos + 4:pos + 8]
    chunk = png_bytes[pos + 8:pos + 8 + length]
    pos += 12 + length
    assert ctype in (b"IHDR", b"IDAT", b"IEND"), f"unexpected PNG chunk {ctype!r}"
    if ctype == b"IHDR":
        ihdr_w, ihdr_h, depth, color_type, comp, filt, interlace = struct.unpack(">IIBBBBB", chunk)
        assert (depth, color_type, comp, filt, interlace) == (8, 6, 0, 0, 0)
    elif ctype == b"IDAT":
        idat.extend(chunk)
    elif ctype == b"IEND":
        break

assert ihdr_w == img["width"] and ihdr_h == img["height"], (
    f"PNG dims {ihdr_w}x{ihdr_h} != payload {img['width']}x{img['height']}"
)
assert ihdr_w > 0 and ihdr_h > 0

decompressed = zlib.decompress(bytes(idat))
bpp = 4
stride = ihdr_w * bpp
assert len(decompressed) == ihdr_h * (1 + stride)
pixels = bytearray(ihdr_h * stride)
prev = bytes(stride)
for y in range(ihdr_h):
    ftype = decompressed[y * (1 + stride)]
    row = bytearray(decompressed[y * (1 + stride) + 1:(y + 1) * (1 + stride)])
    if ftype == 1:
        for i in range(bpp, stride):
            row[i] = (row[i] + row[i - bpp]) & 0xff
    elif ftype == 2:
        for i in range(stride):
            row[i] = (row[i] + prev[i]) & 0xff
    elif ftype == 3:
        for i in range(stride):
            a = row[i - bpp] if i >= bpp else 0
            row[i] = (row[i] + ((a + prev[i]) >> 1)) & 0xff
    elif ftype == 4:
        for i in range(stride):
            a = row[i - bpp] if i >= bpp else 0
            b = prev[i]
            c = prev[i - bpp] if i >= bpp else 0
            p = a + b - c
            pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
            pr = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
            row[i] = (row[i] + pr) & 0xff
    elif ftype != 0:
        raise AssertionError(f"unsupported PNG filter {ftype}")
    pixels[y * stride:(y + 1) * stride] = row
    prev = bytes(row)

# Verify a contiguous solid #080808 (RGBA 8,8,8,255) password mask block exists.
mask_px = b"\x08\x08\x08\xff"
solid_rows = 0
max_solid_run = 0
for y in range(ihdr_h):
    row = pixels[y * stride:(y + 1) * stride]
    if mask_px * 16 in row:
        solid_rows += 1
        max_solid_run = max(max_solid_run, solid_rows)
    else:
        solid_rows = 0
assert max_solid_run >= 8, f"expected solid #080808 password box block (>=16x8), got {max_solid_run} rows"
PY
stop_gtk

# A fake key shape is rejected whole. The password canary is still absent.
fixture secret
"$wl" >"$tmp/secret.walker.json"
"$wl" --with-image >"$tmp/secret.image.walker.json" 2>"$tmp/secret.image.walker.err" || fail "secret --with-image walker"
python3 - "$tmp/secret.image.walker.json" <<'PY' || fail "secret --with-image validation"
import json, sys
with open(sys.argv[1], "r", encoding="utf-8") as fh:
    p = json.load(fh)
assert p.get("image") is None, f"secret window must suppress PNG pixels: {p.get('modality_status')!r}"
assert (p.get("modality_status") or {}).get("image") == "secret_detected", f"unexpected status: {p.get('modality_status')!r}"
PY
grep -q 'pw-canary-bra280-secret' "$tmp/secret.walker.json" && fail "password was read beside a key"
grep -q 'AKIAIOSFODNN7EXAMPLE' "$tmp/secret.walker.json" || fail "key never reached the walker"
"$ff" capture-window --home "$tmp/ff" >"$tmp/secret.stored.json" 2>"$tmp/secret.err" || true
grep -q '"status":"rejected"' "$tmp/secret.stored.json" || fail "key was not rejected"
grep -q 'secret_detected' "$tmp/secret.stored.json" || fail "secret_detected missing"
grep -q 'AKIAIOSFODNN7EXAMPLE' "$tmp/secret.stored.json" && fail "rejected capture echoed the key"
stop_gtk

# Pause the window source after the walk, before fatfish ingests.
# FATFISH_WALKER_STALL is a debug-build test hook, not a user setting.
before="$("$ff" recent --json --home "$tmp/ff" | wc -l)"
rm -f "$tmp/stall" "$tmp/stall.done"
fixture content
FATFISH_WALKER_STALL="$tmp/stall" "$ff" capture-window --home "$tmp/ff" >"$tmp/pause.out" 2>"$tmp/pause.err" &
pause_pid=$!
i=0
while [ ! -s "$tmp/stall" ]; do
  i=$((i + 1))
  [ "$i" -lt 100 ] || fail "walker did not reach the consent re-read"
  sleep 0.1
done
"$ff" source pause window --home "$tmp/ff" >/dev/null
: >"$tmp/stall.done"
wait "$pause_pid" || true
grep -qx 'Window capture is paused. Run fatfish source resume window.' "$tmp/pause.err" || fail "pause during walk"
[ ! -s "$tmp/pause.out" ] || fail "pause during walk wrote a capture"
after="$("$ff" recent --json --home "$tmp/ff" | wc -l)"
[ "$before" = "$after" ] || fail "pause during walk stored an item"
stop_gtk
"$ff" source resume window --home "$tmp/ff" >/dev/null

# xterm has no accessibility tree. The capture is the title, not the screen.
# The GTK window stays open behind it, and its active frame is not read.
fixture content
printf 'XTERM-SCREEN-CANARY\n' >"$tmp/screen.txt"
setsid xterm -hold -T "Fixture terminal" -e cat "$tmp/screen.txt" >/dev/null 2>&1 &
pids="$pids $!"
i=0
xid=""
while [ -z "$xid" ]; do
  i=$((i + 1))
  [ "$i" -lt 50 ] || fail "xterm did not map"
  xid="$(xdotool search --name "Fixture terminal" 2>/dev/null | head -n 1 || true)"
  sleep 0.1
done
xprop -root -f _NET_ACTIVE_WINDOW 32c -set _NET_ACTIVE_WINDOW "$xid"
"$wl" >"$tmp/xterm.walker.json"
grep -q 'XTERM-SCREEN-CANARY' "$tmp/xterm.walker.json" && fail "xterm screen was scraped"
"$ff" capture-window --dry-run --json --home "$tmp/ff" >"$tmp/xterm.dry-run.json"
grep -q 'XTERM-SCREEN-CANARY' "$tmp/xterm.dry-run.json" && fail "xterm screen was stored"
grep -q 'Fixture terminal' "$tmp/xterm.dry-run.json" || fail "xterm title missing"
cp "$tmp/xterm.walker.json" "$tmp/xterm.dry-run.json" /opt/cursor/artifacts/linux-proof/ 2>/dev/null || true
cmp -s "$tmp/xterm.walker.json" "$golden/xterm.walker.json" || {
  diff -u "$golden/xterm.walker.json" "$tmp/xterm.walker.json" >&2 || true
  fail "xterm walker golden"
}
cmp -s "$tmp/xterm.dry-run.json" "$golden/xterm.dry-run.json" || {
  diff -u "$golden/xterm.dry-run.json" "$tmp/xterm.dry-run.json" >&2 || true
  fail "xterm dry-run golden"
}
"$ff" capture-window --home "$tmp/ff" >"$tmp/xterm.stored.json"
grep -q '"status":"ok"' "$tmp/xterm.stored.json" || fail "xterm title was not stored"
stop_gtk

# Wayland: a headless Sway, no XWayland. The window in front is the one
# frame AT-SPI calls active, and it reads like the same window on X11.
if command -v sway >/dev/null 2>&1 && command -v weston-terminal >/dev/null 2>&1 &&
  command -v wtype >/dev/null 2>&1; then
  printf 'xwayland disable\noutput HEADLESS-1 resolution 1280x800\n' >"$tmp/sway.conf"
  WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman \
    start sway sway -c "$tmp/sway.conf"
  i=0
  while [ ! -S "$XDG_RUNTIME_DIR/wayland-1" ]; do
    i=$((i + 1))
    [ "$i" -lt 50 ] || fail "sway did not start"
    sleep 0.1
  done
  # A seat with no keyboard never makes a GTK window active. wtype holds a
  # virtual keyboard while it sleeps and types nothing.
  start keyboard env WAYLAND_DISPLAY=wayland-1 wtype -s 600000
  (
    export WAYLAND_DISPLAY=wayland-1 XDG_SESSION_TYPE=wayland GDK_BACKEND=wayland
    unset DISPLAY
    "$wl" --grab >/dev/null 2>"$tmp/wl-grab.err" && fail "grab ran on Wayland"
    grep -q 'The capture chord needs X11.' "$tmp/wl-grab.err" || fail "grab on Wayland message"
    fixture content
    "$wl" >"$tmp/wl.walker.json" 2>"$tmp/wl.walker.err" || {
      cat "$tmp/wl.walker.err" >&2
      fail "wayland walker"
    }
    cmp -s "$tmp/wl.walker.json" "$golden/gtk.walker.json" || {
      diff -u "$golden/gtk.walker.json" "$tmp/wl.walker.json" >&2 || true
      fail "wayland walker golden"
    }
    "$ff" capture-window --dry-run --json --home "$tmp/ff" >"$tmp/wl.dry-run.json"
    cmp -s "$tmp/wl.dry-run.json" "$golden/gtk.dry-run.json" || fail "wayland dry-run golden"
    # FAT-30: Wayland --with-image degrades cleanly without popping a portal dialog.
    "$wl" --with-image >"$tmp/wl.image.walker.json" 2>"$tmp/wl.image.walker.err" || {
      cat "$tmp/wl.image.walker.err" >&2
      fail "wayland walker --with-image"
    }
    python3 - "$tmp/wl.image.walker.json" <<'PY' || fail "wayland --with-image degradation"
import json
import sys

with open(sys.argv[1], "r", encoding="utf-8") as fh:
    payload = json.load(fh)
ms = payload.get("modality_status") or {}
assert ms.get("ax") == "ok", f"unexpected wayland ax status: {ms!r}"
assert ms.get("image") == "unavailable", f"unexpected wayland image status: {ms!r}"
assert payload.get("image") is None, "wayland must not emit image pixels"
assert payload.get("nodes"), "wayland AX nodes must still be returned"
PY
    # A window with no accessibility tree in front: the GTK window behind it is not read.
    setsid weston-terminal >/dev/null 2>&1 &
    weston=$!
    stop_weston() {
      kill -TERM -"$weston" 2>/dev/null || kill "$weston" 2>/dev/null || true
    }
    # fail() exits this subshell, so reap this process group on the way out.
    trap stop_weston EXIT
    i=0
    while "$wl" >/dev/null 2>"$tmp/wl.front.err"; do
      i=$((i + 1))
      [ "$i" -lt 50 ] || fail "the GTK window stayed in front of weston-terminal"
      sleep 0.1
    done
    grep -qx 'No window in front has accessibility. Nothing was read.' "$tmp/wl.front.err" || {
      cat "$tmp/wl.front.err" >&2
      fail "wayland refusal"
    }
    stop_weston
    trap - EXIT
    stop_gtk
  )
else
  echo "linux-capture-proof: Wayland skipped, needs sway, weston-terminal and wtype" >&2
fi

# Off before the chord: the CLI returns without starting the walker.
"$ff" source disable window --home "$tmp/ff" >/dev/null
DBUS_SESSION_BUS_ADDRESS="unix:path=$tmp/no-such-bus" \
  "$ff" capture-window --grab --home "$tmp/ff" >"$tmp/grab.out" 2>"$tmp/grab.err" &
grab_pid=$!
i=0
while kill -0 "$grab_pid" 2>/dev/null; do
  i=$((i + 1))
  [ "$i" -lt 20 ] || fail "grab with consent off did not return"
  sleep 0.2
done
wait "$grab_pid" || true
grep -qx 'Window capture is off. Run fatfish source enable window.' "$tmp/grab.err" || {
  cat "$tmp/grab.err" >&2 || true
  fail "hotkey with consent off"
}
[ ! -s "$tmp/grab.out" ] || fail "hotkey wrote a capture"

# Accessibility stays off when it is off. The walker must not enable it.
export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
dbus-send --session --dest=org.a11y.Bus --print-reply \
  /org/a11y/bus org.freedesktop.DBus.Properties.Set \
  string:org.a11y.Status string:IsEnabled variant:boolean:false >/dev/null
"$wl" >/dev/null 2>"$tmp/a11y.err" || true
grep -q 'Accessibility is off on this machine.' "$tmp/a11y.err" || fail "a11y how-to"
dbus-send --session --dest=org.a11y.Bus --print-reply \
  /org/a11y/bus org.freedesktop.DBus.Properties.Get \
  string:org.a11y.Status string:IsEnabled >"$tmp/a11y.get"
grep -q 'boolean false' "$tmp/a11y.get" || fail "walker enabled accessibility"

# The canary and the key are not in the journal, decrypted or on disk.
"$ff" search --home "$tmp/ff" --json pw-canary-bra280-secret >"$tmp/search-pw.json" || true
[ ! -s "$tmp/search-pw.json" ] || fail "password is searchable"
"$ff" search --home "$tmp/ff" --json AKIAIOSFODNN7EXAMPLE >"$tmp/search-key.json" || true
[ ! -s "$tmp/search-key.json" ] || fail "rejected key is searchable"
if grep -a -q 'pw-canary-bra280-secret' "$journal"/* 2>/dev/null; then
  fail "password bytes are in the journal"
fi
if grep -a -q 'AKIAIOSFODNN7EXAMPLE' "$journal"/* 2>/dev/null; then
  fail "key bytes are in the journal"
fi

(
  cd "$golden"
  sha256sum -c --quiet SHA256SUMS
)
echo "linux-capture-proof: ok"
