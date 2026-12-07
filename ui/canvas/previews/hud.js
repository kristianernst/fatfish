/* Row E: the floating appshot HUD over a synthetic desktop. Glass is the HUD's alone; the windows
   under it are pictures. Every state is said in words a person uses, never a result code. */
import { esc, html, glyph, appIcon, desktop, thumb, fades, reduced } from "./shared.js";

export const FIGMA = { kind: "figma", title: "Checkout redesign — payment step", x: 56, y: 52, w: 620, h: 420, z: 3 };
const RFC = { kind: "rfc", title: "RFC 0042: Brief objects", x: 404, y: 84, w: 500, h: 360, z: 1 };
const TERM = { kind: "ghostty", title: "lens — cargo test", x: 560, y: 320, w: 360, h: 220, z: 2 };
const SECRET = { ...TERM, id: "secret", title: "checkout-web — zsh", body: '<div class="ws ws-term"><pre><b>$</b> export API_TOKEN=<span class="wt-secret">tk_example_not_a_real_token</span>\n<b>$</b> pnpm dev\n  ready on localhost:5173</pre></div>' };
const PASSWORDS = { kind: "passwords", title: "Passwords", x: 470, y: 150, w: 360, h: 260, z: 1 };

const saved = (app, title) => `<i class="dot" aria-label="Saved"></i>${appIcon(app, 20)}<span class="hud-text fade-end">${esc(title)}</span><span class="hud-sep"></span><button class="hud-act" type="button" data-act="undo">Undo</button><button class="hud-act" type="button" data-act="mask">Mask</button>`;

// Five outcomes of one capture. Icons carry which kind; the words say what happened.
export const OUTCOMES = {
    saved: { front: "figma", label: "Saved", markup: saved("figma", FIGMA.title) },
    "no-text": { front: "figma", label: "No text", markup: `${glyph("textOff", 16)}<span class="hud-text">No text in window</span><span class="hud-sep"></span><button class="hud-act" type="button" data-act="undo">Undo</button>` },
    secret: { front: "secret", label: "Secret", markup: `${glyph("shield", 16)}<span class="hud-text">Left out: looked like a secret</span>` },
    private: { front: "passwords", label: "Not shareable", markup: `${appIcon("passwords", 20)}<span class="hud-text">Not shareable</span>` },
    permission: { front: "figma", label: "Screen Recording off", markup: `${glyph("record", 16)}<span class="hud-text">Allow Screen Recording</span><span class="hud-sep"></span><button class="hud-act is-strong" type="button" data-act="settings">Open Settings</button>` },
};

/* The capsule. Its glass is a leaf behind the words whose width springs to the new content, so
   one state morphs into the next instead of swapping; the words crossfade through a 2px blur. */
export function capsule(host) {
    const el = html('<div class="hud" role="status" aria-live="polite"><span class="hud-glass glass"></span><span class="hud-stage"></span></div>');
    host.append(el);
    const glassEl = el.querySelector(".hud-glass"), stage = el.querySelector(".hud-stage");
    let timer = 0;
    const stop = () => clearTimeout(timer);
    const api = {
        el,
        shown: false,
        show(markup, { linger = 0 } = {}) {
            const next = html(`<span class="hud-row">${markup}</span>`);
            for (const old of [...stage.children]) {
                old.classList.remove("is-on");
                setTimeout(() => old.remove(), 160);
            }
            stage.append(next);
            fades(next);
            el.classList.toggle("is-cold", !api.shown);
            glassEl.style.width = `${next.offsetWidth}px`;
            el.style.setProperty("--w", `${next.offsetWidth}px`);
            api.shown = true;
            requestAnimationFrame(() => {
                el.classList.add("is-in");
                el.classList.remove("is-cold");
                next.classList.add("is-on");
            });
            stop();
            if (linger) timer = setTimeout(api.hide, linger);
            el.linger = linger;
        },
        hide() {
            stop();
            api.shown = false;
            el.classList.remove("is-in");
        },
    };
    // Reading it holds it: the timer pauses under the pointer and restarts on leave.
    el.addEventListener("pointerenter", stop);
    el.addEventListener("pointerleave", () => { if (api.shown && el.linger) timer = setTimeout(api.hide, el.linger); });
    return api;
}

// The capture flash: one quick veil over the window, as the system's screenshot does. Not under
// reduced motion (a brightness jump).
export function flash(winEl) {
    if (reduced()) return;
    const veil = html('<i class="flash"></i>');
    winEl.append(veil);
    veil.animate([{ opacity: 0 }, { opacity: 0.32, offset: 0.25 }, { opacity: 0 }], { duration: 260, easing: "ease-out" }).onfinish = () => veil.remove();
}

