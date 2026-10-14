/* The live fatfish window (native/App.swift): a timeline over the installed fatfish CLI.
   Browse is one full-width list of fixed 15-minute ranges, filtered by kind; opening one moves the
   timeline to the left rail and shows the range's items in full. Cmd-K opens a palette of commands
   and journal matches. */
const cli = message => window.webkit.messageHandlers.fatfish.postMessage(message);
const jsonLines = out => out.split("\n").filter(Boolean).map(l => JSON.parse(l));
const errLines = r => r.err.replace(/\n$/, "").split("\n");
const RANGE_MS = 15 * 60 * 1000;
const KINDS = { git: "Commit", note: "Note", window: "Window capture" };
const GLYPHS = { git: "git", note: "notes", window: "archive" };
// The type hint on a row and the filter chips: what kind of thing each source stores.
const TYPES = { note: ["Text", "notes"], git: ["Log", "terminal"], window: ["Image", "archive"] };
const FILTERS = [["all", "All"], ["note", "Text"], ["git", "Logs"], ["window", "Images"]];

const hhmm = d => d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
const count = n => `${n} item${n === 1 ? "" : "s"}`;
const button = (cls, text) => Object.assign(node("button", cls, text), { type: "button" });
const motion = () => matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth";

function clock(t) {
    const d = new Date(t);
    return d.toDateString() === new Date().toDateString() ? hhmm(d) : d.toLocaleDateString([], { month: "short", day: "numeric" });
}

// Today, Yesterday or the weekday within a week, with its date beside it; an older day is its date.
function day(t) {
    const d = new Date(t);
    const days = Math.round((new Date().setHours(0, 0, 0, 0) - new Date(t).setHours(0, 0, 0, 0)) / 864e5);
    if (days > 6) return [d.toLocaleDateString([], { weekday: "short", month: "short", day: "numeric" }), ""];
    return [days === 0 ? "Today" : days === 1 ? "Yesterday" : d.toLocaleDateString([], { weekday: "long" }),
        d.toLocaleDateString([], { month: "long", day: "numeric" })];
}

const appName = item => item.feeder === "note" ? item.locator || "Notes" : item.locator || KINDS[item.feeder];
// A window title often ends with " - <app name>"; the icon already says which app.
const untitled = (item, line) => item.feeder === "window" && line.endsWith(` - ${item.locator}`)
    ? line.slice(0, -item.locator.length - 3) : line;
const lines = (item, text = item.snippet) => text.split("\n").map(l => l.trim()).filter(Boolean).map((l, i) => i ? l : untitled(item, l));
const looksUrl = l => /^[a-z][a-z0-9+.-]*:\/\/\S+$|^[\w-]+(\.[\w-]+)+\/\S*$/i.test(l);
const slot = at => Math.floor(new Date(at).getTime() / RANGE_MS) * RANGE_MS;

// A window capture shows its app's own icon; a missing one falls back to the source's glyph.
function icon(item) {
    const tile = node("span", "tl-icon");
    const glyph = () => (tile.classList.remove("is-app"), tile.replaceChildren(img(GLYPHS[item.feeder])));
    if (item.feeder !== "window") glyph();
    else {
        const app = Object.assign(node("img"), { src: `appicon/${encodeURIComponent(item.locator || "")}`, alt: "" });
        app.onerror = glyph;
        tile.classList.add("is-app");
        tile.append(app);
    }
    return tile;
}

// Newest first: one range per fixed 15-minute slot of local time. Items come in stored order, and
// a commit can be stored well after its commit time, so they go in time order first.
function ranges(items) {
    const out = [];
    for (const item of [...items].sort((a, b) => Date.parse(b.at) - Date.parse(a.at))) {
        const start = slot(item.at);
        const last = out[out.length - 1];
        if (last?.start === start) last.items.push(item);
        else out.push({ start, items: [item] });
    }
    return out;
}

// At most `max` tiles: past that, the last tile counts the rest.
function cluster(range, max = 3) {
    const seen = new Map();
    for (const item of range.items) seen.set(appName(item), seen.get(appName(item)) || item);
    const apps = [...seen.values()];
    const shown = apps.length > max ? max - 1 : max;
    const el = node("span", "tl-cluster");
    el.append(...apps.slice(0, shown).map(icon));
    if (apps.length > shown) el.append(node("span", "tl-more", `+${apps.length - shown}`));
    return { el, names: [...seen.keys()] };
}

