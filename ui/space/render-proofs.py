#!/usr/bin/env python3
"""Render the ui/space build proofs (PNG) from the HTML plates in this folder.

Usage:
    python3 ui/space/render-proofs.py OUT_DIR [PROOF ...]

    OUT_DIR  where the PNGs go (created if missing). Pass ui/space/proof to
             overwrite the committed proofs, then update the changed lines in
             ui/space/proof/SHA256SUMS and run sha256sum -c SHA256SUMS there.
    PROOF    optional proof names (for example install-add-note-build) or job
             names (install, install-copy, status, sources, first-run,
             status-context, timeline). With none, every job runs. Only the named
             PNGs are written.

The canonical renderer is headless Chrome or Chromium on Linux (see RENDERING.md
here); the script refuses to run anywhere else. It needs python3 with Pillow, a
local Chrome or Chromium (CHROME=/path/to/chrome overrides the lookup), and the
Inter and Geist Mono fonts installed, as fc-match must resolve them; no font is
fetched. Each job serves this folder on 127.0.0.1 and opens one page in headless
Chrome at the job's fixed viewport, a device scale factor of 1 and no font
hinting. Nothing is fetched from
the network: Chrome's host resolution is mapped to NOTFOUND for every host
except 127.0.0.1 (so Chrome's own background downloads fail too), and page
requests outside the local server are refused. Chrome runs with its profile,
and TMPDIR, in one temp folder that is deleted when the job ends.

Before it measures or captures, a job waits until every iframe (nested ones
too) has loaded its own document, every document's fonts are loaded, every
image has decoded, the page's own ready signal holds, and the layout has been
stable for SETTLE_FRAMES frames, then waits a fixed QUIET_MS. Without the iframe wait, a render under load clipped
frame 1 of first-run.html by 4px. Each PNG is cropped from one viewport
screenshot, so a proof is exactly the element's box on the page.
"""
import base64
import fcntl
import functools
import http.server
import io
import json
import os
import queue
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
# The page fonts. Both must be installed; Chrome never downloads one.
FONTS = ("Inter", "Geist Mono")
SETTLE_FRAMES = 3
QUIET_MS = 250

# Resolves once the page is settled: iframes, fonts, images, the page's ready
# signal, then a stable layout (the same element boxes four frames running).
SETTLE = r"""
async (ready, watch, frames) => {
  const deadline = Date.now() + 30000;
  const frame = () => new Promise(r => requestAnimationFrame(() => r()));
  const docs = () => {
    const out = [];
    const walk = d => {
      out.push(d);
      for (const f of d.querySelectorAll("iframe")) {
        const src = f.getAttribute("src");
        let cd = null;
        try { cd = f.contentDocument; } catch (e) { throw new Error("cross-origin iframe " + src); }
        if (!cd) return out.push(null);
        // A fresh iframe holds about:blank (readyState complete) until its own document arrives.
        if (src && cd.URL !== new URL(src, d.baseURI).href) return out.push(null);
        walk(cd);
      }
    };
    walk(document);
    return out;
  };
  const settled = () => {
    const ds = docs();
    if (ds.includes(null)) return false;
    for (const d of ds) {
      if (d.readyState !== "complete" || !d.fonts || d.fonts.status !== "loaded") return false;
      for (const im of d.images) if (!im.complete || !im.naturalWidth) return false;
    }
    return !!eval(ready);
  };
  const boxes = () => JSON.stringify([...document.querySelectorAll(watch)].map(e => {
    const r = e.getBoundingClientRect();
    return [r.x, r.y, r.width, r.height, getComputedStyle(e).transform];
  }).concat(docs().filter(d => d && d !== document).map(d => [d.URL, d.documentElement.scrollHeight])));
  let last = null, same = 0;
  for (;;) {
    if (Date.now() > deadline) throw new Error("page did not settle in 30s");
    if (!settled()) { same = 0; last = null; await new Promise(r => setTimeout(r, 50)); continue; }
    for (const d of docs()) {
      await d.fonts.ready;
      await Promise.all([...d.images].map(im => im.decode().catch(() => {})));
    }
    await frame();
    const now = boxes();
    same = now === last ? same + 1 : 0;
    last = now;
    if (same >= frames) return true;
  }
}
"""

RECTS = r"""
(sel) => [...document.querySelectorAll(sel)].map(e => {
  const r = e.getBoundingClientRect();
  return { id: e.id || e.closest("[id]").id, x: r.x, y: r.y, w: r.width, h: r.height };
})
"""

# The copy proofs: a copy that works on the desktop frame, a refused one on the narrow frame.
COPY_STATES = r"""
async () => {
  const q = s => document.querySelector(s);
  const tick = () => new Promise(r => setTimeout(r, 50));
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: () => Promise.resolve() } });
  q("#install-download-desktop [data-copy]").click(); await tick();
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: () => Promise.reject(new Error("denied")) } });
  q("#install-download-narrow [data-copy]").click(); await tick();
  q("#install-download-narrow [data-copy]").blur();
  return true;
}
"""

