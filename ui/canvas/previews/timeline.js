/* Row B and the edge states in Row I: the calm timeline and the moment reading view.
   A row is one moment: its real start time (or none, on hover), up to three app icons, its title.
   No 15-minute ranges, no "· 3 more", no kind words, no counts; healthy says nothing. */
import { MOMENTS, OVERFLOW, start, end, apps } from "../data.js";
import { esc, html, glyph, appIcon, appName, stack, thumb, fades, local, holdAlt, copyText, reduced } from "./shared.js";

const DAYS = ["Today", "Yesterday"];
const SCOPES = [["note", "Notes"], ["window", "Windows"], ["git", "Commits"]];
const EASE_OUT = "cubic-bezier(0.23, 1, 0.32, 1)";
// Linear-weight icons: 13px at 1.25px.
const ln = name => glyph(name, 13, 1.25);

const host = url => new URL(url).host;
const span = m => (start(m) === end(m) ? start(m) : `${start(m)}–${end(m)}`);
const meta = m => `${span(m)} · ${m.items.length} item${m.items.length === 1 ? "" : "s"}`;

// What Copy context hands an agent: the full payload, clocks, sources and URLs included.
const payload = m => [`# ${m.title}`, `${DAYS[m.day]} ${span(m)} · ${m.items.length} items · ${[...new Set(m.items.map(i => i.locator))].join(", ")}`,
    ...m.items.map(i => [`## ${i.title}`, `${appName(i.app)}${i.locator !== appName(i.app) ? ` · ${i.locator}` : ""} · ${i.at}${i.url ? ` · ${i.url}` : ""}`, i.body || ""].join("\n").trim())].join("\n\n");

function row(m, variant) {
    const time = variant === "time" ? `<span class="fx-time">${start(m)}</span>` : "";
    const when = variant === "hover" ? `<span class="fx-when">${start(m)}</span>` : "";
    return `<button class="fx-row is-${variant}" type="button" data-id="${m.id}">${time}${stack(apps(m), 16)}<span class="fx-title fade-end" dir="auto">${esc(m.title)}</span>${when}<span class="fx-meta" aria-hidden="true">${meta(m)}</span></button>`;
}

function days(moments, variant, gap) {
    return [0, 1].map(d => {
        const rows = moments.filter(m => m.day === d).map(m => row(m, variant));
        if (gap && d === 0) rows.splice(gap.after, 0, gap.html);
        return rows.length ? `<section class="fx-day"><h2 class="fx-day-label">${DAYS[d]}</h2>${rows.join("")}</section>` : "";
    }).join("");
}

const GAP = `<div class="fx-gap" role="note"><span class="fx-gap-mark">${glyph("commit", 14)}</span><i class="dot" aria-hidden="true"></i><span class="fx-gap-text">Git stopped at 09:40</span><span class="fx-gap-rule"></span><button class="fx-link" type="button">Restart</button></div>`;

const EMPTY = `<div class="fx-empty"><span class="fx-fish" role="img" aria-label="fatfish"></span><p class="fx-empty-title">Nothing captured yet</p>
    <p class="fx-empty-detail">fatfish starts when you say so. What it keeps stays on this Mac, encrypted.</p>
    <button class="fx-btn is-primary fx-start" type="button"><span class="fx-swap"><span>Start capturing</span><span><i class="dot"></i>Capturing</span></span></button></div>`;

const PERMISSION = `<div class="fx-notice" role="status"><span class="fx-notice-mark">${glyph("record", 16)}</span><div class="fx-notice-text">
    <p>Screen Recording was turned off when fatfish updated</p><p class="is-quiet">Appshots keep text only until it is back on.</p></div>
    <button class="fx-btn" type="button">Allow again</button></div>`;

const BUSY = `<div class="fx-busy"><p class="fx-busy-line">Another fatfish is finishing a write. Trying again…</p>${'<div class="fx-skel"><i></i><i></i><i></i></div>'.repeat(5)}</div>`;