function rangeLabel(range) {
    return `${hhmm(new Date(range.start))}–${hhmm(new Date(range.start + RANGE_MS))}`;
}

// One section per day under a sticky label; a range after an idle hour or more sits apart.
function timeline(all, compact) {
    const el = node("div", `tl${compact ? " is-rail" : ""}`);
    let key = "", group, newer;
    for (const range of all) {
        if (new Date(range.start).toDateString() !== key) {
            key = new Date(range.start).toDateString();
            const [name, date] = day(range.start);
            group = wrap(node("section", "tl-day"), wrap(node("h2", "tl-day-label", name), ...(date && !compact ? [node("span", "tl-date", date)] : [])));
            el.append(group);
            newer = null;
        }
        const { el: icons, names } = cluster(range);
        const b = button(`tl-range${range.start === selected ? " is-selected" : ""}${newer - range.start >= 5 * RANGE_MS ? " is-apart" : ""}`);
        b.dataset.start = range.start;
        if (range.start === selected) b.setAttribute("aria-current", "true");
        b.append(node("span", "tl-time", hhmm(new Date(range.start))), icons);
        if (!compact) {
            const types = [...new Set(range.items.map(i => i.feeder))].filter(f => TYPES[f]);
            b.title = `${names.join(", ")} · ${count(range.items.length)}`;
            b.append(node("span", "tl-title", lines(range.items[0])[0] || KINDS[range.items[0].feeder]),
                wrap(node("span", "tl-end"),
                    wrap(node("span", "tl-hint"), node("kbd", "app-kbd", "Space"), node("span", "tl-hint-word", "to preview ·"), node("kbd", "app-kbd", "Enter"), node("span", "tl-hint-word", "to open")),
                    wrap(node("span", "tl-types"), ...types.map(f => wrap(node("span", "tl-type"), img(TYPES[f][1]), node("span", "tl-type-label", TYPES[f][0])))),
                    node("span", "tl-count", String(range.items.length))));
        }
        b.addEventListener("click", () => openRange(range.start));
        group.append(b);
        newer = range.start;
    }
    return el;
}

// Quiet placeholder rows for the first load; app.css only shows them if the answer is slow.
function loading() {
    const el = node("div", "tl is-loading");
    for (let i = 0; i < 8; i++) el.append(wrap(node("div", "tl-skel"), node("span"), node("span"), node("span")));
    return el;
}

function empty() {
    const [title, detail] = state.listErr ? [state.listErr, ""]
        : query ? [`No matches for “${query}”`, "Try fewer or different words."]
        : ["Nothing yet", "Notes, commits and window captures show up here. ⌃⌥⌘F captures the front window."];
    return wrap(node("div", "tl-empty"), wrap(node("span", "tl-empty-mark"), img(query ? "search" : "archive")),
        node("p", "tl-empty-title", title), ...(detail ? [node("p", "tl-empty-detail", detail)] : []));
}

// A capture's markdown-like text as blocks: "## " lines as subheadings, "[image: ...]" muted, and
// "[text](url)" as underlined text with the URL on hover. Links don't navigate the window.
function prose(body) {
    const el = node("div", "cx-body");
    for (const line of body.split("\n")) {
        if (!line.trim()) continue;
        if (line.startsWith("## ")) { el.append(node("h3", "cx-h", line.slice(3))); continue; }
        if (/^\[image: .*\]$/.test(line)) { el.append(node("p", "cx-img", line.slice(8, -1))); continue; }
        const p = node("p", "");
        let at = 0;
        for (const m of line.matchAll(/\[([^\]]+)\]\(([^)\s]+)\)/g)) {
            p.append(line.slice(at, m.index), Object.assign(node("span", "cx-link", m[1]), { title: m[2] }));
            at = m.index + m[0].length;
        }
        p.append(line.slice(at));
        el.append(p);
    }
    return el;
}