FIRST_RUN_NAMES = {1: "install", 2: "init", 3: "status-exit-codes", 4: "connect-live", 5: "agent-context", 6: "agent-got-back"}
STATUS_CONTEXT_NAMES = {1: "healthy", 2: "journal-missing", 3: "read-only", 4: "feeder-gap", 5: "empty-context", 6: "over-budget"}
STATUS_CONTEXT_LABEL = {**STATUS_CONTEXT_NAMES, 7: "no-feeder"}
STATUS_NAMES = {"status-healthy": "status-overview", "status-healthy-sources": "status-sources", "status-empty": "status-first-run"}

# page, viewport, ready expression, elements to crop, how a crop is named, optional action.
JOBS = {
    "install": dict(page="install.html", size=(1340, 4000), ready='document.querySelector(".install-terms > section")',
                    crop="#install-download-desktop, #install-download-narrow, .install-terms > section",
                    name=lambda r: f"{r['id']}-build"),
    "install-copy": dict(page="install.html", size=(1340, 2000), ready='document.querySelector("[data-copy]")',
                         crop="#install-download-desktop .install-command, #install-download-narrow .install-command",
                         name=lambda r: {"install-download-desktop": "install-copy-copied-build",
                                         "install-download-narrow": "install-copy-failed-build"}[r["id"]],
                         action=COPY_STATES),
    "status": dict(page="status.html", size=(1296, 2600), ready='document.querySelectorAll(".status-cell").length === 10',
                   crop="section.panel", name=lambda r: STATUS_NAMES.get(r["id"], r["id"]) + "-build"),
    "sources": dict(page="sources.html", size=(1500, 12000), ready='document.getElementById("forget-copy-not-removed")',
                    crop=".app-frame", name=lambda r: r["id"].removesuffix("-app") + "-build"),
    "first-run": dict(page="first-run.html", size=(1800, 12000),
                      ready='document.getElementById("first-run-plate").dataset.ready === "true"',
                      crop=".first-cell",
                      name=lambda r: f"{r['id']}-{FIRST_RUN_NAMES[int(r['id'].rsplit('-', 1)[1])]}-build",
                      after=lambda crops: {"first-run-overview": overview([crops[f"first-run-{i}-{n}-build"] for i, n in FIRST_RUN_NAMES.items()])}),
    "status-context": dict(page="status-context.html", size=(1800, 12000),
                           ready='document.getElementById("status-context-plate").dataset.ready === "true"',
                           crop=".first-cell",
                           name=lambda r: f"{r['id']}-{STATUS_CONTEXT_LABEL[int(r['id'].rsplit('-', 1)[1])]}-build",
                           after=lambda crops: {"status-context-overview": overview(
                               [crops[f"status-context-{i}-{n}-build"] for i, n in STATUS_CONTEXT_NAMES.items()])}),
    "timeline": dict(page="timeline.html", size=(9304, 920),
                     ready='[...document.querySelectorAll("iframe")].every(f => f.contentDocument?.documentElement.dataset.plate === "1")',
                     crop="iframe", name=lambda r: f"{r['id']}-build"),
    "postinstall": dict(page="postinstall.html", size=(1860, 16000),
                        ready='document.getElementById("postinstall-plate").dataset.ready === "true"',
                        crop=".app-frame",
                        name=lambda r: "postinstall-" + r["id"].removeprefix("post-").removesuffix("-narrow").replace("-narrow", "")
                        + ("-narrow" if r["id"].endswith("-narrow") else "-desktop") + "-build"),
}


def overview(cells, scale=0.5, gap=24, bg=(8, 8, 8)):
    """Six cells (first-run, status-context) at half size, in flow order, two per row."""
    small = [c.resize((round(c.width * scale), round(c.height * scale)), Image.LANCZOS) for c in cells]
    rows = [small[i:i + 2] for i in range(0, len(small), 2)]
    w = max(sum(c.width for c in row) + gap * (len(row) + 1) for row in rows)
    h = sum(max(c.height for c in row) for row in rows) + gap * (len(rows) + 1)
    out = Image.new("RGB", (w, h), bg)
    y = gap
    for row in rows:
        x = gap
        for c in row:
            out.paste(c, (x, y))
            x += c.width + gap
        y += max(c.height for c in row) + gap
    return out


class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