function shell(content, { search = true } = {}) {
    const scopes = SCOPES.map(([k, name]) => `<button class="fx-chip" type="button" data-scope="${k}" aria-pressed="false" aria-label="${name}">${ln(k === "git" ? "commit" : k)}<span class="reveal" aria-hidden="true">${name}</span></button>`).join("");
    return `<div class="fx-app" tabindex="-1"><header class="fx-bar"><span class="fx-mark" role="img" aria-label="fatfish"></span><span class="fx-bar-gap"></span>
        ${search ? `<div class="fx-find"><label class="fx-search glass">${ln("search")}<input type="text" placeholder="Search" aria-label="Search" spellcheck="false" autocomplete="off"></label>
        <div class="fx-scopes glass" role="group" aria-label="Search in">${scopes}</div></div>
        <button class="fx-tool glass" type="button" aria-label="New note">${ln("plus")}</button>` : ""}</header>
        <div class="fx-scroll"><div class="fx-list">${content}</div></div></div>`;
}

/* The calm timeline. opts.variant: "time" (B1, real start time) or "hover" (B2, time on hover).
   opts.state: "first-run" | "permission" | "gap" | "busy" | "overflow" for the Row I edge states. */
export function mountTimeline(frame, { variant = "time", state = null } = {}) {
    let moments = state === "overflow" ? OVERFLOW : MOMENTS;
    // A gap since 09:40: no commits after it, and the line sits where the clock stopped.
    if (state === "gap") moments = MOMENTS.map(m => ({ ...m, items: m.items.filter(i => i.feeder !== "git" || m.day > 0) })).filter(m => m.items.length);
    const gap = state === "gap" ? { after: moments.filter(m => m.day === 0).length, html: GAP } : null;
    const body = state === "first-run" ? EMPTY : state === "busy" ? BUSY
        : (state === "permission" ? PERMISSION : "") + days(moments, variant, gap);
    const app = html(shell(body, { search: state !== "first-run" && state !== "busy" }));
    frame.append(app);
    const list = app.querySelector(".fx-list");
    const scroll = app.querySelector(".fx-scroll");
    holdAlt(app);
    fades(app);

    if (state === "first-run") {
        const go = app.querySelector(".fx-start");
        go.addEventListener("click", () => { go.classList.add("is-on"); go.disabled = true; });
        return;
    }
    if (state === "busy") return;

    let query = "", scope = null, peek = null;
    const input = app.querySelector("input");
    const shown = () => moments.filter(m => (!scope || m.items.some(i => i.feeder === scope))
        && (!query || [m.title, ...m.items.map(i => i.title)].some(t => t.toLowerCase().includes(query))));

    function draw() {
        closePeek(true);
        const found = shown();
        list.innerHTML = found.length ? days(found, variant, query || scope ? null : gap)
            : `<div class="fx-empty is-search"><p class="fx-empty-title">No matches for “${esc(query)}”</p><p class="fx-empty-detail">Try fewer or different words.</p></div>`;
        scroll.scrollTop = 0;
        fades(list);
    }

    input.addEventListener("input", () => { query = input.value.trim().toLowerCase(); draw(); });
    input.addEventListener("keydown", e => {
        if (e.key === "Escape") { input.value = ""; query = ""; draw(); input.blur(); }
        if (e.key === "ArrowDown") { e.preventDefault(); list.querySelector(".fx-row")?.focus(); }
    });
    const scopes = app.querySelector(".fx-scopes");
    for (const chip of scopes.querySelectorAll(".fx-chip")) {
        chip.addEventListener("click", () => {
            scope = scope === chip.dataset.scope ? null : chip.dataset.scope;
            for (const c of scopes.children) c.setAttribute("aria-pressed", String(c.dataset.scope === scope));
            app.querySelector(".fx-find").classList.toggle("is-scoped", !!scope);
            draw();
        });
    }
    // Names on demand: the first reveal waits, the next ones in the group come at once.
    let cool = 0;
    scopes.addEventListener("pointerover", () => { clearTimeout(cool); setTimeout(() => scopes.classList.add("is-warm"), 300); });
    scopes.addEventListener("pointerleave", () => { cool = setTimeout(() => scopes.classList.remove("is-warm"), 300); });

    function closePeek(now = false) {
        if (!peek) return;
        const card = peek;
        peek = null;
        app.querySelector(".fx-row.is-peek")?.classList.remove("is-peek");
        if (now) return card.remove();
        card.classList.remove("is-in");
        setTimeout(() => card.remove(), 100);
    }

    function togglePeek(rowEl) {
        const m = moments.find(x => x.id === rowEl.dataset.id);
        const same = rowEl.classList.contains("is-peek");
        closePeek(true);
        if (same) return;
        rowEl.classList.add("is-peek");
        const items = m.items.slice(0, 3).map(i => `<li>${appIcon(i.app, 16)}<span class="fade-end" dir="auto">${esc(i.title)}</span></li>`).join("");
        peek = html(`<div class="fx-peek" role="dialog" aria-label="Preview of ${esc(m.title)}"><p class="fx-peek-title fade-end" dir="auto">${esc(m.title)}</p><ul>${items}</ul>
            <p class="fx-meta-line">${meta(m)}</p><footer><button class="fx-btn" type="button" data-act="copy"><span class="fx-swap"><span>${ln("copy")}Copy context</span><span>${ln("check")}Copied</span></span></button>
            <button class="fx-btn is-primary" type="button" data-act="open">Open</button></footer></div>`);
        app.append(peek);
        const r = local(rowEl, app), title = local(rowEl.querySelector(".fx-title"), app);
        const below = r.y + r.h + 6 + peek.offsetHeight <= app.offsetHeight - 8;
        peek.style.left = `${Math.min(title.x - 12, app.offsetWidth - peek.offsetWidth - 12)}px`;
        peek.style.top = `${below ? r.y + r.h + 6 : r.y - 6 - peek.offsetHeight}px`;
        peek.style.transformOrigin = below ? "top left" : "bottom left";
        fades(peek);
        const card = peek;
        requestAnimationFrame(() => card.classList.add("is-in"));
        card.querySelector('[data-act="copy"]').addEventListener("click", e => copied(e.currentTarget, payload(m)));
        card.querySelector('[data-act="open"]').addEventListener("click", () => open(m, rowEl));
    }

    function open(m, rowEl) {
        closePeek(true);
        const pane = html(`<div class="fx-read-layer">${reading(m, true)}</div>`);
        app.append(pane);
        wireReading(pane, m, () => back(pane, rowEl));
        app.querySelector(".fx-bar").inert = true;
        scroll.inert = true;
        pane.anim = pane.animate(reduced() ? [{ opacity: 0 }, { opacity: 1 }]
            : [{ opacity: 0, transform: "translateX(24px)" }, { opacity: 1, transform: "none" }], { duration: reduced() ? 160 : 240, easing: EASE_OUT });
        pane.querySelector(".fx-h1").focus({ preventScroll: true });
    }

    // Leaves the way it came, faster; a back pressed mid-entry reverses from where it is.
    function back(pane, rowEl) {
        app.querySelector(".fx-bar").inert = false;
        scroll.inert = false;
        if (pane.anim?.playState === "running") pane.anim.reverse();
        else pane.anim = pane.animate(reduced() ? [{ opacity: 1 }, { opacity: 0 }]
            : [{ opacity: 1, transform: "none" }, { opacity: 0, transform: "translateX(24px)" }], { duration: 120, easing: EASE_OUT, fill: "forwards" });
        pane.anim.onfinish = () => pane.remove();
        rowEl.focus({ preventScroll: true });
    }

    list.addEventListener("click", e => {
        const rowEl = e.target.closest(".fx-row");
        if (rowEl) open(moments.find(m => m.id === rowEl.dataset.id), rowEl);
        const restart = e.target.closest(".fx-gap .fx-link");
        if (restart) {
            const line = restart.closest(".fx-gap");
            line.classList.add("is-back");
            line.querySelector(".fx-gap-text").textContent = "Git is back";
            restart.remove();
            setTimeout(() => line.classList.add("is-gone"), 1400);
        }
    });
    list.addEventListener("keydown", e => {
        const rowEl = e.target.closest(".fx-row");
        if (!rowEl) return;
        if (e.key === " ") { e.preventDefault(); togglePeek(rowEl); }
        if (e.key === "ArrowDown" || e.key === "ArrowUp") {
            e.preventDefault();
            const rows = [...list.querySelectorAll(".fx-row")];
            const next = rows[rows.indexOf(rowEl) + (e.key === "ArrowDown" ? 1 : -1)];
            if (peek) closePeek(true);
            next?.focus();
        }
    });
    app.addEventListener("keydown", e => {
        if (e.key === "Escape" && peek) { e.stopPropagation(); closePeek(); }
        else if (e.key === "Escape" && app.querySelector(".fx-read-layer")) app.querySelector(".fx-read-layer .fx-back").click();
        else if (e.key === "/" && !e.target.closest("input, [contenteditable]")) { e.preventDefault(); input.focus(); }
    });
    scroll.addEventListener("scroll", () => closePeek(true), { passive: true });
}

