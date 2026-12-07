/* Row F: the /onboard companion ("Explain a task…"). One living object, the brief, grows from a
   guess at the last two hours (quiet ink) into what the person confirmed (full ink). The reading
   card is solid; only the control rail under it is glass. */
import { BRIEF, CONTEXT_COMMAND, CONTEXT_OUTPUT } from "../data.js";
import { esc, html, glyph, appIcon, desktop, thumb, local, fades, reduced, fish } from "./shared.js";
import { capsule, flash } from "./hud.js";

const Q = BRIEF.questions;
const EV = BRIEF.evidence;
const AGENT = '<div class="ws ws-term"><pre><span class="q">~/code/checkout-web</span>\n<b>›</b> /onboard<span class="caret"></span></pre></div>';
const CONTEXT = `<div class="ws ws-term is-context"><pre><b>$</b> ${esc(CONTEXT_COMMAND)}\n${CONTEXT_OUTPUT.map(esc).join("\n")}</pre></div>`;
const WINDOWS = [
    { id: "rfc", kind: "rfc", title: "RFC 0042: Brief objects", x: 330, y: 70, w: 520, h: 380, z: 1 },
    { id: "lens", kind: "cursor", title: "lens.rs — fatfish", x: 470, y: 440, w: 350, h: 250, z: 1 },
    { id: "figma", kind: "figma", title: "Checkout redesign — payment step", x: 40, y: 48, w: 720, h: 470, z: 3 },
    { id: "term", kind: "ghostty", title: "checkout-web — agent", x: 72, y: 486, w: 440, h: 220, z: 2, body: AGENT },
];

const fresh = () => ({ open: true, q: 0, shared: [], sure: [], texts: {}, draft: "", committed: false });

function sentence(s, st) {
    if (s.source === "you" && !st.sure.includes(s.id)) return "";
    const sure = st.sure.includes(s.id);
    return `<span class="cmp-s${sure ? " is-sure" : ""}${st.ink?.includes(s.id) ? " is-new" : ""}" data-id="${s.id}" data-source="${s.source}" contenteditable="plaintext-only" spellcheck="false" role="textbox" aria-label="${sure ? "Confirmed" : "Guessed"}: ${esc(st.texts[s.id] ?? s.text)}">${esc(st.texts[s.id] ?? s.text)}</span>`;
}

function evidence(st) {
    return Object.entries(EV).map(([id, e]) => st.shared.includes(id)
        ? `<button class="ev is-shot" type="button" data-ev="${id}" aria-label="Appshot: ${esc(e.title)}">${thumb(e.shot, 72)}</button>`
        : `<button class="ev" type="button" data-ev="${id}" aria-label="Guessed from ${esc(e.title)}">${appIcon(e.app, 20, false)}</button>`).join("");
}

function ask(st) {
    const q = Q[st.q];
    if (!q) return "";
    if (q.kind === "share") {
        return `<button class="cmp-ask" type="button" data-act="yes">${appIcon(EV[q.source].app, 20, false)}<span class="cmp-ask-text">${esc(q.text)}</span><kbd>↩</kbd></button>
            <button class="cmp-skip" type="button" data-act="skip">Skip</button>`;
    }
    return `<p class="cmp-ask is-text"><span class="cmp-ask-text">${esc(q.text)}</span></p><button class="cmp-skip" type="button" data-act="skip">Skip</button>`;
}

function card(st) {
    if (st.committed) {
        return `<div class="cmp-done"><i class="dot" aria-hidden="true"></i><div><p class="cmp-done-title">Brief saved</p><p class="cmp-quiet">Your agent gets it from fatfish context.</p></div></div>
            <h2 class="cmp-title is-sure">${esc(BRIEF.title)}</h2><p class="cmp-prose">${BRIEF.sentences.map(s => sentence(s, st)).join(" ")}</p>`;
    }
    return `<header class="cmp-head">${fish("live", 16)}<p class="cmp-kicker">Explain a task</p></header>
        <h2 class="cmp-title${st.sure.includes("title") ? " is-sure" : ""}" data-source="figma">${esc(BRIEF.title)}</h2>
        <p class="cmp-prose">${BRIEF.sentences.map(s => sentence(s, st)).join(" ")}</p>
        <div class="cmp-ev" role="group" aria-label="Evidence">${evidence(st)}</div>
        <div class="cmp-q">${ask(st)}</div>`;
}