// One item in full: its fetched text once fill() has it, its snippet until then.
function detail(item) {
    const text = texts.get(item.id) ?? item.snippet;
    const [title = KINDS[item.feeder], ...rest] = lines(item, text);
    const url = rest.find(looksUrl);
    const body = text.trim().split("\n").slice(1).map(l => l.trimEnd()).filter(l => l.trim() !== url)
        .join("\n").replace(/\n{3,}/g, "\n\n").trim();
    const el = node("article", "cx-item");
    el.dataset.id = item.id;
    el.append(wrap(node("header", "cx-meta"), icon(item),
        node("span", "cx-app", appName(item)), node("span", "cx-kind", KINDS[item.feeder]), node("span", "cx-at", hhmm(new Date(item.at)))));
    el.append(node("h2", "cx-title", title));
    if (url) el.append(Object.assign(node("p", "cx-url", url), { title: url }));
    if (body) el.append(prose(body));
    return el;
}

function context(range) {
    const rows = range.items.map(item => {
        const b = button(`cx-row${item.id === target ? " is-target" : ""}`);
        b.append(icon(item), wrap(node("span", "cx-row-text"),
            node("span", "cx-row-title", lines(item)[0] || KINDS[item.feeder]),
            node("span", "cx-row-meta", `${appName(item)} · ${hhmm(new Date(item.at))}`)));
        b.addEventListener("click", () => { target = item.id; draw(); reveal(motion()); });
        return b;
    });
    return [column("context", "cx", null, ...range.items.map(detail)),
        column("apps", "cx-apps", node("h2", "col-label", "In this range"), ...rows)];
}

// A fixed head over a body that scrolls on its own; draw() keeps each body's place by name.
function column(name, cls, head, ...body) {
    const scroll = wrap(node("div", "col-scroll"), ...body);
    scroll.dataset.col = name;
    return wrap(node("section", `col ${cls}`), ...(head ? [head] : []), scroll);
}

function field(icon, placeholder, onEnter) {
    const input = Object.assign(node("input", "text-field-input"), { type: "text", placeholder, spellcheck: false, autocomplete: "off" });
    input.setAttribute("aria-label", placeholder);
    input.addEventListener("keydown", e => e.key === "Enter" && onEnter(input));
    return wrap(node("label", "text-field"), img(icon, "text-field-glyph"), input);
}

function journalRow(st) {
    if (st.continuity === "healthy") return [{ title: "Journal", detail: `Continuous since ${clock(st.continuous_since)}` }];
    if (st.continuity === "gap") return [{ title: "Journal", detail: `Gap since ${clock(st.gap.since)}` }];
    return [{ title: "Journal", detail: CAPTURE_OFF }];
}

// The toolbar pill says whether fatfish is capturing; its tooltip carries the journal and source lines.
function statusPill() {
    const st = state?.status;
    const live = st?.sources.filter(s => s.state === "live").length || 0;
    const on = !!st?.capture_enabled && live > 0 && !st.paused && st.continuity !== "gap";
    const text = !state ? "" : !st ? "Status unavailable" : st.paused ? "Paused" : st.continuity === "gap" ? "Gap"
        : on ? `Capturing · ${live} source${live === 1 ? "" : "s"}` : "Capture is off";
    const el = node("span", `app-status${on ? " is-live" : ""}`, text);
    el.title = !st ? (state?.statusErr || []).join("\n")
        : [...journalRow(st).map(r => `${r.title}: ${r.detail}`), ...st.sources.map(s => `${s.label}: ${sourceRow(s, st.generated_at).meta || "Failed"}`)].join("\n");
    el.hidden = !text;
    return el;
}

function chips(items) {
    const el = node("div", "tl-chips");
    el.setAttribute("role", "toolbar");
    el.setAttribute("aria-label", "Show");
    for (const [k, name] of FILTERS) {
        const n = k === "all" ? items.length : items.filter(i => i.feeder === k).length;
        const b = button(`tl-chip${filter === k ? " is-on" : ""}`);
        b.setAttribute("aria-pressed", String(filter === k));
        b.setAttribute("aria-label", `${name}, ${count(n)}`);
        b.append(...(k === "all" ? [] : [img(TYPES[k][1])]), node("span", "tl-chip-label", name), node("span", "tl-chip-n", String(n)));
        b.addEventListener("click", () => { filter = k; scrolled.timeline = 0; draw(); });
        el.append(b);
    }
    return el;
}

// Where you are: the timeline (or the matches) in Browse, the range in Context.
function heading(range, all) {
    if (range) {
        const date = new Date(range.start).toLocaleDateString([], { weekday: "long", month: "long", day: "numeric" });
        return [back, node("h1", "app-title is-time", rangeLabel(range)), node("p", "app-caption", `${date} · ${count(range.items.length)}`)];
    }
    return query ? [node("h1", "app-title", `Matches for “${query}”`), node("p", "app-caption", count(state?.items.length || 0))] : [];
}