// Copies and says so in place: the label crossfades through a 2px blur, and nothing moves. A copy
// that fails claims nothing.
async function copied(button, text) {
    const ok = await copyText(text);
    button.title = ok ? "" : "Couldn't copy";
    if (!ok) return;
    button.classList.add("is-done");
    clearTimeout(button.done);
    button.done = setTimeout(() => button.classList.remove("is-done"), 1600);
}

function prose(body) {
    return body.split("\n").filter(l => l.trim()).map(l => l.startsWith("## ") ? `<h3>${esc(l.slice(3))}</h3>` : `<p>${esc(l)}</p>`).join("");
}

function entry(i) {
    return `<article class="fx-entry"><header class="fx-entry-head">${appIcon(i.app, 16)}<h2 class="fx-entry-title fade-end" dir="auto">${esc(i.title)}</h2><time class="fx-when">${i.at}</time></header>
        ${i.url ? `<span class="fx-host" tabindex="0" data-url="${esc(i.url)}" aria-label="${esc(i.url)}">${host(i.url)}</span>` : ""}
        ${i.shot ? `<figure class="fx-shot">${thumb(i.shot, 400)}</figure>` : ""}
        ${i.body ? (i.feeder === "git" ? `<pre class="fx-log">${esc(i.body)}</pre>` : `<div class="fx-prose">${prose(i.body)}</div>`) : ""}</article>`;
}

