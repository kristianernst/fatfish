// The live window's status path (ui/space/app-frame.js + app.js) and the status
// plate's copy of it (ui/space/status.html) must render every CLI source state,
// including a fresh journal whose source is enabled but has never stored
// anything (state "enabled", last_event_at and failed_at both null). Run by
// scripts/test-space-status.sh; needs Node, no DOM beyond createElement.
import assert from "node:assert/strict";
import fs from "node:fs";
import vm from "node:vm";

const read = p => fs.readFileSync(new URL(`../${p}`, import.meta.url), "utf8");
const now = "2026-10-08T15:00:00+02:00";
const enabled = JSON.parse(read("tests/fixtures/bra188/status-enabled.json"));
assert.equal(enabled.sources[0].state, "enabled");
assert.equal(enabled.sources[0].last_event_at, null);
assert.equal(enabled.sources[0].failed_at, null);

const ctx = { console, document: { createElement: tag => ({ tag }) } };
vm.createContext(ctx);
const run = code => vm.runInContext(code, ctx);

// app-frame.js: the shared sourceRow, plus app.js's clock / journalRow /
// statusPill sliced out (app.js itself needs a full page to load).
run(read("ui/space/app-frame.js"));
const appJs = read("ui/space/app.js");
run(appJs.slice(appJs.indexOf("function clock(t)"), appJs.indexOf("// Today,")));
run("const hhmm = () => '15:00'; let state = null;");
run(appJs.slice(appJs.indexOf("function journalRow"), appJs.indexOf("function chips")));

const row = s => run(`sourceRow(${JSON.stringify(s)}, ${JSON.stringify(now)})`);
// JSON compare: row() returns an object from the vm realm, not this realm.
assert.equal(JSON.stringify(row(enabled.sources[0])), JSON.stringify({ icon: "notes", title: "Notes", detail: "This machine", meta: "Enabled" }));
const base = { id: "note", label: "Notes", detail: "This machine", last_event_at: null, failed_at: null };
assert.equal(row({ ...base, state: "idle" }).meta, "Idle, last event -");
assert.equal(row({ ...base, state: "failed" }).detail, "This machine");
assert.equal(row({ ...base, state: "paused" }).meta, "Paused");
assert.equal(row({ ...base, id: "git", label: "Git", state: "off", detail: "fatfish source enable notes" }).meta, "Off");
assert.equal(row({ ...base, state: "live" }).meta, "Live");
assert.equal(row(null).meta, undefined);
assert.equal(run(`when(null, ${JSON.stringify(now)})`), "-");
assert.equal(run(`when(${JSON.stringify(now)}, null)`), "-");
assert.equal(run("clock(null)"), "-");
assert.equal(run("clock('not a time')"), "-");

// draw() dies here on the old code: statusPill() over the enabled fixture.
run(`CAPTURE_OFF = "Capture is off until you connect a source"; state = { status: ${JSON.stringify(enabled)}, statusErr: [] };`);
const pill = run("statusPill()");
assert.match(pill.title, /Notes: Enabled/);
assert.doesNotThrow(() => run("journalRow({ continuity: 'gap', gap: null })"));
assert.doesNotThrow(() => run("journalRow({ continuity: 'healthy', continuous_since: null })"));
run("state = { status: { ...state.status, sources: null, gap: null, continuous_since: null }, statusErr: [] };");
assert.doesNotThrow(() => run("statusPill()"));

// status.html carries its own copy of the helpers; exercise that copy too.
const plate = { console };
vm.createContext(plate);
const runPlate = code => vm.runInContext(code, plate);
const html = read("ui/space/status.html");
runPlate(html.slice(html.indexOf("const MONTHS"), html.indexOf("function journalRow")));
assert.equal(runPlate(`sourceRow(${JSON.stringify(enabled.sources[0])}, ${JSON.stringify(now)}).meta`), "Enabled");
assert.equal(runPlate(`when(null, ${JSON.stringify(now)})`), "-");

console.log("test-space-status: ok (enabled-but-empty source renders; null times do not throw)");
