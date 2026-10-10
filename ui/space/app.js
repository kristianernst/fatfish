/* The live fatfish window (native/App.swift): app-frame.js rows over the installed fatfish CLI. */
const cli = message => window.webkit.messageHandlers.fatfish.postMessage(message);
const jsonLines = out => out.split("\n").filter(Boolean).map(l => JSON.parse(l));
const errLines = r => r.err.replace(/\n$/, "").split("\n");
const FEEDER_ICONS = { git: "git", note: "notes", window: "archive" };

function clock(t) {
    const d = new Date(t);
    return d.toDateString() === new Date().toDateString()
        ? d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })
        : d.toLocaleDateString([], { month: "short", day: "numeric" });
}

function itemRow(item) {
    const detail = [item.locator, item.ref].filter(Boolean).join(" · ");
    const r = row({ icon: FEEDER_ICONS[item.feeder], title: item.snippet, detail, meta: clock(item.at) });
    r.title = item.snippet;
    return r;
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

function field(icon, placeholder, onEnter) {
    const input = Object.assign(node("input", "text-field-input"), { type: "text", placeholder, spellcheck: false, autocomplete: "off" });
    input.setAttribute("aria-label", placeholder);
    input.addEventListener("keydown", e => e.key === "Enter" && onEnter(input));
    return wrap(node("label", "text-field"), img(icon, "text-field-glyph"), input);
}

let query = "";
const overview = node("div", "app-list");
const listLabel = node("div");
const list = node("div", "app-list");
const notice = node("p", "app-notice");
const sources = node("div");

async function refresh() {
    const [st, found] = await Promise.all([cli({ cmd: "status" }), cli(query ? { cmd: "search", terms: query } : { cmd: "recent" })]);
    const status = st.out ? JSON.parse(st.out) : null;
    if (!status || status.ok === false) {
        overview.replaceChildren(...errLines(st).map(l => node("p", "app-notice", l)));
        sources.replaceChildren();
    } else {
        overview.replaceChildren(header("fatfish", status.continuity ? [STORED] : [STORED, CAPTURE_OFF], false), ...journalRow(status));
        sources.replaceChildren(sourcesPanel(null, status));
    }
    const items = found.code ? [] : jsonLines(found.out);
    listLabel.replaceChildren(label(query ? `Matches for ${query}` : "Recent"));
    list.replaceChildren(...(items.length
        ? items.map(itemRow)
        : [row({ icon: "more-muted", title: found.code ? errLines(found)[0] : query ? "No matches" : "Nothing yet", disabled: true })]));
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

const search = field("search", "Search", input => { query = input.value.trim(); refresh(); });

fixtures({}).then(() => {
    const main = panel(
        overview,
        search,
        listLabel,
        list,
        label("Note"),
        field("notes", "Write a note and press Return", addNote),
        notice,
    );
    main.classList.add("is-wide");
    const frame = app("live", [main, sources]);
    frame.classList.add("is-live");
    document.getElementById("app").append(frame);
    window.addEventListener("focus", refresh);
    refresh();
});
