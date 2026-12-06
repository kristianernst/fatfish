/* Row J: /onboard while the person just works. A faint blue edge on the screen says /onboard is
   paying attention; one 40pt orb carries its state in light and motion, never in words; the orb
   opens into a capsule (talk, a note, pause, notes, open fatfish) or a sheet on the right edge that
   shows what it saw and what it wrote. Blue means that one thing: never content, never a button.
   Row K: the orb alone, in four directions. Type and chrome run at Linear's desktop density. */
import { BRIEF, NEXT, SPOKEN } from "../data.js";
import { esc, html, glyph, desktop, thumb, local, fades, reduced } from "./shared.js";
import { DIRECTIONS, LEAD, lightOrbs } from "./glass-orb.js";

const ln = name => glyph(name, 13, 1.25);
const STATES = { listening: "Listening", capturing: "Capturing", writing: "Writing", paused: "Paused" };
const VIEWS = { orb: "Orb", widget: "Widget", sheet: "Notes" };

const EDITOR = `<div class="ws ws-code"><div class="wc-side"><b>checkout-web</b><span>src/payment</span><span class="is-on">PaymentStep.tsx</span><span>CardForm.tsx</span><span>CvcHint.tsx</span><span>wallets.ts</span></div>
    <div class="wc-main"><p class="wc-tab">PaymentStep.tsx</p><pre class="wc-code"><span class="k">export function</span> <span class="f">PaymentStep</span>({ total }: Props) {
  <span class="k">const</span> wallets = <span class="f">useWallets</span>();
  <span class="k">return</span> (
    &lt;Step title="Payment"&gt;
      <span class="c">{/* wallets first: nobody scrolls past fields they won't fill */}</span>
      {wallets.applePay &amp;&amp; &lt;ApplePayButton total={total} /&gt;}
      &lt;Divider label="or pay with card" /&gt;
      &lt;CardForm&gt;
        &lt;CardNumber /&gt;
        &lt;Expiry /&gt;
        &lt;Cvc hint="3 digits on the back of the card" /&gt;
      &lt;/CardForm&gt;
    &lt;/Step&gt;
  );
}</pre></div></div>`;
const TERMINAL = `<div class="ws ws-term"><pre><b>$</b> pnpm test payment
 ✓ PaymentStep › wallets render above the card form
 ✓ CvcHint › sits under its field in secondary ink
 Test Files  1 passed (1)
      Tests  2 passed (2)
<b>$</b> <span class="caret"></span></pre></div>`;

// Any window markup as a picture, laid out at 800×500 like thumb() so it never reflows.
const snap = (markup, w) => `<span class="thumb" style="width:${w}px;height:${Math.round(w * 0.625)}px"><span class="thumb-in" style="transform:scale(${w / 800})">${markup}</span></span>`;
const SEEN = w => [snap(EDITOR, w), snap(TERMINAL, w), thumb("figma", w)];

// An icon button whose name waits one hover away.
const ib = (act, icon, name, cls = "", extra = "") => `<button class="ob-ib${cls}" type="button" data-act="${act}" aria-label="${name}"${extra}>${icon}<span class="reveal">${name}</span></button>`;
const relabel = (b, name) => {
    b.setAttribute("aria-label", name);
    b.querySelector(".reveal").textContent = name;
};

/* The orb: blue light in glass, painted by glass-orb.js. Listening lifts the light and lets it move
   with the voice; capturing closes a thin ring, once per appshot; writing runs a short arc round
   it; paused is two grey bars and nothing blue. */
const orb = (state, tag = "button") => `<${tag} class="orb" ${tag === "button" ? 'type="button" aria-expanded="false"' : 'role="img"'} aria-label="Onboard: ${STATES[state].toLowerCase()}">
    <canvas class="orb-gl" aria-hidden="true"></canvas><span class="reveal">${STATES[state]}</span></${tag}>`;

const PAUSE = `<span class="fx-swap"><span>${ln("pause")}</span><span>${ln("play")}</span></span>`;
const CAPSULE = `<div class="ob-cap" role="group" aria-label="Onboard"><span class="ob-cap-glass glass"></span><div class="ob-cap-row">
    ${ib("talk", ln("mic"), "Talk", "", ' aria-pressed="false"')}
    <input class="ob-cap-input" type="text" placeholder="Add a note…" aria-label="Add a note" spellcheck="false" autocomplete="off">
    <i class="ob-rule"></i>${ib("pause", PAUSE, "Pause capture")}${ib("notes", ln("panel"), "Show notes")}${ib("open", ln("open"), "Open in fatfish")}</div></div>`;

