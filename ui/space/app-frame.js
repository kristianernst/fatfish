/* Shared fatfish app-frame helpers for the ui/space plates. Synthetic only. */
// The CLI's own lines come from the goldens in fixtures/. fixtures() reads status-empty.txt for the
// lines every plate shares (STORED, CAPTURE_OFF, the Not set up block), then a page's own files by key.
let STORED, CAPTURE_OFF, STATUS_EMPTY, NOT_SET_UP;
const textLines = s => s.replace(/\n$/, "").split("\n");
// A golden's lines, with each 64-column status row as [label, state] so the state can be lit.
const goldenLines = s => textLines(s).map(l => (m => m && l.length === 64 ? [m[1], m[2]] : l)(l.match(/^(.*\S) {2,}(\S+)$/)));
const fixture = name => fetch(`fixtures/${name}`).then(r => {
    if (!r.ok) throw new Error(`fixtures/${name}: ${r.status}`);
    return r.text();
});
const fixtures = names => Promise.all([fixture("status-empty.txt"), ...Object.values(names).map(fixture)]).then(([empty, ...texts]) => {
    STATUS_EMPTY = textLines(empty);
    [, STORED, CAPTURE_OFF] = STATUS_EMPTY;
    NOT_SET_UP = STATUS_EMPTY.slice(STATUS_EMPTY.indexOf("", 4) + 1);
    return Object.fromEntries(Object.keys(names).map((k, i) => [k, texts[i]]));
});
const node = (tag, className = "", text = "") => Object.assign(document.createElement(tag), { className, textContent: text });
const wrap = (el, ...kids) => (el.append(...kids), el);
const img = (src, cls = "") => Object.assign(node("img", cls), { src: `icons/${src}.svg`, width: 20, height: 20, alt: "" });

// A terminal block on a first-run or status-context cell. A status row ([left, right]) is 64
// columns; a block with a line over 86 columns spans the card's two columns (app-frame.css).
const termBlock = lines => node("div", lines.some(l => (Array.isArray(l) ? 64 : l.length) > 86) ? "first-block is-wide" : "first-block");

function label(text, caption) {
    const el = node("div", "section-label");
    el.append(node("p", "section-label-label", text));
    if (caption) el.append(node("p", "section-label-caption", caption));
    return el;
}

function header(title, captions, more, pill) {
    const el = node("div", "app-header");
    const sec = label(title);
    if (captions?.length) {
        const cap = node("p", "section-label-caption");
        captions.forEach((c, i) => {
            if (i) cap.append(document.createElement("br"));
            cap.append(document.createTextNode(c));
        });
        sec.append(cap);
    }
    el.append(sec);
    if (pill) el.append(node("span", "app-pill", pill));
    if (more) {
        const b = Object.assign(node("button", "icon-button is-quiet"), { type: "button", ariaLabel: "More" });
        b.append(img("more", "icon-button-glyph"));
        el.append(b);
    }
    return el;
}

function row(r) {
    const b = Object.assign(node("button", `row${r.gap ? " is-gap" : ""}${r.disabled ? " is-disabled" : ""}`), {
        type: "button",
        disabled: !!r.disabled,
    });
    const mark = node("span", "row-mark");
    mark.append(img(r.icon));
    const text = node("span", "row-text");
    text.append(node("span", "row-title", r.title));
    if (r.detail) text.append(node("span", "row-secondary", r.detail));
    b.append(mark, text);
    if (r.meta) b.append(node("span", `row-meta${r.live ? " is-live" : ""}`, r.meta));
    if (r.chevron) {
        const ch = Object.assign(node("span", "row-chevron"), { ariaHidden: "true" });
        ch.append(img("chevron-muted", "chevron-rest"), img("chevron", "chevron-hover"));
        b.append(ch);
    }
    return b;
}

function topBar(marker) {
    return wrap(node("div", "app-top"),
        node("p", "app-wordmark", "fatfish"),
        ...(marker ? [node("span", "app-marker", marker)] : []),
        wrap(node("div", "app-device"), img("lock"), node("span", "", STORED)));
}

function panel(...kids) {
    return wrap(node("section", "panel app-panel"), ...kids);
}

function detailPanel(...kids) {
    return wrap(node("section", "panel app-panel is-detail"), ...kids);
}

function parked() {
    return [
        label("Not set up"),
        row({ icon: "terminal-muted", title: "Shell", detail: "Parked", disabled: true }),
        row({ icon: "agent-muted", title: "Agent transcripts", detail: "Parked", disabled: true }),
        row({ icon: "editor-muted", title: "Editor extension", detail: "Not installed", disabled: true }),
        row({ icon: "browser-muted", title: "Browser extension", detail: "Not installed", disabled: true }),
    ];
}

const RECENT_LIVE = [
    { icon: "git", title: "fatfish", detail: "42 events, git + note", meta: "4m", chevron: true },
    { icon: "notes", title: "site", detail: "3 notes", meta: "1h", chevron: true },
];
const RECENT_DONE = [
    { icon: "git", title: "fatfish", detail: "40 events, git", meta: "4m", chevron: true },
    { icon: "git", title: "infra", detail: "6 events, git", meta: "2h", chevron: true },
];
const REPOS_LIVE = [
    { icon: "folder", title: "fatfish", detail: "Last event 14:56" },
    { icon: "folder", title: "site", detail: "Last event Oct 7 14:02" },
    { icon: "folder", title: "infra", detail: "Last event Oct 6 09:12" },
];
const REPOS_GAP = [
    { icon: "folder", title: "fatfish", detail: "Last event 09:38" },
    { icon: "folder", title: "site", detail: "Last event Oct 7 14:02" },
    { icon: "folder", title: "infra", detail: "Last event Oct 6 09:12" },
];