// The moment page. Its H1 is the moment's own title; the clock range and sources wait one gesture
// away (hover the title, or hold ⌥) and always travel in Copy context.
function reading(m, withBack) {
    const sources = [...new Set(m.items.map(i => appName(i.app)))].join(", ");
    return `<div class="fx-read"><div class="fx-bar is-read">${withBack ? `<button class="fx-tool glass fx-back" type="button" aria-label="Back to the timeline">${ln("back")}</button>` : ""}<span class="fx-bar-gap"></span>
        <button class="fx-copy glass" type="button"><span class="fx-swap"><span>${ln("copy")}Copy context</span><span>${ln("check")}Copied</span></span></button></div>
        <div class="fx-read-scroll"><header class="fx-read-head">${stack(apps(m), 20)}<h1 class="fx-h1" tabindex="-1" dir="auto">${esc(m.title)}</h1>
        <p class="fx-meta-line">${DAYS[m.day]} ${span(m)} · ${m.items.length} items · ${esc(sources)}</p></header>${m.items.map(entry).join("")}</div></div>`;
}

function wireReading(root, m, onBack) {
    root.querySelector(".fx-copy").addEventListener("click", e => copied(e.currentTarget, payload(m)));
    root.querySelector(".fx-back")?.addEventListener("click", onBack);
    fades(root);
}

export function mountReading(frame, id = "m1") {
    const m = MOMENTS.find(x => x.id === id);
    const app = html(`<div class="fx-app" tabindex="-1">${reading(m, false)}</div>`);
    frame.append(app);
    holdAlt(app);
    wireReading(app, m);
}
