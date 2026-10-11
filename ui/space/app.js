/* The live fatfish window (native/App.swift): a timeline over the installed fatfish CLI.
   Browse groups items into fixed 15-minute ranges; selecting one moves the timeline to the left
   rail and opens the range's items in full. */
const cli = message => window.webkit.messageHandlers.fatfish.postMessage(message);
const jsonLines = out => out.split("\n").filter(Boolean).map(l => JSON.parse(l));
const errLines = r => r.err.replace(/\n$/, "").split("\n");
const RANGE_MS = 15 * 60 * 1000;
const KINDS = { git: "Commit", note: "Note", window: "Window capture" };
const GLYPHS = { git: "git", note: "notes", window: "archive" };

const hhmm = d => d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });

function clock(t) {
    const d = new Date(t);
    return d.toDateString() === new Date().toDateString() ? hhmm(d) : d.toLocaleDateString([], { month: "short", day: "numeric" });
}

function dayLabel(d) {
    const days = Math.round((new Date().setHours(0, 0, 0, 0) - new Date(d).setHours(0, 0, 0, 0)) / 864e5);
    return days === 0 ? "Today" : days === 1 ? "Yesterday" : d.toLocaleDateString([], { weekday: "short", month: "short", day: "numeric" });
}

const appName = item => item.feeder === "note" ? item.locator || "Notes" : item.locator || KINDS[item.feeder];
// A window title often ends with " - <app name>"; the icon already says which app.
const untitled = (item, line) => item.feeder === "window" && line.endsWith(` - ${item.locator}`)
    ? line.slice(0, -item.locator.length - 3) : line;
const lines = item => item.snippet.split("\n").map(l => l.trim()).filter(Boolean).map((l, i) => i ? l : untitled(item, l));
const looksUrl = l => /^[a-z][a-z0-9+.-]*:\/\/\S+$|^[\w-]+(\.[\w-]+)+\/\S*$/i.test(l);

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

// Newest first in, newest first out: one range per fixed 15-minute slot of local time.
function ranges(items) {
    const out = [];
    for (const item of items) {
        const at = new Date(item.at);
        const start = Math.floor(at.getTime() / RANGE_MS) * RANGE_MS;
        const last = out[out.length - 1];
        if (last?.start === start) last.items.push(item);
        else out.push({ start, items: [item] });
    }
    return out;
}

function cluster(range, max = 3) {
    const seen = new Map();
    for (const item of range.items) seen.set(appName(item), seen.get(appName(item)) || item);
    const apps = [...seen.values()];
    const el = node("span", "tl-cluster");
    el.append(...apps.slice(0, max).map(icon));
    if (apps.length > max) el.append(node("span", "tl-more", `+${apps.length - max}`));
    return { el, names: [...seen.keys()] };
}

function rangeLabel(range) {
    return `${hhmm(new Date(range.start))}–${hhmm(new Date(range.start + RANGE_MS))}`;
}

function timeline(all, compact) {
    const el = node("div", `tl${compact ? " is-rail" : ""}`);
    let day = "";
    for (const range of all) {
        const label = dayLabel(new Date(range.start));
        if (label !== day) el.append(node("p", "tl-day", (day = label)));
        const { el: icons, names } = cluster(range, compact ? 2 : 3);
        const b = Object.assign(node("button", `tl-range${range.start === selected ? " is-selected" : ""}`), { type: "button" });
        b.append(node("span", "tl-time", compact ? hhmm(new Date(range.start)) : rangeLabel(range)), icons);
        if (!compact) {
            const n = range.items.length;
            const more = names.length > 2 ? ` +${names.length - 2}` : "";
            b.append(wrap(node("span", "tl-text"),
                node("span", "tl-title", lines(range.items[0])[0] || KINDS[range.items[0].feeder]),
                node("span", "tl-detail", `${names.slice(0, 2).join(", ")}${more} · ${n} item${n === 1 ? "" : "s"}`)));
        }
        b.addEventListener("click", () => { selected = range.start; draw(); });
        el.append(b);
    }
    return el;
}

function detail(item) {
    const [title = KINDS[item.feeder], ...rest] = lines(item);
    const url = rest.find(looksUrl);
    const body = rest.filter(l => l !== url).join("\n");
    const el = node("article", "cx-item");
    el.append(wrap(node("div", "cx-head"), icon(item),
        node("span", "cx-app", appName(item)), node("span", "cx-kind", KINDS[item.feeder]), node("span", "cx-at", clock(item.at))));
    el.append(node("h2", "cx-title", title));
    if (url) el.append(node("p", "cx-url", url));
    if (body) el.append(node("p", "cx-body", body));
    return el;
}

