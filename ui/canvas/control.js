/* Row A: today's ui/space window (app-frame.js + app.js, unchanged) over a stand-in for
   native/App.swift's message handler, fed the same synthetic afternoon as the explorations.
   Nothing is read from a journal and nothing is written: a note lives in this page's memory. */
import { MOMENTS } from "./data.js";
import { wheelOwner } from "./scroll.js";

// Wall-clock times on today's (or yesterday's) date, so the app's own Today/Yesterday labels hold.
// Local time with its offset, as the status goldens carry it: app-frame.js reads the clock straight
// from the string.
const pad = n => String(Math.abs(n)).padStart(2, "0");
const at = (day, hm) => {
    const d = new Date();
    d.setDate(d.getDate() - day);
    d.setHours(...hm.split(":").map(Number), 0, 0);
    const off = -d.getTimezoneOffset();
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}:00${off < 0 ? "-" : "+"}${pad(Math.trunc(off / 60))}:${pad(off % 60)}`;
};

const items = MOMENTS.flatMap(m => m.items.map(i => ({
    id: i.id, feeder: i.feeder, locator: i.locator, at: at(m.day, i.at),
    snippet: i.feeder === "window" ? `${i.title} - ${i.locator}${i.url ? `\n${i.url}` : ""}` : i.title,
    body: i.body || "",
})));

const status = {
    v: 1, generated_at: at(0, "14:40"), stored_on: "this_device", encrypted: true, capture_enabled: true,
    continuity: "healthy", continuous_since: at(5, "09:12"), paused: null, gap: null,
    sources: [
        { id: "git", label: "Git", state: "live", detail: "3 repos", last_event_at: at(0, "14:28"), failed_at: null },
        { id: "window", label: "Window captures", state: "live", detail: "This machine", last_event_at: at(0, "14:21"), failed_at: null },
        { id: "note", label: "Notes", state: "idle", detail: "This machine", last_event_at: at(0, "11:40"), failed_at: null },
    ],
};

const ok = out => ({ code: 0, out, err: "" });
const jsonl = list => list.map(({ body, ...i }) => JSON.stringify(i)).join("\n") + "\n";

function reply(m) {
    if (m.cmd === "status") return ok(JSON.stringify(status));
    if (m.cmd === "recent") return ok(jsonl(items));
    if (m.cmd === "search") {
        const hits = items.filter(i => `${i.snippet}\n${i.body}`.toLowerCase().includes(m.terms.toLowerCase()));
        return hits.length ? ok(jsonl(hits)) : { code: 1, out: "", err: "no matches\n" };
    }
    if (m.cmd === "show") {
        const i = items.find(x => x.id === m.id);
        return ok(JSON.stringify({ text: `${i.snippet}\n\n${i.body}` }));
    }
    if (m.cmd === "note") {
        items.unshift({ id: `note-${items.length}`, feeder: "note", locator: "Notes", at: new Date().toISOString(), snippet: m.text, body: "" });
        return ok(`${JSON.stringify({ status: "ok" })}\n`);
    }
    return { code: 1, out: "", err: "not in the canvas\n" };
}

window.webkit = { messageHandlers: { fatfish: { postMessage: m => Promise.resolve(reply(m)) } } };

// Wheel this window can't scroll goes to the canvas, in this window's coordinates.
const route = wheelOwner(null);
addEventListener("wheel", e => {
    const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? innerHeight : 1;
    const dx = e.deltaX * unit, dy = e.deltaY * unit;
    const zoom = e.ctrlKey || e.metaKey;
    if (!zoom && route(e, dx, dy) === "native") return;
    e.preventDefault();
    parent.postMessage({ fatfishCanvasWheel: { zoom, dx, dy, x: e.clientX, y: e.clientY } }, location.origin);
}, { passive: false });

const load = src => new Promise((resolve, reject) => document.head.append(Object.assign(document.createElement("script"), { src, onload: resolve, onerror: reject })));
await load("app-frame.js");
await load("app.js");

// ?view=preview presses Space on the first range; ?view=reading opens it (as the plates do).
const view = new URLSearchParams(location.search).get("view");
await new Promise(resolve => {
    const t = setInterval(() => document.documentElement.dataset.ready === "1" && (clearInterval(t), resolve()), 20);
});
const first = document.querySelector(".tl-range");
if (view === "preview") first.dispatchEvent(new KeyboardEvent("keydown", { key: " ", bubbles: true }));
if (view === "reading") first.click();