class Chrome:
    """Headless Chrome driven over the DevTools pipe (fd 3 in, fd 4 out)."""

    def __init__(self, size):
        exe = os.environ.get("CHROME") or next((p for p in map(shutil.which, (
            "google-chrome", "google-chrome-stable", "chromium", "chromium-browser")) if p), None)
        if not exe:
            sys.exit("render-proofs: no Chrome found; set CHROME=/path/to/chrome")
        self.profile = tempfile.mkdtemp(prefix="render-proofs-")
        # --disable-partial-raster: a tile painted before a late DOM insert (status.html fills in after its
        # fetches) is re-rastered whole, so antialiased edges come out the same on every run, even under load.
        # --host-resolver-rules: every host but 127.0.0.1 resolves to NOTFOUND, so Chrome can't reach the
        # network on its own either (it otherwise downloads a model manifest in the background).
        args = ["--headless=new", "--no-sandbox", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=1", "--font-render-hinting=none",
                "--disable-partial-raster", "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1",
                f"--window-size={size[0]},{size[1]}", "--remote-debugging-pipe", "--no-first-run", "--no-default-browser-check",
                "--disable-extensions", "--disable-background-networking", "--disable-component-update", "--disable-sync",
                "--mute-audio", f"--user-data-dir={self.profile}", "about:blank"]
        # Chrome reads commands on fd 3 and writes replies on fd 4. Keep every pipe end at 10 or above
        # (and close-on-exec) so the dup2 onto 3 and 4 can't clobber one of them.
        high = lambda fd: (fcntl.fcntl(fd, fcntl.F_DUPFD_CLOEXEC, 10), os.close(fd))[0]
        to_chrome, self._out = map(high, os.pipe())
        self._in, from_chrome = map(high, os.pipe())
        # Chrome's own temp folders go in the profile, so they are deleted with it. setsid puts Chrome in its
        # own process group, so close() can kill the whole group without touching this script.
        env = {**os.environ, "TMPDIR": self.profile}
        self.pid = os.posix_spawn(exe, [exe, *args], env, setsid=True, file_actions=[
            (os.POSIX_SPAWN_OPEN, 1, os.devnull, os.O_WRONLY, 0),
            (os.POSIX_SPAWN_OPEN, 2, os.devnull, os.O_WRONLY, 0),
            (os.POSIX_SPAWN_DUP2, to_chrome, 3),
            (os.POSIX_SPAWN_DUP2, from_chrome, 4),
        ])
        os.close(to_chrome)
        os.close(from_chrome)
        self._id = 0
        self._lock = threading.Lock()
        self._replies = {}
        self.on_event = None
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        buf = b""
        with os.fdopen(self._in, "rb", buffering=0) as f:
            while chunk := f.read(1 << 16):
                buf += chunk
                while b"\0" in buf:
                    raw, buf = buf.split(b"\0", 1)
                    msg = json.loads(raw)
                    if "id" in msg:
                        self._replies.setdefault(msg["id"], queue.Queue(1)).put(msg)
                    elif self.on_event:
                        self.on_event(msg)

    def send(self, method, params=None, session=None, wait=True):
        with self._lock:
            self._id += 1
            mid = self._id
            self._replies.setdefault(mid, queue.Queue(1))
            msg = {"id": mid, "method": method, "params": params or {}}
            if session:
                msg["sessionId"] = session
            os.write(self._out, json.dumps(msg).encode() + b"\0")
        if not wait:
            return None
        reply = self._replies[mid].get(timeout=60)
        del self._replies[mid]
        if "error" in reply:
            raise RuntimeError(f"{method}: {reply['error']}")
        return reply.get("result", {})

    def close(self):
        try:
            self.send("Browser.close", wait=False)
        except OSError:
            pass
        for _ in range(100):
            if os.waitpid(self.pid, os.WNOHANG)[0]:
                break
            time.sleep(0.1)
        else:
            os.killpg(self.pid, signal.SIGKILL)
            os.waitpid(self.pid, 0)
        os.close(self._out)
        shutil.rmtree(self.profile, ignore_errors=True)