const RAIL = `<div class="cmp-rail"><button class="rail-b glass" type="button" data-act="talk" aria-pressed="false" aria-label="Talk">${glyph("mic", 16)}<i class="dot"></i></button>
    <label class="rail-field glass"><input type="text" spellcheck="false" autocomplete="off" aria-label="Explain a task"></label>
    <button class="rail-b glass is-commit" type="button" data-act="commit" aria-label="Save the brief" title="Save the brief (⌘↩)"><kbd>⌘↩</kbd></button></div>`;

/* Mounts the companion on a desktop. layout: "edge" (a 360pt panel on the right edge) or "pill"
   (a capsule at the top that opens into the same card). Returns set(state, { animate }) so the
   storyboard can step it; the person drives it with ↩, Esc, typing and ⌘↩. */
function companion(root, layout) {
    const dk = root.querySelector(".dk");
    const panel = html(`<aside class="cmp is-${layout}" aria-label="Explain a task">${layout === "pill"
        ? `<button class="cmp-pill glass" type="button" aria-expanded="true">${fish("live", 16)}<span class="cmp-pill-text">${esc(BRIEF.title)}?</span><kbd>↩</kbd></button>` : ""}
        <div class="cmp-body"><div class="cmp-card"></div>${RAIL}</div></aside>`);
    dk.append(panel);
    const cardEl = panel.querySelector(".cmp-card");
    const input = panel.querySelector("input");
    const hud = capsule(dk);
    hud.el.classList.add("is-top");
    let st = fresh();

    function render() {
        panel.classList.toggle("is-closed", !st.open);
        panel.classList.toggle("is-committed", st.committed);
        cardEl.innerHTML = card(st);
        const q = Q[st.q];
        input.placeholder = q?.kind === "text" ? "Done when…" : "Explain a task…";
        input.value = st.draft;
        fades(cardEl);
    }

    // A shared window flies into the evidence strip: the picture leaves the window it was taken
    // from and lands in its slot, so where the evidence came from is never a mystery.
    function fly(id) {
        const winEl = dk.querySelector(`[data-win="${id}"]`), slot = cardEl.querySelector(`[data-ev="${id}"] .thumb`);
        flash(winEl);
        hud.show(`<i class="dot" aria-label="Saved"></i>${appIcon(EV[id].app, 20)}<span class="hud-text fade-end">${esc(EV[id].title)}</span>`, { linger: 2200 });
        if (!slot || reduced()) {
            slot?.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 200, easing: "ease-out" });
            return;
        }
        const a = local(winEl, root), b = local(slot, root);
        const ghost = html(`<div class="flight" style="left:${a.x}px;top:${a.y}px">${thumb(EV[id].shot, a.w)}</div>`);
        root.append(ghost);
        slot.style.opacity = "0";
        ghost.animate([{ transform: "none", opacity: 0.96 }, { transform: `translate(${b.x - a.x}px, ${b.y - a.y}px) scale(${b.w / a.w})`, opacity: 1 }],
            { duration: 560, easing: "cubic-bezier(0.32, 0.72, 0, 1)" }).onfinish = () => {
            ghost.remove();
            slot.style.opacity = "";
        };
    }

    function set(next, { animate = false } = {}) {
        const before = st;
        st = { ...fresh(), ...next };
        st.ink = st.sure.filter(id => !before.sure.includes(id));
        render();
        if (animate) st.shared.filter(id => !before.shared.includes(id)).forEach(fly);
    }

    const sure = (...ids) => [...new Set([...st.sure, ...ids])];

    function answer(yes) {
        const q = Q[st.q];
        if (!q || st.committed) return;
        if (q.kind === "share" && yes) {
            const id = BRIEF.sentences.find(s => s.source === q.source).id;
            set({ ...st, q: st.q + 1, shared: [...st.shared, q.source], sure: sure(id, ...(q.source === "figma" ? ["title"] : [])) }, { animate: true });
        } else if (q.kind === "text" && yes && input.value.trim()) {
            set({ ...st, q: st.q + 1, sure: sure(q.sentence), texts: { ...st.texts, [q.sentence]: input.value.trim() }, draft: "" });
        } else set({ ...st, q: st.q + 1, draft: "" });
        if (Q[st.q]?.kind === "text") input.focus({ preventScroll: true });
    }

    function commit() {
        if (st.committed) return;
        hud.hide();
        set({ ...st, committed: true, draft: "" });
    }

    panel.addEventListener("click", e => {
        const act = e.target.closest("[data-act]")?.dataset.act;
        if (act === "yes") answer(true);
        if (act === "skip") answer(false);
        if (act === "commit") commit();
        if (act === "talk") {
            const b = e.target.closest("[data-act]");
            b.setAttribute("aria-pressed", String(b.getAttribute("aria-pressed") !== "true"));
        }
        if (e.target.closest(".cmp-pill")) {
            const open = !panel.classList.contains("is-folded");
            panel.classList.toggle("is-folded", open);
            e.target.closest(".cmp-pill").setAttribute("aria-expanded", String(!open));
        }
    });

    root.addEventListener("keydown", e => {
        const editing = e.target.closest?.(".cmp-s");
        if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) { e.preventDefault(); commit(); return; }
        if (editing) {
            if (e.key === "Enter") { e.preventDefault(); editing.blur(); }
            if (e.key === "Escape") { editing.textContent = st.texts[editing.dataset.id] ?? BRIEF.sentences.find(s => s.id === editing.dataset.id).text; editing.dataset.cancel = "1"; editing.blur(); }
            return;
        }
        if (e.key === "Enter" && !e.isComposing && (e.target === input || !e.target.closest("button, input"))) { e.preventDefault(); answer(true); }
        if (e.key === "Escape" && Q[st.q]) { e.preventDefault(); answer(false); }
    });
    input.addEventListener("input", () => { st.draft = input.value; });

    // Editing a sentence confirms it: what the person wrote is full ink.
    cardEl.addEventListener("focusout", e => {
        const s = e.target.closest?.(".cmp-s");
        if (!s) return;
        const cancel = s.dataset.cancel;
        delete s.dataset.cancel;
        if (cancel) return;
        set({ ...st, sure: sure(s.dataset.id), texts: { ...st.texts, [s.dataset.id]: s.textContent.trim() } });
    });

    // Provenance: a sentence, its evidence and the window it came from light up together.
    const lit = id => root.querySelectorAll(`[data-source="${id}"], [data-ev="${id}"], [data-win="${id}"]`);
    const light = (e, on) => {
        const id = e.target.closest?.("[data-source], [data-ev]");
        if (id) lit(id.dataset.source || id.dataset.ev).forEach(n => n.classList.toggle("is-prov", on));
    };
    panel.addEventListener("pointerover", e => light(e, true));
    panel.addEventListener("pointerout", e => light(e, false));
    panel.addEventListener("focusin", e => light(e, true));
    panel.addEventListener("focusout", e => light(e, false));

    render();
    return { set, get: () => st, panel, hud };
}