// Mask mode: drag rectangles over the window; each is #080808, pixels that were never kept.
function maskMode(winEl, hud, done) {
    const body = winEl.querySelector(".dk-body");
    const layer = html('<div class="mask-layer" aria-label="Drag over what to hide"></div>');
    body.append(layer);
    hud.show(`${glyph("mask", 16)}<span class="hud-text">Drag over what to hide</span><span class="hud-sep"></span><button class="hud-act is-strong" type="button" data-act="done">Done</button>`);
    const at = e => {
        const r = layer.getBoundingClientRect(), k = r.width / layer.offsetWidth;
        return [(e.clientX - r.left) / k, (e.clientY - r.top) / k];
    };
    layer.addEventListener("pointerdown", e => {
        if (e.button !== 0) return;
        e.preventDefault();
        layer.setPointerCapture(e.pointerId);
        const [x0, y0] = at(e);
        const rect = html('<i class="mask-rect"></i>');
        layer.before(rect);
        const draw = ev => {
            const [x, y] = at(ev);
            Object.assign(rect.style, { left: `${Math.min(x, x0)}px`, top: `${Math.min(y, y0)}px`, width: `${Math.abs(x - x0)}px`, height: `${Math.abs(y - y0)}px` });
        };
        const up = () => {
            layer.removeEventListener("pointermove", draw);
            if (rect.offsetWidth < 4 || rect.offsetHeight < 4) rect.remove();
        };
        layer.addEventListener("pointermove", draw);
        layer.addEventListener("pointerup", up, { once: true });
        layer.addEventListener("pointercancel", up, { once: true });
    });
    return () => {
        layer.remove();
        const masks = [...body.querySelectorAll(".mask-rect")].map(r => [r.offsetLeft / body.offsetWidth, r.offsetTop / body.offsetHeight, r.offsetWidth / body.offsetWidth, r.offsetHeight / body.offsetHeight]);
        done(masks);
    };
}

function stageDesk(frame, windows, extra = "") {
    const root = html(`<div class="fx-desk">${desktop(windows)}${extra}<button class="fx-replay" type="button">${glyph("replay", 14)}Replay</button></div>`);
    frame.append(root);
    return { root, dk: root.querySelector(".dk"), front: () => root.querySelector('[data-win="figma"]') };
}

function wireActions(hud, winEl, after = () => {}) {
    let finish = null;
    hud.el.addEventListener("click", e => {
        const act = e.target.closest("[data-act]")?.dataset.act;
        if (act === "undo") hud.show(`${glyph("undo", 16)}<span class="hud-text">Removed from the journal</span>`, { linger: 1600 });
        if (act === "mask") finish = maskMode(winEl, hud, masks => after(masks));
        if (act === "settings") hud.show(`${glyph("gear", 16)}<span class="hud-text">System Settings opened</span>`, { linger: 1600 });
        if (act === "done" && finish) {
            finish();
            finish = null;
            hud.show(`<i class="dot"></i>${glyph("mask", 16)}<span class="hud-text">Saved with the masked part left out</span>`, { linger: 2400 });
        }
    });
}

// E1: a capsule centred under the menu bar.
export function mountTopHud(frame) {
    const { root, dk, front } = stageDesk(frame, [RFC, TERM, FIGMA]);
    const hud = capsule(dk);
    hud.el.classList.add("is-top");
    hud.show(OUTCOMES.saved.markup);
    wireActions(hud, front());
    root.querySelector(".fx-replay").addEventListener("click", () => {
        hud.hide();
        setTimeout(() => {
            flash(front());
            hud.show(OUTCOMES.saved.markup, { linger: 4000 });
        }, reduced() ? 0 : 180);
    });
}