let query = "";
let filter = "all";
let selected = null;
let target = null;
let state = null;
const texts = new Map();
const scrolled = {};
const notice = node("p", "app-notice");
const where = node("div", "app-where");
const back = Object.assign(button("app-back"), { ariaLabel: "Back to the timeline" });
back.append(img("chevron-left"));
back.addEventListener("click", home);
const search = field("search", "Search", input => setQuery(input.value.trim()));
const searchInput = search.querySelector("input");
const clear = Object.assign(button("app-clear"), { ariaLabel: "Clear search", tabIndex: -1 });
clear.append(img("close"));
clear.addEventListener("click", () => setQuery(""));
search.append(node("kbd", "app-kbd", "/"), clear);
const note = field("notes", "Write a note and press Return", addNote);
const noteBar = wrap(node("div", "app-note-bar"), note, notice);
noteBar.hidden = true;
const plus = Object.assign(button("app-plus"), { ariaLabel: "New note" });
plus.append(img("plus"));
plus.addEventListener("click", newNote);
// The fish turns and winks once per hover, finishing its turn even if the pointer leaves (app.css).
const mark = node("span", "app-mark");
mark.setAttribute("role", "img");
mark.setAttribute("aria-label", "fatfish");
mark.addEventListener("mouseenter", () => mark.classList.add("is-turning"));
mark.addEventListener("animationend", () => mark.classList.remove("is-turning"));
let pill = node("span");
const bar = wrap(node("div", "app-top"), mark, where, pill, search, plus);

function draw() {
    for (const el of document.querySelectorAll("[data-col]")) scrolled[el.dataset.col] = el.scrollTop;
    const focused = document.activeElement;
    const items = state?.items || [];
    const all = ranges(filter === "all" ? items : items.filter(i => i.feeder === filter));
    const range = all.find(r => r.start === selected);
    if (!range) selected = target = null;
    where.replaceChildren(...heading(range, all));
    pill.replaceWith(pill = statusPill());
    const columns = range ? [column("rail", "tl-rail", null, timeline(all, true)), ...context(range)] : [
        column("timeline", "tl-col", wrap(node("div", "tl-head"), noteBar, ...(state && items.length ? [chips(items)] : [])),
            !state ? loading() : all.length ? timeline(all, false) : empty()),
    ];
    const frame = app("live", columns, null, bar);
    frame.classList.add("is-live");
    if (range) frame.classList.add("is-context");
    document.getElementById("app").replaceChildren(frame);
    for (const el of document.querySelectorAll("[data-col]")) el.scrollTop = scrolled[el.dataset.col] || 0;
    // A redrawn range keeps keyboard focus by its start time.
    const again = focused?.isConnected ? focused : document.querySelector(`.tl-range[data-start="${focused?.dataset?.start}"]`);
    if (again && again !== document.activeElement) again.focus({ preventScroll: true });
    document.querySelector(".tl-range.is-selected")?.scrollIntoView({ block: "nearest" });
}

// Browse and Context swap at once and the reading column slides in from the right (app.css). A
// transition the page skips (a hidden window) still draws, so its rejected `ready` is not an error.
// Redrawing mid-transition would cut it short, so fill() waits for `settled`.
let settled = Promise.resolve();
function swap() {
    if (!document.startViewTransition) return Promise.resolve(draw());
    const t = document.startViewTransition(draw);
    t.ready.catch(() => {});
    settled = t.finished;
    return t.updateCallbackDone;
}

const reveal = (behavior = "auto") => target
    && [...document.querySelectorAll(".cx-item")].find(el => el.dataset.id === target)?.scrollIntoView({ block: "start", behavior });

// A range opens at once with snippets, then shows each item's full text when fill() has it.
async function openRange(start, id = null) {
    const entering = selected === null;
    selected = start;
    target = id;
    scrolled.context = 0;
    await swap();
    if (entering) document.querySelector(".tl-range.is-selected")?.scrollIntoView({ block: "center" });
    reveal();
    const range = ranges(state.items).find(r => r.start === start);
    if (range) await fill(range);
    if (selected === start) reveal();
}