function stage(frame, extra = "") {
    const root = html(`<div class="fx-desk is-onboard">${desktop(WINDOWS)}${extra}</div>`);
    frame.append(root);
    return root;
}

// F1 (recommended): the edge panel, played by hand.
export function mountEdge(frame) {
    const root = stage(frame, `<button class="fx-replay" type="button">${glyph("replay", 14)}Start over</button>`);
    const c = companion(root, "edge");
    root.querySelector(".fx-replay").addEventListener("click", () => { c.hud.hide(); c.set({}); });
}

// F2: the same card under an expanding top pill, for comparison.
export function mountPill(frame) {
    const root = stage(frame, `<button class="fx-replay" type="button">${glyph("replay", 14)}Start over</button>`);
    const c = companion(root, "pill");
    root.querySelector(".fx-replay").addEventListener("click", () => { c.hud.hide(); c.set({}); });
}

const s1 = ["title", "s1"];
const BEATS = [
    { label: "Trigger", state: { open: false }, term: AGENT, front: true },
    { label: "Guess", state: {} },
    { label: "Share", state: { q: 1, shared: ["figma"], sure: s1 } },
    { label: "Ask", state: { q: 2, shared: ["figma", "rfc"], sure: [...s1, "s2"] }, type: Q[2].answer },
    { label: "Brief", state: { q: 3, shared: ["figma", "rfc"], sure: [...s1, "s2", "s4"] } },
    { label: "Commit", state: { q: 3, shared: ["figma", "rfc"], sure: [...s1, "s2", "s4"], committed: true }, term: CONTEXT, front: true },
];