def run_job(job, origin):
    w, h = job["size"]
    chrome = Chrome((w, h))
    try:
        # The startup tab.
        for _ in range(100):
            pages = [t for t in chrome.send("Target.getTargets")["targetInfos"] if t["type"] == "page"]
            if pages:
                break
            time.sleep(0.05)
        else:
            raise RuntimeError("Chrome opened no tab")
        target = pages[0]["targetId"]
        session = chrome.send("Target.attachToTarget", {"targetId": target, "flatten": True})["sessionId"]
        loaded = threading.Event()
        blocked = []

        def on_event(msg):
            method, p = msg.get("method"), msg.get("params", {})
            if method == "Page.loadEventFired":
                loaded.set()
            elif method == "Fetch.requestPaused":
                # Only the local server; anything else is refused before it leaves the box.
                if p["request"]["url"].startswith(origin + "/"):
                    chrome.send("Fetch.continueRequest", {"requestId": p["requestId"]}, session, wait=False)
                else:
                    blocked.append(p["request"]["url"])
                    chrome.send("Fetch.failRequest", {"requestId": p["requestId"], "errorReason": "BlockedByClient"}, session, wait=False)

        chrome.on_event = on_event
        chrome.send("Fetch.enable", {"patterns": [{"urlPattern": "*"}]}, session)
        chrome.send("Page.enable", {}, session)
        chrome.send("Runtime.enable", {}, session)
        # The tab's own viewport is the window less Chrome's frame, so pin it to the job's size.
        chrome.send("Emulation.setDeviceMetricsOverride", {"width": w, "height": h, "deviceScaleFactor": 1, "mobile": False}, session)
        chrome.send("Page.navigate", {"url": f"{origin}/{job['page']}"}, session)
        if not loaded.wait(30):
            raise RuntimeError(f"{job['page']}: no load event in 30s")

        def call(fn, *args):
            res = chrome.send("Runtime.evaluate", {"expression": f"({fn})({', '.join(map(json.dumps, args))})",
                                                   "awaitPromise": True, "returnByValue": True}, session)
            if "exceptionDetails" in res:
                raise RuntimeError(f"{job['page']}: {res['exceptionDetails'].get('exception', {}).get('description') or res['exceptionDetails']}")
            return res["result"].get("value")

        call(SETTLE, job["ready"], job["crop"], SETTLE_FRAMES)
        if job.get("action"):
            call(job["action"])
            call(SETTLE, job["ready"], job["crop"], SETTLE_FRAMES)
        time.sleep(QUIET_MS / 1000)
        rects = call(RECTS, job["crop"])
        if blocked:
            raise RuntimeError(f"{job['page']}: blocked non-local requests: {blocked}")
        shot = chrome.send("Page.captureScreenshot", {"format": "png", "fromSurface": True}, session)
        full = Image.open(io.BytesIO(base64.b64decode(shot["data"]))).convert("RGB")
        if full.size != (w, h):
            raise RuntimeError(f"{job['page']}: screenshot is {full.size}, expected {(w, h)}")
        crops = {}
        for r in rects:
            box = (round(r["x"]), round(r["y"]), round(r["x"] + r["w"]), round(r["y"] + r["h"]))
            if box[0] < 0 or box[1] < 0 or box[2] > w or box[3] > h:
                raise RuntimeError(f"{job['page']}: {r['id']} {box} is outside the {w}x{h} viewport")
            crops[job["name"](r)] = full.crop(box)
        if job.get("after"):
            crops.update(job["after"](crops))
        return crops
    finally:
        chrome.close()


def owner(name):
    """The job that renders a proof name."""
    if name.startswith("install-copy-"):
        return "install-copy"
    for prefix, key in (("postinstall-", "postinstall"), ("install-", "install"), ("status-context-", "status-context"),
                        ("status-", "status"), ("timeline-", "timeline"), ("sources-", "sources"), ("forget-", "sources"), ("first-run-", "first-run")):
        if name.startswith(prefix):
            return key
    return None


def check_host():
    """Linux, with every page font installed."""
    if not sys.platform.startswith("linux"):
        sys.exit("render-proofs: the canonical renderer is headless Chrome on Linux; see ui/space/RENDERING.md")
    for font in FONTS:
        try:
            got = subprocess.run(["fc-match", "-f", "%{family}", font], capture_output=True, text=True, check=True).stdout
        except (OSError, subprocess.CalledProcessError):
            sys.exit("render-proofs: fc-match (fontconfig) is required to check the page fonts")
        if font not in got.split(","):
            sys.exit(f"render-proofs: font {font} is not installed (fc-match gives {got}); see ui/space/RENDERING.md")


def main(argv):
    if not argv or argv[0] in ("-h", "--help"):
        sys.exit(__doc__)
    check_host()
    out, wanted = argv[0], {a.removesuffix(".png") for a in argv[1:]}
    unknown = sorted(n for n in wanted if n not in JOBS and not owner(n))
    if unknown:
        sys.exit(f"render-proofs: unknown proof names: {', '.join(unknown)}")
    os.makedirs(out, exist_ok=True)
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=HERE))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    origin = f"http://127.0.0.1:{server.server_address[1]}"
    written = set()
    try:
        for key, job in JOBS.items():
            if wanted and key not in wanted and not any(owner(n) == key for n in wanted):
                continue
            for name, im in run_job(job, origin).items():
                if wanted and key not in wanted and name not in wanted:
                    continue
                path = os.path.join(out, name + ".png")
                im.save(path)
                written.add(name)
                print(f"{path} {im.width}x{im.height}")
    finally:
        server.shutdown()
        server.server_close()
    missing = sorted(wanted - written - set(JOBS))
    if missing:
        sys.exit(f"render-proofs: no such proofs: {', '.join(missing)}")


if __name__ == "__main__":
    main(sys.argv[1:])