// Full text from fatfish show, once per item. An item it can't show keeps its snippet.
async function fill(range) {
    const missing = range.items.filter(item => !texts.has(item.id));
    if (!missing.length) return;
    await Promise.all(missing.map(item => cli({ cmd: "show", id: item.id }).then(r => {
        const text = r.code ? null : JSON.parse(r.out).text;
        if (typeof text === "string") texts.set(item.id, text);
    }).catch(() => {})));
    await settled;
    if (selected === range.start) draw();
}

// Back to Browse, with focus on the range you came from.
async function home() {
    const from = selected;
    selected = target = null;
    await swap();
    document.querySelector(`.tl-range[data-start="${from}"]`)?.focus({ preventScroll: true });
}

async function latest() {
    if (selected !== null) await home();
    document.querySelector('[data-col="timeline"]').scrollTo({ top: 0, behavior: motion() });
}

function setQuery(q) {
    query = searchInput.value = q;
    selected = target = null;
    scrolled.timeline = 0;
    refresh();
}

async function refresh() {
    const [st, found] = await Promise.all([cli({ cmd: "status" }), cli(query ? { cmd: "search", terms: query } : { cmd: "recent" })]);
    const status = st.out ? JSON.parse(st.out) : null;
    state = {
        status: status && status.ok !== false ? status : null,
        statusErr: errLines(st),
        items: found.code ? [] : jsonLines(found.out),
        listErr: found.code ? errLines(found)[0] : "",
    };
    draw();
    document.documentElement.dataset.ready = "1";
    const range = ranges(state.items).find(r => r.start === selected);
    if (range) fill(range);
}

// + shows the note field over the timeline; Escape in it, or saving, puts it away.
async function newNote() {
    if (selected !== null) await home();
    noteBar.hidden = false;
    note.querySelector("input").focus();
}

note.querySelector("input").addEventListener("keydown", e => {
    if (e.key === "Escape") { noteBar.hidden = true; plus.focus(); }
});

// Piped, ingest reports a rejection as a JSON code on stdout; a store it can't open says why on stderr.
async function addNote(input) {
    if (!input.value.trim()) return;
    const r = await cli({ cmd: "note", text: input.value });
    const line = r.out ? jsonLines(r.out)[0] : null;
    if (line?.status === "ok") {
        input.value = "";
        notice.textContent = "Saved";
        noteBar.hidden = true;
        setQuery("");
    } else {
        notice.textContent = `Not saved: ${line?.code === "secret_detected" ? "it looks like a secret" : line?.code || errLines(r)[0]}`;
        refresh();
    }
}

// The palette: commands that match what is typed, then journal matches for it (debounced).
const palInput = Object.assign(node("input", "pal-input"), { type: "text", placeholder: "Search the journal or run a command", spellcheck: false, autocomplete: "off" });
palInput.setAttribute("aria-label", "Command palette");
const palList = node("div", "pal-list");
palList.setAttribute("role", "listbox");
const palScrim = node("div", "app-scrim");
const hint = (k, what) => [node("kbd", "pal-key", k), what];
const palette = wrap(node("div", "pal-layer"), palScrim, wrap(node("div", "panel pal"),
    wrap(node("label", "pal-field"), img("search"), palInput), palList,
    wrap(node("p", "pal-foot"), ...hint("↑↓", "Move"), ...hint("↵", "Open"), ...hint("esc", "Close"))));
palette.hidden = true;
palScrim.addEventListener("click", closePalette);
let palFound = [], palQ = "", palOpts = [], palActive = 0, palSeq = 0, palFrom = null;
const COMMANDS = [
    { icon: "notes", title: "New note", run: newNote },
    { icon: "calendar", title: "Go to latest", run: latest },
    { icon: "refresh", title: "Refresh", run: refresh },
    { icon: "close", title: "Clear search", run: () => setQuery(""), when: () => query },
];