// F3: six beats from /onboard to the agent reading the brief. ← and → step; the play button runs
// them at reading pace. Stepping forward plays the motion; stepping back or jumping lands still.
export function mountStoryboard(frame) {
    const dots = BEATS.map((b, i) => `<button class="sb-beat" type="button" role="radio" aria-checked="${!i}" tabindex="${i ? -1 : 0}" data-i="${i}"><span>${i + 1}</span>${b.label}</button>`).join("");
    const root = stage(frame, `<div class="sb" role="group" aria-label="Storyboard"><button class="sb-b" type="button" data-act="prev" aria-label="Previous beat">${glyph("prev", 16)}</button>
        <button class="sb-b" type="button" data-act="play" aria-label="Play">${glyph("play", 16)}</button><button class="sb-b" type="button" data-act="next" aria-label="Next beat">${glyph("next", 16)}</button>
        <div class="sb-beats" role="radiogroup" aria-label="Beat">${dots}</div></div>`);
    root.classList.add("has-sb");
    const c = companion(root, "edge");
    const term = root.querySelector('[data-win="term"]');
    const input = root.querySelector(".cmp-rail input");
    const beats = [...root.querySelectorAll(".sb-beat")];
    const playB = root.querySelector('[data-act="play"]');
    let at = 0, timer = 0, typing = 0;

    function go(i, animate) {
        i = Math.max(0, Math.min(BEATS.length - 1, i));
        const b = BEATS[i];
        at = i;
        clearInterval(typing);
        c.hud.hide();
        c.set(b.state, { animate });
        term.querySelector(".dk-body").innerHTML = b.term ?? AGENT;
        Object.assign(term.style, { zIndex: b.front ? "20" : "2" },
            b.term === CONTEXT ? { width: "740px", height: "340px", top: "350px" } : { width: "440px", height: "220px", top: "486px" });
        if (b.state.committed && animate) c.hud.show(`<i class="dot" aria-label="Saved"></i>${fish("live", 16)}<span class="hud-text">Brief saved</span>`, { linger: 1800 });
        if (b.type) {
            if (!animate || reduced()) input.value = b.type;
            else {
                let n = 0;
                typing = setInterval(() => { input.value = b.type.slice(0, ++n); if (n >= b.type.length) clearInterval(typing); }, 28);
            }
        }
        beats.forEach((d, j) => {
            d.setAttribute("aria-checked", String(j === i));
            d.tabIndex = j === i ? 0 : -1;
            d.classList.toggle("is-past", j < i);
        });
    }

    function play(on) {
        clearInterval(timer);
        playB.innerHTML = glyph(on ? "pause" : "play", 16);
        playB.setAttribute("aria-label", on ? "Pause" : "Play");
        if (!on) return;
        if (at === BEATS.length - 1) go(0, false);
        timer = setInterval(() => {
            if (at === BEATS.length - 1) return play(false);
            go(at + 1, true);
        }, 2600);
    }

    root.querySelector(".sb").addEventListener("click", e => {
        const act = e.target.closest("[data-act]")?.dataset.act;
        const beat = e.target.closest(".sb-beat");
        if (act === "prev") { play(false); go(at - 1, false); }
        if (act === "next") { play(false); go(at + 1, true); }
        if (act === "play") play(!timer || playB.getAttribute("aria-label") === "Play");
        if (beat) { play(false); go(+beat.dataset.i, +beat.dataset.i === at + 1); }
    });
    root.querySelector(".sb").addEventListener("keydown", e => {
        const d = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
        if (!d) return;
        e.preventDefault();
        play(false);
        go(at + d, d > 0);
        beats[at].focus();
    });
    go(0, false);
}