// E2: a thumbnail in the corner, the way a screenshot lands. Hover for Undo and Mask; fling it
// right to put it away (a quick flick is enough; a drag left meets growing resistance).
export function mountCornerHud(frame) {
    const { root, dk, front } = stageDesk(frame, [RFC, TERM, FIGMA]);
    const card = html(`<div class="corner is-in" role="status" aria-label="Appshot saved: ${esc(FIGMA.title)}"><div class="corner-shot">${thumb("figma", 224)}</div>
        <div class="corner-acts"><button class="fx-pill glass" type="button" data-act="undo">Undo</button><button class="fx-pill glass" type="button" data-act="mask">Mask</button></div></div>`);
    dk.append(card);
    const hud = capsule(dk);
    hud.el.classList.add("is-top");
    let timer = 0;
    const leave = () => { card.classList.remove("is-in"); card.style.transform = ""; };
    const arrive = () => {
        card.style.transform = "";
        card.classList.add("is-in");
        clearTimeout(timer);
        timer = setTimeout(leave, 5000);
    };
    card.addEventListener("pointerenter", () => clearTimeout(timer));
    card.addEventListener("pointerleave", () => { if (card.classList.contains("is-in")) timer = setTimeout(leave, 5000); });

    let drag = null;
    card.addEventListener("pointerdown", e => {
        if (e.button !== 0 || e.target.closest("button")) return;
        card.setPointerCapture(e.pointerId);
        drag = { x: e.clientX, t: performance.now(), dx: 0, k: card.getBoundingClientRect().width / card.offsetWidth };
        card.classList.add("is-dragging");
    });
    card.addEventListener("pointermove", e => {
        if (!drag) return;
        const raw = (e.clientX - drag.x) / drag.k;
        drag.dx = raw >= 0 ? raw : raw * 0.2;
        card.style.transform = `translateX(${drag.dx}px)`;
    });
    const release = () => {
        if (!drag) return;
        const velocity = drag.dx / (performance.now() - drag.t);
        card.classList.remove("is-dragging");
        if (drag.dx > 96 || velocity > 0.11) leave();
        else card.style.transform = "";
        drag = null;
    };
    card.addEventListener("pointerup", release);
    card.addEventListener("pointercancel", release);

    card.addEventListener("click", e => {
        const act = e.target.closest("[data-act]")?.dataset.act;
        if (act === "undo") leave();
        if (act !== "mask") return;
        leave();
        const finish = maskMode(front(), hud, masks => {
            const inner = card.querySelector(".thumb-in .ws");
            inner.querySelectorAll(".mask-rect").forEach(r => r.remove());
            for (const [x, y, w, h] of masks) inner.append(Object.assign(html('<i class="mask-rect"></i>'), { style: `left:${x * 100}%;top:${y * 100}%;width:${w * 100}%;height:${h * 100}%` }));
            hud.hide();
            arrive();
        });
        hud.el.addEventListener("click", function done(ev) {
            if (ev.target.closest('[data-act="done"]')) { hud.el.removeEventListener("click", done); finish(); }
        });
    });
    root.querySelector(".fx-replay").addEventListener("click", () => {
        leave();
        setTimeout(() => { flash(front()); arrive(); }, reduced() ? 0 : 220);
    });
}

// E3: one capsule, five outcomes. The switcher below is the exploration's, not the product's.
export function mountHudStates(frame) {
    const keys = Object.keys(OUTCOMES);
    const seg = keys.map((k, i) => `<button class="fx-seg-b" type="button" role="radio" aria-checked="${i === 0}" tabindex="${i ? -1 : 0}" data-k="${k}">${OUTCOMES[k].label}</button>`).join("");
    const { root, dk } = stageDesk(frame, [RFC, SECRET, PASSWORDS, FIGMA], `<div class="fx-seg" role="radiogroup" aria-label="Capture outcome">${seg}</div>`);
    root.classList.add("has-seg");
    const hud = capsule(dk);
    hud.el.classList.add("is-top");
    const buttons = [...root.querySelectorAll(".fx-seg-b")];
    let layer = 10;
    const pick = k => {
        for (const b of buttons) {
            b.setAttribute("aria-checked", String(b.dataset.k === k));
            b.tabIndex = b.dataset.k === k ? 0 : -1;
        }
        const front = dk.querySelector(`[data-win="${OUTCOMES[k].front}"]`);
        front.style.zIndex = String(++layer);
        // Lost permission is the one outcome the menu-bar fish carries too: it needs the person.
        dk.querySelector(".dk-bar .fish").className = `fish is-${k === "permission" ? "attention" : "live"}`;
        hud.show(OUTCOMES[k].markup);
    };
    for (const b of buttons) {
        b.addEventListener("click", () => pick(b.dataset.k));
        b.addEventListener("keydown", e => {
            const d = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
            if (!d) return;
            e.preventDefault();
            const next = buttons[(buttons.indexOf(b) + d + buttons.length) % buttons.length];
            next.focus();
            pick(next.dataset.k);
        });
    }
    wireActions(hud, dk.querySelector('[data-win="figma"]'));
    pick("saved");
    root.querySelector(".fx-replay").addEventListener("click", () => {
        const k = buttons.find(b => b.getAttribute("aria-checked") === "true").dataset.k;
        hud.hide();
        setTimeout(() => { flash(dk.querySelector(`[data-win="${OUTCOMES[k].front}"]`)); hud.show(OUTCOMES[k].markup); }, reduced() ? 0 : 180);
    });
}