function overviewHealthy(recent = RECENT_LIVE, since = "Oct 1") {
    return panel(
        header("fatfish", [STORED], true),
        row({ icon: "folder", title: "Journal", detail: `Continuous since ${since}, no gaps`, meta: "Healthy", live: true }),
        label("Recent sessions"),
        ...recent.map(row),
    );
}

function overviewGap() {
    return panel(
        header("fatfish", [STORED], true),
        row({ icon: "folder", title: "Journal", detail: "Gap since 09:40, git feeder failed", meta: "Gap", gap: true }),
        row({ icon: "git", title: "Git", detail: "Failed at 09:40", chevron: true }),
        label("Recent sessions"),
        ...RECENT_LIVE.map(row),
    );
}

function overviewEmpty() {
    return panel(
        header("fatfish", [STORED, CAPTURE_OFF], true),
        label("Recent sessions"),
        row({ icon: "more-muted", title: "Nothing captured yet", detail: "Connect git to start", disabled: true }),
    );
}

// Fixture times carry the local offset, so read the wall clock straight from the string (as status.html does).
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const SOURCE_ICONS = { git: "git", note: "notes", window: "archive",shell: "terminal-muted", transcript: "agent-muted", editor: "editor-muted", browser: "browser-muted" };
const sameDay = (t, now) => t.slice(0, 10) === now.slice(0, 10);
const date = t => `${MONTHS[t.slice(5, 7) - 1]} ${+t.slice(8, 10)}`;
const when = (t, now) => sameDay(t, now) ? t.slice(11, 16) : `${date(t)} ${t.slice(11, 16)}`;
const since = (t, now) => sameDay(t, now) ? t.slice(11, 16) : date(t);

// One Sources row from a status fixture source.
function sourceRow(s, now) {
    const r = { icon: SOURCE_ICONS[s.id], title: s.label };
    if (s.state === "live") return { ...r, detail: s.detail, meta: "Live", live: true };
    if (s.state === "idle") return { ...r, detail: s.detail, meta: `Idle, last event ${when(s.last_event_at, now)}` };
    if (s.state === "failed") return { ...r, detail: `Failed at ${when(s.failed_at, now)}`, chevron: true };
    if (s.state === "not_connected") return { ...r, detail: "Not connected", chevron: true };
    return { ...r, detail: s.state === "parked" ? "Parked" : "Not installed", disabled: true };
}

// With a status fixture the rows show what the data says (gap reads fixtures/status-gap.json).
function sourcesPanel(kind, status) {
    const kids = [header("Sources", ["Pluggable, and kept on this machine"], false)];
    if (status) {
        const rows = status.sources.map(s => sourceRow(s, status.generated_at));
        return panel(...kids, ...rows.filter(r => !r.disabled).map(row), label("Not set up"), ...rows.filter(r => r.disabled).map(row));
    }
    if (kind === "gap") throw new Error('sourcesPanel("gap") reads its rows from fixtures/status-gap.json');
    if (kind === "live") {
        kids.push(
            row({ icon: "git", title: "Git", detail: "3 repos", meta: "Live", live: true }),
            row({ icon: "notes", title: "Notes", detail: "This machine", meta: "Live", live: true }),
        );
    } else if (kind === "done") {
        kids.push(
            row({ icon: "git", title: "Git", detail: "3 repos", meta: "Live", live: true }),
            row({ icon: "notes", title: "Notes", detail: "This machine, 0 items", meta: "Idle" }),
        );
    } else {
        kids.push(
            row({ icon: "git", title: "Git", detail: "Not connected", chevron: true }),
            row({ icon: "notes", title: "Notes", detail: "Not connected", chevron: true }),
        );
    }
    kids.push(...parked());
    return panel(...kids);
}

function gitDetail(kind, pill) {
    if (kind === "empty") {
        return detailPanel(
            header("Git", ["Not connected"], false),
            row({ icon: "terminal", title: "Connect git to start", detail: "See fatfish ingest --help", chevron: true }),
        );
    }
    const failed = kind === "gap";
    return detailPanel(
        header("Git", [failed ? "Failed at 09:40" : "3 repos"], false, pill),
        ...(failed ? [] : [row({ icon: "git", title: "Last event", detail: "14:56", meta: "Live", live: true })]),
        label("Repos", "Folder names only, never paths"),
        ...(failed ? REPOS_GAP : REPOS_LIVE).map(row),
        label("Forget"),
        row({ icon: "trash", title: "Forget git items", detail: "Permanent. You see what goes first", chevron: true }),
    );
}

function app(id, columns, overlay, top = topBar()) {
    const frame = Object.assign(node("div", "app-frame"), { id });
    frame.append(top, wrap(node("div", "app-body"), ...columns));
    if (overlay) {
        // The done toast is non-modal: no scrim.
        if (!overlay.classList.contains("is-toast")) frame.append(node("div", "app-scrim"));
        frame.append(overlay);
    }
    return frame;
}