// The brief so far: [sentence, confirmed]. Quiet ink is a guess; full ink is what the person said.
const [S1, S2, S3] = BRIEF.sentences;
const SO_FAR = [[S1, true], [S2, true], [S3, false]];
const sentence = ([s, sure]) => `<span class="ob-s${sure ? " is-sure" : ""}" data-id="${s.id}">${esc(s.text)}</span>`;

const sheet = (w, lines) => `<aside class="ob-sheet" aria-label="What onboard saw and wrote">
    <header class="ob-head"><span class="ob-mark" aria-hidden="true"></span><h3 class="ob-title fade-end">${esc(BRIEF.title)}</h3>${ib("hide", ln("next"), "Hide notes")}</header>
    <div class="ob-seen" role="img" aria-label="Seen: PaymentStep.tsx, the payment tests, the Figma payment step">${SEEN(w).join("")}</div>
    <p class="ob-prose" aria-live="polite">${lines.map(sentence).join(" ")}</p>
    <footer class="ob-foot"><div class="ob-field">${ib("talk", ln("mic"), "Talk", "", ' aria-pressed="false"')}<input type="text" placeholder="Reply or add a note…" aria-label="Reply or add a note" spellcheck="false" autocomplete="off"></div>
        <div class="ob-acts"><button class="ob-text" type="button" data-act="pause"><span class="fx-swap"><span>${ln("pause")}Pause</span><span>${ln("play")}Resume</span></span></button>
        <button class="ob-text" type="button" data-act="open">Open in fatfish${ln("open")}</button></div></footer></aside>`;

/* Puts the edge, the sheet, the capsule and the orb on host (a desktop, or a bare cell). The state
   lives on stateRoot (data-ob) so the edge, the orb, the sheet, the menu-bar fish and an open
   fatfish window change together; the view (orb, widget, sheet) lives on host (data-view). */
function hud(host, stateRoot, { aura = true, seen = 0, lines = SO_FAR, onOpen, onNote = () => {}, onChange = () => {} } = {}) {
    host.insertAdjacentHTML("beforeend", `${aura ? '<i class="ob-aura" aria-hidden="true"></i>' : ""}${seen ? sheet(seen, lines) : ""}${CAPSULE}${orb(stateRoot.dataset.ob)}`);
    const orbEl = host.querySelector(".orb"), prose = host.querySelector(".ob-prose");
    lightOrbs(host);
    let back = 0, rest = "capturing", n = 0;

    // A sentence arrives word by word behind a blue caret; the caret goes when writing stops.
    function write(line, live) {
        prose.querySelector(`[data-id="${line.id}"]`)?.remove();
        const words = line.text.split(" ");
        prose.insertAdjacentHTML("beforeend", `<span class="ob-s${line.sure ? " is-sure" : ""}${live ? " is-writing" : ""}" data-id="${line.id}"> ${words.map((w, i) => `<i style="--i:${i}">${esc(w)}</i>`).join(" ")}<b class="ob-caret" style="--i:${words.length}"></b></span>`);
        prose.scrollTop = prose.scrollHeight;
    }

    const api = {
        orb: orbEl,
        get state() { return stateRoot.dataset.ob; },
        get view() { return host.dataset.view; },
        set(s, line = s === "writing" ? NEXT : null) {
            clearTimeout(back);
            prose?.querySelector(".is-writing")?.classList.remove("is-writing");
            stateRoot.dataset.ob = s;
            orbEl.setAttribute("aria-label", `Onboard: ${STATES[s].toLowerCase()}`);
            orbEl.querySelector(".reveal").textContent = STATES[s];
            const fishEl = host.querySelector(".dk-bar .fish");
            if (fishEl) fishEl.className = `fish is-${s === "paused" ? "paused" : "live"}`;
            for (const b of host.querySelectorAll('[data-act="pause"]')) {
                b.classList.toggle("is-on", s === "paused");
                if (b.classList.contains("ob-ib")) relabel(b, s === "paused" ? "Resume capture" : "Pause capture");
            }
            for (const b of host.querySelectorAll('[data-act="talk"]')) b.setAttribute("aria-pressed", String(s === "listening"));
            if (line && prose) write(line, true);
            onChange();
        },
        show(v) {
            host.dataset.view = v;
            orbEl.setAttribute("aria-expanded", String(v !== "orb"));
            onChange();
        },
        // A note the person gave (typed or said): written into the brief in full ink, then the orb
        // settles back to what it was doing. Paused stays paused, and nothing blue lights.
        note(text) {
            const line = { id: `n${++n}`, sure: true, ...(typeof text === "string" ? { text } : text) };
            if (api.state !== "listening") rest = api.state === "paused" ? "paused" : "capturing";
            if (rest === "paused") {
                api.set("paused");
                if (prose) write(line, false);
            } else {
                api.set("writing", line);
                back = setTimeout(() => api.set(rest), reduced() ? 1600 : 2800);
            }
            onNote(line);
        },
    };

    host.addEventListener("click", e => {
        if (e.target.closest(".orb")) return api.show(api.view === "orb" ? "widget" : "orb");
        const act = e.target.closest("[data-act]")?.dataset.act;
        if (act === "pause") api.set(api.state === "paused" ? "capturing" : "paused");
        if (act === "talk") {
            if (api.state !== "listening") {
                rest = api.state === "paused" ? "paused" : "capturing";
                api.set("listening");
            } else api.note({ ...SPOKEN });
        }
        if (act === "notes") api.show(prose ? "sheet" : "orb");
        if (act === "hide") api.show("orb");
        if (act === "open") (onOpen ?? (() => api.show("orb")))();
    });
    host.addEventListener("keydown", e => {
        if (e.key === "Escape" && api.view !== "orb") {
            e.preventDefault();
            api.show("orb");
            orbEl.focus({ preventScroll: true });
        }
        if (e.key !== "Enter" || e.isComposing || !e.target.matches("input") || !e.target.value.trim()) return;
        e.preventDefault();
        api.note(e.target.value.trim());
        e.target.value = "";
    });
    return api;
}

