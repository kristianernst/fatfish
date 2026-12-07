/* Rows D and G: the two objects fatfish hands an agent. An appshot (a window's picture and text) in
   its three honest states, and the brief as living prose next to the labelled-slot control. */
import { BRIEF } from "../data.js";
import { esc, html, glyph, appIcon, thumb, fades, holdAlt } from "./shared.js";

const SHOTS = {
    clean: { app: "figma", kind: "figma", title: "Checkout redesign — payment step" },
    masked: { app: "safari", kind: "signin", title: "Sign in — dashboard.example.dev", opts: { masked: true } },
};

// Screen Recording off: the window's text is all there is, and the card says why once.
const TEXT_ONLY = ["Payment", "Apple Pay", "or pay with card", "Card number", "Expiry", "CVC", "3 digits on the back of the card", "Name on card", "Pay $48.00"];

export function mountAppshot(frame, state) {
    const s = SHOTS[state] ?? SHOTS.clean;
    const pic = state === "text"
        ? `<div class="shot-text"><span class="shot-badge" aria-label="Text only">${glyph("text", 14)}</span>${TEXT_ONLY.map(l => `<p>${esc(l)}</p>`).join("")}</div>`
        : `<figure class="shot-pic">${thumb(s.kind, 380, s.opts)}</figure>`;
    const why = state === "text" ? `<p class="shot-why">${glyph("record", 14)}<span>Screen Recording is off, so only the window's text was kept.</span></p>` : "";
    const card = html(`<div class="fx-obj"><article class="shot-card">${pic}<footer class="shot-foot">${appIcon(s.app, 20)}<p class="shot-title fade-end">${esc(s.title)}</p></footer>${why}</article></div>`);
    frame.append(card);
    fades(card);
}

const sure = new Set(["title", "s1", "s2", "s4"]);

// G1: the brief as it is kept. Confirmed sentences in full ink; the one guess nobody confirmed stays
// quiet. Hold ⌥ for the counts and clock the agent gets anyway.
export function mountProseBrief(frame) {
    const prose = BRIEF.sentences.map(s => `<span class="cmp-s${sure.has(s.id) ? " is-sure" : ""}" data-source="${s.source}">${esc(s.text)}</span>`).join(" ");
    const ev = ["figma", "rfc"].map(id => `<span class="ev is-shot" data-ev="${id}">${thumb(BRIEF.evidence[id].shot, 96)}</span>`).join("")
        + `<span class="ev" data-ev="lens">${appIcon(BRIEF.evidence.lens.app, 20)}</span>`;
    const card = html(`<div class="fx-obj"><article class="brief"><h2 class="cmp-title is-sure">${esc(BRIEF.title)}</h2><p class="cmp-prose">${prose}</p>
        <div class="cmp-ev">${ev}</div><p class="fx-meta-line">Saved today 14:31 · 4 sentences, 1 unconfirmed · 2 appshots, 1 guess</p></article></div>`);
    frame.append(card);
    holdAlt(card);
    // The same provenance light as the companion: a sentence and its evidence together.
    const light = (e, on) => {
        const n = e.target.closest?.("[data-source], [data-ev]");
        if (n) card.querySelectorAll(`[data-source="${n.dataset.source || n.dataset.ev}"], [data-ev="${n.dataset.source || n.dataset.ev}"]`).forEach(x => x.classList.toggle("is-prov", on));
    };
    card.addEventListener("pointerover", e => light(e, true));
    card.addEventListener("pointerout", e => light(e, false));
}

// G2 (control): the same brief poured into labelled slots, every field and count on the surface.
export function mountSlotBrief(frame) {
    const slots = [
        ["Goal", "Finish the payment step of the checkout redesign"],
        ["Context", "Figma: Checkout redesign — payment step; Safari: RFC 0042: Brief objects"],
        ["Constraints", "Apple Pay above the card form (RFC 0042)"],
        ["Out of scope", "lens.rs ranking change (unconfirmed)"],
        ["Done when", "CVC hint passes design review"],
        ["Sources", "3 (2 appshots, 1 guess)"],
        ["Captured", "Today, 14:16–14:31"],
    ];
    frame.append(html(`<div class="fx-obj"><article class="slots"><h2 class="slots-title">Task brief</h2><dl>${slots.map(([k, v]) => `<dt>${k}</dt><dd>${esc(v)}</dd>`).join("")}</dl></article></div>`));
}
