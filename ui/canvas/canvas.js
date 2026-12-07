/* The fatfish design canvas: camera, placement, gestures and saved layout over registry.js.
   Previews live in previews/ and never import this file. One transform write per frame; a pan or a
   zoom never touches preview DOM. */
import { ITEMS } from "./registry.js";
import { wheelOwner } from "./scroll.js";

const KEY = "fatfish.design-canvas";
const VERSION = 1;
const Z_MIN = 0.05;
const Z_MAX = 4;
const BOUND = 1e5;
const PAD = 64;

const clamp = (n, lo, hi) => Math.min(hi, Math.max(lo, n));
const finite = (n, bound = BOUND) => typeof n === "number" && Number.isFinite(n) && Math.abs(n) <= bound;
const root = document.documentElement;
const view = document.getElementById("canvas");
const world = view.querySelector(".cv-world");
const zoomLabel = document.getElementById("cv-zoom");
const status = document.getElementById("cv-status");
const ac = new AbortController();
const on = (target, type, fn, opts = {}) => target.addEventListener(type, fn, { ...opts, signal: ac.signal });

const pos = new Map(ITEMS.map(i => [i.id, [i.x, i.y]]));
const sizes = new Map(ITEMS.map(i => [i.id, [i.w, i.h + 36]]));
const els = new Map();
const dirty = new Set(pos.keys());
let cam = { x: PAD, y: PAD, z: 1 };
let frame = 0;
let saveTimer = 0;
let layer = 1;

// Saved layout: camera, theme, motion and positions for current IDs. Membership, names and sizes
// always come from the registry; anything else in storage is dropped.
function restore() {
    let doc = null;
    try {
        const raw = localStorage.getItem(KEY);
        if (raw && raw.length < 65536) doc = JSON.parse(raw);
    } catch { /* unreadable storage: defaults */ }
    if (!doc || typeof doc !== "object" || doc.v !== VERSION) return false;
    if (doc.theme === "dark" || doc.theme === "light") root.dataset.theme = doc.theme;
    if (doc.motion === "reduce" || doc.motion === "full") root.dataset.motion = doc.motion;
    for (const [id, p] of Object.entries(doc.pos && typeof doc.pos === "object" ? doc.pos : {})) {
        if (pos.has(id) && Array.isArray(p) && finite(p[0]) && finite(p[1])) pos.set(id, [p[0], p[1]]);
    }
    const c = doc.cam;
    if (!c || !finite(c.x) || !finite(c.y) || !finite(c.z, Z_MAX) || c.z < Z_MIN) return false;
    cam = { x: c.x, y: c.y, z: c.z };
    return true;
}

function save() {
    clearTimeout(saveTimer);
    saveTimer = 0;
    const doc = {
        v: VERSION, cam, theme: root.dataset.theme, motion: root.dataset.motion,
        pos: Object.fromEntries([...pos].map(([id, [x, y]]) => [id, [Math.round(x), Math.round(y)]])),
    };
    try { localStorage.setItem(KEY, JSON.stringify(doc)); } catch { /* full or blocked: the canvas still works */ }
}

const saveSoon = () => {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(save, 400);
};

function paint() {
    frame ||= requestAnimationFrame(() => {
        frame = 0;
        world.style.transform = `translate(${cam.x}px, ${cam.y}px) scale(${cam.z})`;
        for (const id of dirty) {
            const [x, y] = pos.get(id);
            els.get(id).style.transform = `translate(${x}px, ${y}px)`;
        }
        dirty.clear();
        zoomLabel.textContent = `${Math.round(cam.z * 100)}%`;
    });
}

function setCam(x, y, z = cam.z) {
    if (!Number.isFinite(x) || !Number.isFinite(y) || !Number.isFinite(z)) return;
    cam = { x: clamp(x, -BOUND, BOUND), y: clamp(y, -BOUND, BOUND), z: clamp(z, Z_MIN, Z_MAX) };
    paint();
    saveSoon();
}

const panBy = (dx, dy) => setCam(cam.x + dx, cam.y + dy);

// The canvas point under (px, py) stays under it.
function zoomAt(px, py, factor) {
    const z = clamp(cam.z * factor, Z_MIN, Z_MAX), k = z / cam.z;
    setCam(px - (px - cam.x) * k, py - (py - cam.y) * k, z);
}