// The exploration's switcher (not the product's): radios that arrow-key like E3's.
const radios = (name, items, cur) => `<div class="ob-seg" role="radiogroup" aria-label="${name}">${Object.entries(items).map(([k, v]) => `<button class="fx-seg-b" type="button" role="radio" aria-checked="${k === cur}" tabindex="${k === cur ? 0 : -1}" data-k="${k}">${v}</button>`).join("")}</div>`;
const check = (group, k) => group.querySelectorAll("[data-k]").forEach(b => {
    b.setAttribute("aria-checked", String(b.dataset.k === k));
    b.tabIndex = b.dataset.k === k ? 0 : -1;
});
function pick(group, fn) {
    const buttons = [...group.querySelectorAll("[data-k]")];
    group.addEventListener("click", e => {
        const b = e.target.closest("[data-k]");
        if (b) fn(b.dataset.k);
    });
    group.addEventListener("keydown", e => {
        const d = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
        if (!d) return;
        e.preventDefault();
        const next = buttons[(buttons.indexOf(e.target) + d + buttons.length) % buttons.length];
        next.focus();
        fn(next.dataset.k);
    });
}

// J1 (recommended): an editor and a terminal, the blue edge, the orb, and the notes sheet open.
export function mountDesk(frame) {
    const windows = [
        { id: "editor", title: "PaymentStep.tsx — checkout-web", x: 36, y: 48, w: 720, h: 430, z: 1, body: EDITOR },
        { id: "term", title: "checkout-web — zsh", x: 112, y: 412, w: 540, h: 232, z: 2, body: TERMINAL },
    ];
    const root = html(`<div class="fx-desk has-seg is-ob" data-ob="capturing">${desktop(windows, { front: "Cursor" })}
        <div class="fx-seg">${radios("State", STATES, "capturing")}<i class="ob-seg-rule"></i>${radios("View", VIEWS, "sheet")}</div></div>`);
    frame.append(root);
    const [states, views] = root.querySelectorAll(".ob-seg");
    const h = hud(root.querySelector(".dk"), root, { seen: 82, onChange: () => { check(states, h.state); check(views, h.view); } });
    h.show("sheet");
    h.set("capturing");
    pick(states, k => h.set(k));
    pick(views, k => h.show(k));
    fades(root);
}

// J2: the four states up close (125%) and the opened capsule, over a dark editor and a light page.
export function mountOrbStates(frame) {
    const cells = Object.keys(STATES).map(s => `<div class="j2-cell" data-ob="${s}">${orb(s, "span")}</div>`).join("");
    const band = (kind, picture) => `<div class="j2-grid j2-band is-${kind}"><div class="j2-bg" aria-hidden="true">${picture}</div>${cells}<div class="j2-cap" data-ob="capturing" data-view="widget"></div></div>`;
    const root = html(`<div class="j2"><div class="j2-grid j2-head">${[...Object.values(STATES), "Widget"].map(n => `<p>${n}</p>`).join("")}</div>
        ${band("dark", snap(EDITOR, 960))}${band("light", thumb("rfc", 960))}</div>`);
    frame.append(root);
    for (const host of root.querySelectorAll(".j2-cap")) hud(host, host, { aura: false }).show("widget");
    lightOrbs(root);
}