function paintPalette() {
    const q = palInput.value.trim();
    const find = { icon: "search", title: q ? `Search for “${q}”` : "Search", run: () => q ? setQuery(q) : searchInput.focus() };
    const cmds = COMMANDS.filter(c => (!c.when || c.when()) && c.title.toLowerCase().includes(q.toLowerCase()));
    palOpts = [];
    const option = (lead, title, meta, run) => {
        const b = Object.assign(button("pal-item"), { tabIndex: -1 });
        const i = palOpts.length;
        b.setAttribute("role", "option");
        b.append(lead, node("span", "pal-title", title), ...(meta ? [node("span", "pal-meta", meta)] : []));
        b.addEventListener("mousemove", () => i !== palActive && activate(i));
        b.addEventListener("click", () => { closePalette(); run(); });
        palOpts.push(b);
        return b;
    };
    const kids = [node("p", "pal-group", "Commands"),
        ...(q ? [...cmds, find] : [find, ...cmds]).map(c => option(wrap(node("span", "tl-icon"), img(c.icon)), c.title, "", c.run))];
    if (q) {
        kids.push(node("p", "pal-group", "Journal"));
        if (!palFound.length) kids.push(node("p", "pal-none", palQ === q ? "No matches" : "Searching…"));
        kids.push(...palFound.slice(0, 8).map(item =>
            option(icon(item), lines(item)[0] || KINDS[item.feeder], `${appName(item)} · ${clock(item.at)}`, () => openItem(item))));
    }
    palList.replaceChildren(...kids);
    activate(Math.min(palActive, palOpts.length - 1));
}

function activate(i) {
    palActive = (i + palOpts.length) % palOpts.length;
    palOpts.forEach((b, j) => {
        b.classList.toggle("is-active", j === palActive);
        b.setAttribute("aria-selected", j === palActive);
    });
    palOpts[palActive].scrollIntoView({ block: "nearest" });
}

// A match opens its range among the loaded items, or else among the matches it came from.
function openItem(item) {
    if (!state?.items.some(i => i.id === item.id)) {
        query = searchInput.value = palQ;
        state = { status: null, statusErr: [], ...state, items: palFound, listErr: "" };
        scrolled.timeline = 0;
    }
    openRange(slot(item.at), item.id);
}

function openPalette() {
    palFrom = document.activeElement;
    palette.hidden = false;
    document.getElementById("app").inert = true;
    palInput.value = "";
    palFound = [];
    palQ = "";
    palActive = 0;
    palSeq++;
    paintPalette();
    palInput.focus();
}

function closePalette() {
    palette.hidden = true;
    document.getElementById("app").inert = false;
    if (palFrom?.isConnected) palFrom.focus({ preventScroll: true });
}

palInput.addEventListener("input", () => {
    const q = palInput.value.trim(), seq = ++palSeq;
    palActive = 0;
    if (!q) palFound = [];
    paintPalette();
    if (q) setTimeout(async () => {
        if (seq !== palSeq) return;
        const r = await cli({ cmd: "search", terms: q }).catch(() => null);
        if (seq !== palSeq) return;
        palFound = r && !r.code ? jsonLines(r.out) : [];
        palQ = q;
        paintPalette();
    }, 150);
});

palInput.addEventListener("keydown", e => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        activate(palActive + (e.key === "ArrowDown" ? 1 : -1));
    } else if (e.key === "Enter" && !e.isComposing) {
        e.preventDefault();
        palOpts[palActive].click();
    } else if (e.key === "Escape") closePalette();
});

searchInput.addEventListener("keydown", e => {
    if (e.key !== "Escape") return;
    searchInput.blur();
    if (query) setQuery("");
    else searchInput.value = "";
});

// Up and down move between rows. Space is held for the bucket preview (BRA-282 PR 3), so for now
// it does nothing rather than open the range; Enter and click open it.
function rowKey(e) {
    if (e.key === " ") return e.preventDefault();
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    const rows = [...document.querySelectorAll(".tl:not(.is-rail) .tl-range")];
    rows[rows.indexOf(e.target) + (e.key === "ArrowDown" ? 1 : -1)]?.focus();
}

fixtures({}).then(() => {
    document.body.append(palette);
    window.addEventListener("focus", refresh);
    window.addEventListener("keydown", e => {
        const mod = e.metaKey || e.ctrlKey;
        if (mod && e.key.toLowerCase() === "k") {
            e.preventDefault();
            return palette.hidden ? openPalette() : closePalette();
        }
        if (!palette.hidden || e.target.closest?.("input, textarea")) return;
        if (e.key === "/" && !mod && !e.altKey) {
            e.preventDefault();
            searchInput.focus();
        } else if (e.key === "Escape" && selected !== null) home();
        else if (e.target.classList?.contains("tl-range") && !e.target.closest(".is-rail")) rowKey(e);
    });
    draw();
    refresh();
});