const zoomCenter = factor => zoomAt(innerWidth / 2, innerHeight / 2, factor);
const wheelZoom = dy => Math.exp(-clamp(dy, -40, 40) * 0.01);

function bounds() {
    let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
    for (const [id, [x, y]] of pos) {
        const [w, h] = sizes.get(id);
        x0 = Math.min(x0, x); y0 = Math.min(y0, y);
        x1 = Math.max(x1, x + w); y1 = Math.max(y1, y + h);
    }
    return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

function fit() {
    const b = bounds();
    const z = clamp(Math.min((innerWidth - 2 * PAD) / b.w, (innerHeight - 2 * PAD) / b.h), Z_MIN, 1);
    setCam((innerWidth - b.w * z) / 2 - b.x * z, (innerHeight - b.h * z) / 2 - b.y * z, z);
}

// Reset is 100% at the canvas origin, where Row A starts; fit-all is its own control.
const reset = () => setCam(PAD, PAD, 1);

function moveItem(id, dx, dy) {
    const [x, y] = pos.get(id);
    pos.set(id, [clamp(x + dx, -BOUND, BOUND), clamp(y + dy, -BOUND, BOUND)]);
    dirty.add(id);
    paint();
}

function raise(item) {
    if (item && item.style.zIndex !== String(layer)) item.style.zIndex = String(++layer);
}

async function copyName(button, name) {
    const hint = button.querySelector(".cv-hint");
    const say = text => {
        hint.textContent = text;
        button.classList.add("is-said");
        clearTimeout(button.said);
        button.said = setTimeout(() => {
            button.classList.remove("is-said");
            hint.textContent = "Copy name";
        }, 1400);
    };
    try {
        await navigator.clipboard.writeText(name);
        say("Copied");
        status.textContent = `Copied ${name}`;
    } catch {
        getSelection().selectAllChildren(button.querySelector(".cv-name-text"));
        say("Press ⌘C to copy");
    }
}

const GRIP = '<svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><g fill="currentColor">'
    + '<circle cx="4" cy="2.5" r="1"/><circle cx="8" cy="2.5" r="1"/><circle cx="4" cy="6" r="1"/>'
    + '<circle cx="8" cy="6" r="1"/><circle cx="4" cy="9.5" r="1"/><circle cx="8" cy="9.5" r="1"/></g></svg>';

function mount(item) {
    const el = Object.assign(document.createElement("section"), { className: "cv-item" });
    el.dataset.id = item.id;
    el.setAttribute("aria-label", item.name);
    const handle = Object.assign(document.createElement("button"), { className: "cv-handle", type: "button", innerHTML: GRIP });
    handle.setAttribute("aria-label", `Move ${item.name}`);
    handle.setAttribute("aria-describedby", "cv-move-help");
    const name = Object.assign(document.createElement("button"), { className: "cv-name", type: "button" });
    name.setAttribute("aria-describedby", "cv-copy-help");
    name.append(Object.assign(document.createElement("span"), { className: "cv-name-text", textContent: item.name }),
        Object.assign(document.createElement("span"), { className: "cv-hint", textContent: "Copy name", ariaHidden: "true" }));
    const head = Object.assign(document.createElement("div"), { className: "cv-head" });
    head.append(handle, name);
    const body = Object.assign(document.createElement("div"), { className: "cv-frame" });
    body.style.width = `${item.w}px`;
    body.style.height = `${item.h}px`;
    el.append(head, body);
    world.append(el);
    els.set(item.id, el);

    on(name, "click", () => copyName(name, item.name));
    on(handle, "pointerdown", e => {
        if (e.button !== 0 || drag) return;
        e.preventDefault();
        handle.setPointerCapture(e.pointerId);
        drag = { kind: "move", id: item.id, pointerId: e.pointerId, x: e.clientX, y: e.clientY, moved: 0 };
    });
    on(handle, "keydown", e => {
        const d = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[e.key];
        if (!d) return;
        e.preventDefault();
        e.stopPropagation();
        const step = e.shiftKey ? 64 : 8;
        moveItem(item.id, d[0] * step, d[1] * step);
        saveSoon();
    });
    try {
        item.render(body);
    } catch (err) {
        console.error(item.id, err);
        body.replaceChildren(Object.assign(document.createElement("p"), { className: "cv-failed", textContent: "This preview failed to mount. See the console." }));
    }
}

// Gestures. Exactly one owner per interaction: a pan (empty space, Space + drag, middle drag, one
// finger on empty space), an item move (its handle), or a two-finger pinch.
let drag = null;
let pinch = null;
let space = false;
let swallowClick = false;
const touches = new Map();
const route = wheelOwner(view);

const point = e => ({ x: e.clientX, y: e.clientY });
const isEmpty = target => target === view || target === world;
const armable = el => !el || el === document.body || el === root || el === view;

function pinchFrame() {
    const [a, b] = [...touches.values()];
    return { d: Math.hypot(a.x - b.x, a.y - b.y) || 1, x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
}

on(view, "pointerdown", e => {
    swallowClick = false;
    raise(e.target.closest?.(".cv-item"));
    if (e.pointerType === "touch") touches.set(e.pointerId, point(e));
    if (touches.size === 2) {
        drag = null;
        pinch = pinchFrame();
        swallowClick = true;
        return;
    }
    const explicit = e.button === 1 || (e.button === 0 && space && e.pointerType !== "touch");
    if (drag || !(explicit || (e.button === 0 && isEmpty(e.target)))) return;
    e.preventDefault();
    e.stopPropagation();
    view.setPointerCapture(e.pointerId);
    drag = { kind: "pan", pointerId: e.pointerId, x: e.clientX, y: e.clientY, moved: 0 };
    view.classList.add("is-panning");
}, { capture: true });

on(view, "pointermove", e => {
    if (touches.has(e.pointerId)) touches.set(e.pointerId, point(e));
    if (pinch && touches.size >= 2) {
        const next = pinchFrame();
        panBy(next.x - pinch.x, next.y - pinch.y);
        zoomAt(next.x, next.y, next.d / pinch.d);
        pinch = next;
        return;
    }
    if (!drag || e.pointerId !== drag.pointerId) return;
    const dx = e.clientX - drag.x, dy = e.clientY - drag.y;
    drag.x = e.clientX;
    drag.y = e.clientY;
    drag.moved += Math.abs(dx) + Math.abs(dy);
    if (drag.kind === "pan") panBy(dx, dy);
    else moveItem(drag.id, dx / cam.z, dy / cam.z);
});

function endPointer(e) {
    touches.delete(e.pointerId);
    if (pinch && touches.size < 2) {
        pinch = null;
        save();
    }
    if (!drag || e.pointerId !== drag.pointerId) return;
    // A pan or a move never activates a control, copies a label or follows a link.
    if (drag.moved > 3) swallowClick = true;
    drag = null;
    view.classList.remove("is-panning");
    save();
}

for (const type of ["pointerup", "pointercancel", "lostpointercapture"]) on(view, type, endPointer);
on(view, "click", e => {
    if (!swallowClick) return;
    swallowClick = false;
    e.preventDefault();
    e.stopPropagation();
}, { capture: true });
// Middle drag pans: no autoscroll, and no middle click once it has.
on(view, "mousedown", e => e.button === 1 && e.preventDefault(), { capture: true });
on(view, "auxclick", e => e.button === 1 && e.preventDefault(), { capture: true });

on(view, "wheel", e => {
    const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? innerHeight : 1;
    const dx = e.deltaX * unit, dy = e.deltaY * unit;
    if (e.ctrlKey || e.metaKey) {
        e.preventDefault();
        zoomAt(e.clientX, e.clientY, wheelZoom(dy));
        return;
    }
    if (route(e, dx, dy) === "native") return;
    e.preventDefault();
    panBy(-dx, -dy);
}, { passive: false });

// Safari reports a trackpad pinch as gesture events, not as Ctrl + wheel.
let gestureScale = 1;
on(view, "gesturestart", e => { e.preventDefault(); gestureScale = 1; });
on(view, "gesturechange", e => {
    e.preventDefault();
    zoomAt(e.clientX, e.clientY, e.scale / gestureScale);
    gestureScale = e.scale;
});

// The control iframes forward the wheel they don't scroll (control.js), in their own coordinates.
on(window, "message", e => {
    const m = e.data?.fatfishCanvasWheel;
    if (e.origin !== location.origin || !m) return;
    const frameEl = [...world.querySelectorAll("iframe")].find(f => f.contentWindow === e.source);
    if (!frameEl) return;
    const r = frameEl.getBoundingClientRect(), k = r.width / frameEl.offsetWidth;
    if (m.zoom) zoomAt(r.left + m.x * k, r.top + m.y * k, wheelZoom(m.dy));
    else panBy(-m.dx, -m.dy);
});

function disarm() {
    space = false;
    view.classList.remove("is-space");
}

on(window, "keydown", e => {
    if (e.code === "Space" && (space || (!e.repeat && armable(document.activeElement)))) {
        e.preventDefault();
        space = true;
        view.classList.add("is-space");
        return;
    }
    if (e.target !== view || e.metaKey || e.ctrlKey || e.altKey) return;
    const step = e.shiftKey ? 320 : 80;
    const keys = {
        ArrowLeft: () => panBy(step, 0), ArrowRight: () => panBy(-step, 0),
        ArrowUp: () => panBy(0, step), ArrowDown: () => panBy(0, -step),
        "=": () => zoomCenter(1.25), "+": () => zoomCenter(1.25), "-": () => zoomCenter(0.8),
        0: reset, 1: fit, "!": fit,
    };
    if (!keys[e.key]) return;
    e.preventDefault();
    keys[e.key]();
});
on(window, "keyup", e => e.code === "Space" && disarm());
on(window, "blur", () => {
    disarm();
    touches.clear();
    pinch = null;
});
on(document, "visibilitychange", () => {
    if (!document.hidden) return;
    disarm();
    save();
});

// Keyboard focus that lands off screen pulls the camera to it; the page itself never scrolls.
on(view, "focusin", e => {
    if (e.target === view || !e.target.matches(":focus-visible")) return;
    requestAnimationFrame(() => {
        const r = e.target.getBoundingClientRect(), m = 72;
        const dx = r.left < m ? m - r.left : r.right > innerWidth - m ? Math.max(innerWidth - m - r.right, m - r.left) : 0;
        const dy = r.top < m ? m - r.top : r.bottom > innerHeight - m ? Math.max(innerHeight - m - r.bottom, m - r.top) : 0;
        if (dx || dy) panBy(dx, dy);
    });
});
on(window, "scroll", () => scrollTo(0, 0));

// Fixed controls.
const themeButtons = [...document.querySelectorAll("[data-theme-choice]")];
const motionButton = document.querySelector('[data-act="motion"]');

function sync() {
    for (const b of themeButtons) {
        const on = b.dataset.themeChoice === root.dataset.theme;
        b.setAttribute("aria-checked", String(on));
        b.tabIndex = on ? 0 : -1;
    }
    motionButton.setAttribute("aria-pressed", String(root.dataset.motion === "reduce"));
}

function setTheme(theme) {
    root.dataset.theme = theme;
    sync();
    save();
}

for (const b of themeButtons) {
    on(b, "click", () => setTheme(b.dataset.themeChoice));
    on(b, "keydown", e => {
        if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(e.key)) return;
        e.preventDefault();
        const next = themeButtons[(themeButtons.indexOf(b) + 1) % themeButtons.length];
        setTheme(next.dataset.themeChoice);
        next.focus();
    });
}

const actions = {
    motion: () => {
        root.dataset.motion = root.dataset.motion === "reduce" ? "full" : "reduce";
        sync();
        save();
    },
    "zoom-in": () => zoomCenter(1.25),
    "zoom-out": () => zoomCenter(0.8),
    fit,
    reset,
};
for (const b of document.querySelectorAll("[data-act]")) on(b, "click", () => actions[b.dataset.act]());

// Start: system theme and motion, then whatever was saved, then every registry entry.
root.dataset.theme = matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
root.dataset.motion = matchMedia("(prefers-reduced-motion: reduce)").matches ? "reduce" : "full";
const restored = restore();
sync();
ITEMS.forEach(mount);
const sizer = new ResizeObserver(entries => {
    for (const entry of entries) {
        const box = entry.borderBoxSize[0];
        sizes.set(entry.target.dataset.id, [box.inlineSize, box.blockSize]);
    }
});
els.forEach(el => sizer.observe(el));
paint();
// Fit after layout settles (two frames: styles, then measured sizes).
requestAnimationFrame(() => requestAnimationFrame(() => restored || fit()));

on(window, "pagehide", e => {
    save();
    if (e.persisted) return;
    cancelAnimationFrame(frame);
    sizer.disconnect();
    ac.abort();
});