// J3: the brief in fatfish and the HUD on the desktop, handing off both ways. A blue bead carries
// the hand-off, so leaving one and arriving at the other reads as one thing moving.
function fly(root, from, to, done) {
    if (reduced()) return done();
    const a = local(from, root), b = local(to, root);
    const dx = b.x + b.w / 2 - a.x - a.w / 2, dy = b.y + b.h / 2 - a.y - a.h / 2;
    const bead = html(`<i class="ob-bead" style="left:${a.x + a.w / 2 - 6}px;top:${a.y + a.h / 2 - 6}px"></i>`);
    root.append(bead);
    bead.animate([
        { transform: "scale(0.5)", opacity: 0 },
        { transform: `translate(${dx / 2}px, ${dy / 2 - 56}px)`, opacity: 1, offset: 0.5 },
        { transform: `translate(${dx}px, ${dy}px) scale(0.7)`, opacity: 1 },
    ], { duration: 620, easing: "cubic-bezier(0.32, 0.72, 0, 1)" }).onfinish = () => {
        bead.remove();
        done();
    };
}

const receive = el => reduced() || el.animate([{ transform: "scale(1)" }, { transform: "scale(1.14)" }, { transform: "scale(1)" }], { duration: 380, easing: "ease-out" });

const line = ([s, sure]) => `<li class="ob-line${sure ? " is-sure" : ""}" data-id="${s.id}">
    <span class="ob-line-text" contenteditable="plaintext-only" spellcheck="false" role="textbox" aria-label="Brief sentence">${esc(s.text)}</span>
    <span class="ob-line-acts">${ib("confirm", ln("check"), "Confirm", " is-sm")}${ib("out", ln("eyeOff"), "Leave out", " is-sm")}</span>
    <span class="ob-line-out">Left out<button class="fx-link" type="button" data-act="undo">Undo</button></span></li>`;