function context(range) {
    const n = range.items.length;
    const day = new Date(range.start).toLocaleDateString([], { weekday: "long", month: "long", day: "numeric" });
    const back = Object.assign(node("button", "cx-back"), { type: "button", ariaLabel: "Back to the timeline" });
    back.append(img("chevron-left"));
    back.addEventListener("click", () => { selected = null; draw(); });
    const main = wrap(node("section", "cx"),
        wrap(node("div", "cx-top"), back, wrap(node("div", ""), node("h1", "cx-range", rangeLabel(range)), node("p", "cx-sub", `${day} · ${n} item${n === 1 ? "" : "s"}`))),
        ...range.items.map(detail));
    const apps = wrap(node("aside", "cx-apps"), label("In this range"),
        ...range.items.map(item => wrap(node("div", "cx-app-row"), icon(item), node("span", "cx-app-name", appName(item)), node("span", "cx-at", clock(item.at)))));
    return [main, apps];
}

function field(icon, placeholder, onEnter) {
    const input = Object.assign(node("input", "text-field-input"), { type: "text", placeholder, spellcheck: false, autocomplete: "off" });
    input.setAttribute("aria-label", placeholder);
    input.addEventListener("keydown", e => e.key === "Enter" && onEnter(input));
    return wrap(node("label", "text-field"), img(icon, "text-field-glyph"), input);
}

function journalRow(st) {
    if (st.continuity === "healthy") {
        return [row({ icon: "folder", title: "Journal", detail: `Continuous since ${clock(st.continuous_since)}`, meta: "Healthy", live: true })];
    }
    if (st.continuity === "gap") {
        return [row({ icon: "folder", title: "Journal", detail: `Gap since ${clock(st.gap.since)}`, meta: "Gap", gap: true })];
    }
    return [];
}

let query = "";
let selected = null;
let state = { status: null, statusErr: [], items: [], listErr: "" };
const notice = node("p", "app-notice");
const search = field("search", "Search", input => { query = input.value.trim(); selected = null; refresh(); });
const note = field("notes", "Write a note and press Return", addNote);

function draw() {
    const all = ranges(state.items);
    const range = all.find(r => r.start === selected);
    if (!range) selected = null;
    const empty = row({ icon: "more-muted", title: state.listErr || (query ? "No matches" : "Nothing yet"), disabled: true });
    let columns;
    if (range) {
        columns = [timeline(all, true), ...context(range)];
    } else {
        const side = panel(...(state.status
            ? [header("fatfish", state.status.continuity ? [STORED] : [STORED, CAPTURE_OFF], false), ...journalRow(state.status)]
            : state.statusErr.map(l => node("p", "app-notice", l))), label("Note"), note, notice);
        columns = [
            wrap(node("section", "tl-col"), label(query ? `Matches for ${query}` : "Timeline"), all.length ? timeline(all, false) : empty),
            wrap(node("div", "side-col"), side, ...(state.status ? [sourcesPanel(null, state.status)] : [])),
        ];
    }
    const top = wrap(node("div", "app-top"), node("p", "app-wordmark", "fatfish"), search,
        wrap(node("div", "app-device"), img("lock"), node("span", "", STORED)));
    const frame = app("live", columns, null, top);
    frame.classList.add("is-live");
    if (range) frame.classList.add("is-context");
    document.getElementById("app").replaceChildren(frame);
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
}

// Piped, ingest reports a rejection as a JSON code on stdout; a store it can't open says why on stderr.
async function addNote(input) {
    if (!input.value.trim()) return;
    const r = await cli({ cmd: "note", text: input.value });
    const line = r.out ? jsonLines(r.out)[0] : null;
    if (line?.status === "ok") {
        input.value = search.querySelector("input").value = query = "";
        notice.textContent = "Saved";
    } else {
        notice.textContent = `Not saved: ${line?.code === "secret_detected" ? "it looks like a secret" : line?.code || errLines(r)[0]}`;
    }
    refresh();
}

fixtures({}).then(() => {
    window.addEventListener("focus", refresh);
    window.addEventListener("keydown", e => e.key === "Escape" && selected !== null && (selected = null, draw()));
    refresh();
});