export function mountHandoff(frame) {
    const lines = [...SO_FAR, [NEXT, false]];
    const moments = [[snap(EDITOR, 160), "PaymentStep.tsx"], [thumb("figma", 160), "Figma: Checkout redesign — payment step"], [thumb("rfc", 160), "Safari: RFC 0042: Brief objects"]];
    const root = html(`<div class="j3" data-ob="capturing"><p class="j3-cap">In fatfish</p><p class="j3-cap">On your desktop</p>
        <section class="ob-app" aria-label="fatfish"><div class="ob-app-chrome" aria-hidden="true"><i></i><i></i><i></i><span>fatfish</span></div>
        <div class="ob-app-body"><p class="ob-app-kicker"><span class="ob-mark" aria-hidden="true"></span><span class="ob-app-state">Capturing</span></p>
            <h2 class="ob-app-title" tabindex="-1">${esc(BRIEF.title)}</h2>
            <ul class="ob-lines">${lines.map(line).join("")}</ul>
            <p class="ob-app-label">Moments</p>
            <div class="ob-moments">${moments.map(([pic, name]) => `<span class="ob-moment" role="img" aria-label="${esc(name)}">${pic}</span>`).join("")}</div>
            <div class="ob-app-foot"><label class="ob-field is-app"><input type="text" placeholder="Add to the brief…" aria-label="Add to the brief" spellcheck="false" autocomplete="off"></label>
                <div class="ob-app-acts"><button class="fx-btn" type="button" data-act="hand"><span class="fx-swap"><span>Hand to agent<kbd>⌘↩</kbd></span><span><i class="dot"></i>Handed over</span></span></button>
                <button class="fx-btn is-primary" type="button" data-act="desk">Continue working on desktop${ln("pin")}</button></div></div></div></section>
        <div class="j3-desk">${desktop([
        { id: "editor", title: "PaymentStep.tsx — checkout-web", x: 14, y: 38, w: 400, h: 300, z: 1, body: EDITOR },
        { id: "term", title: "checkout-web — zsh", x: 40, y: 300, w: 350, h: 200, z: 2, body: TERMINAL },
    ], { front: "Cursor" })}</div></div>`);
    frame.append(root);
    const appEl = root.querySelector(".ob-app"), list = appEl.querySelector(".ob-lines");
    const title = appEl.querySelector(".ob-app-title"), mark = appEl.querySelector(".ob-mark"), word = appEl.querySelector(".ob-app-state");
    const h = hud(root.querySelector(".j3-desk .dk"), root, {
        seen: 64, lines,
        onChange: () => { word.textContent = STATES[h.state]; },
        onNote: l => list.insertAdjacentHTML("beforeend", line([l, true])),
        onOpen: () => {
            h.show("orb");
            fly(root, h.orb, mark, () => {
                receive(mark);
                title.classList.remove("is-lit");
                requestAnimationFrame(() => title.classList.add("is-lit"));
            });
        },
    });
    h.show("sheet");
    h.set("capturing");

    // One brief, two views: confirming or leaving out a sentence in fatfish shows in the sheet too.
    const each = (id, fn) => root.querySelectorAll(`[data-id="${id}"]`).forEach(fn);
    appEl.addEventListener("click", e => {
        const b = e.target.closest("[data-act]");
        const id = b?.closest(".ob-line")?.dataset.id;
        if (!b) return;
        if (b.dataset.act === "confirm") each(id, n => n.classList.add("is-sure"));
        if (b.dataset.act === "out") each(id, n => n.classList.add("is-out"));
        if (b.dataset.act === "undo") each(id, n => n.classList.remove("is-out"));
        if (b.dataset.act === "hand") b.classList.add("is-done");
        if (b.dataset.act === "desk") {
            h.show("orb");
            fly(root, b, h.orb, () => {
                receive(h.orb);
                h.show("sheet");
            });
        }
    });
    // Editing a sentence confirms it: what the person wrote is full ink.
    list.addEventListener("focusout", e => {
        const t = e.target.closest?.(".ob-line-text");
        if (!t) return;
        const id = t.closest(".ob-line").dataset.id;
        each(id, n => n.classList.add("is-sure"));
        root.querySelector(`.ob-s[data-id="${id}"]`)?.replaceChildren(t.textContent.trim());
    });
    appEl.addEventListener("keydown", e => {
        if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
            e.preventDefault();
            appEl.querySelector('[data-act="hand"]').classList.add("is-done");
            return;
        }
        if (e.key !== "Enter" || e.isComposing) return;
        if (e.target.closest(".ob-line-text")) {
            e.preventDefault();
            e.target.blur();
        } else if (e.target.matches("input") && e.target.value.trim()) {
            e.preventDefault();
            h.note(e.target.value.trim());
            e.target.value = "";
        }
    });
    fades(root);
}

/* K1: the orb alone, in four directions, at 140pt and at its real 40pt, over a dark editor and a
   light page. One state switch drives all sixteen. */
export function mountOrbStudy(frame) {
    const one = (dir, size, cls) => `<span class="orb ${cls}" role="img" style="--orb-size:${size}px" aria-label="${DIRECTIONS[dir][0]}, capturing"><canvas class="orb-gl" aria-hidden="true"></canvas></span>`;
    const tile = (kind, dir) => `<div class="k1-tile"><div class="k1-bg" aria-hidden="true">${kind === "dark" ? snap(EDITOR, 560) : thumb("rfc", 560)}</div>${one(dir, 140, "is-macro")}${one(dir, 40, "is-real")}</div>`;
    const cols = Object.entries(DIRECTIONS).map(([dir, [name, line]]) => `<section class="k1-col" data-orb="${dir}" aria-label="${name}">
        <header class="k1-head"><h3>${name}</h3>${dir === LEAD ? '<span class="k1-tag">In J1–J3</span>' : ""}<p>${line}</p></header>${tile("dark", dir)}${tile("light", dir)}</section>`).join("");
    const root = html(`<div class="k1" data-ob="capturing"><div class="k1-bar">${radios("State", STATES, "capturing")}
        <p class="k1-note">A procedural canvas study of light and depth. Final Liquid Glass lensing lives in native SwiftUI <code>.glassEffect</code> + Metal (FAT-28 GlassGallery.app).</p></div>
        <div class="k1-cols">${cols}</div></div>`);
    frame.append(root);
    const states = root.querySelector(".ob-seg");
    pick(states, k => {
        root.dataset.ob = k;
        check(states, k);
        for (const o of root.querySelectorAll(".orb")) o.setAttribute("aria-label", `${DIRECTIONS[o.closest("[data-orb]").dataset.orb][0]}, ${STATES[k].toLowerCase()}`);
    });
    lightOrbs(root);
}
