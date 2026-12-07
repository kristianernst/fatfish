/* Every item on the canvas, in source. An entry: stable id, unique readable name, its preview's
   intended size, and render(frame), which mounts it with synthetic data. Saved layout can move an
   entry, never add, hide or rename one. Rows lay out top to bottom, left to right. */
import { mountTimeline, mountReading } from "./previews/timeline.js";
import { mountTopHud, mountCornerHud, mountHudStates } from "./previews/hud.js";
import { mountEdge, mountPill, mountStoryboard } from "./previews/onboard.js";
import { mountAppshot, mountProseBrief, mountSlotBrief } from "./previews/objects.js";
import { mountMenuBar } from "./previews/menubar.js";
import { mountDesk, mountOrbStates, mountHandoff, mountOrbStudy } from "./previews/orb.js";

// Row A mounts today's ui/space app unchanged, behind a stand-in bridge (control.html).
const control = (view, title) => frame => frame.append(Object.assign(document.createElement("iframe"), { src: `control.html?view=${view}`, title }));

const ROWS = [
    [
        { id: "a-browse", name: "A · Control · today's timeline", w: 960, h: 620, render: control("browse", "Today's timeline") },
        { id: "a-preview", name: "A · Control · Space preview", w: 960, h: 620, render: control("preview", "Today's Space preview") },
        { id: "a-reading", name: "A · Control · 15-minute page", w: 960, h: 620, render: control("reading", "Today's 15-minute page") },
    ],
    [
        { id: "b1", name: "B1 · Calm timeline · real time", w: 960, h: 620, render: f => mountTimeline(f, { variant: "time" }) },
        { id: "b2", name: "B2 · Calm timeline · time on hover", w: 960, h: 620, render: f => mountTimeline(f, { variant: "hover" }) },
        { id: "b3", name: "B3 · Moment reading view", w: 960, h: 620, render: f => mountReading(f, "m1") },
    ],
    [
        { id: "e1", name: "E1 · Appshot HUD · top capsule", w: 960, h: 600, render: mountTopHud },
        { id: "e2", name: "E2 · Appshot HUD · corner thumbnail", w: 960, h: 600, render: mountCornerHud },
        { id: "e3", name: "E3 · Appshot HUD · five states", w: 960, h: 600, render: mountHudStates },
    ],
    [
        { id: "f1", name: "F1 · Companion · edge panel (recommended)", w: 1200, h: 760, render: mountEdge },
        { id: "f2", name: "F2 · Companion · expanding top pill", w: 1200, h: 760, render: mountPill },
        { id: "f3", name: "F3 · Companion · six-beat storyboard", w: 1200, h: 760, render: mountStoryboard },
    ],
    [
        { id: "d1", name: "D1 · Appshot · clean pixels", w: 420, h: 360, render: f => mountAppshot(f, "clean") },
        { id: "d2", name: "D2 · Appshot · masked password", w: 420, h: 360, render: f => mountAppshot(f, "masked") },
        { id: "d3", name: "D3 · Appshot · text only", w: 420, h: 360, render: f => mountAppshot(f, "text") },
        { id: "g1", name: "G1 · Brief · living prose", w: 520, h: 360, render: mountProseBrief },
        { id: "g2", name: "G2 · Brief · labelled slots (control)", w: 520, h: 360, render: mountSlotBrief },
    ],
    [
        { id: "h1", name: "H1 · Menu bar fish · four states", w: 640, h: 460, render: mountMenuBar },
        { id: "i1", name: "I1 · Edge · first run", w: 720, h: 460, render: f => mountTimeline(f, { state: "first-run" }) },
        { id: "i2", name: "I2 · Edge · permission lost after rebuild", w: 720, h: 460, render: f => mountTimeline(f, { state: "permission" }) },
    ],
    [
        { id: "i3", name: "I3 · Edge · gap", w: 720, h: 460, render: f => mountTimeline(f, { state: "gap" }) },
        { id: "i4", name: "I4 · Edge · busy", w: 720, h: 460, render: f => mountTimeline(f, { state: "busy" }) },
        { id: "i5", name: "I5 · Edge · CJK, RTL and long titles", w: 720, h: 460, render: f => mountTimeline(f, { state: "overflow" }) },
    ],
    // Last, so a saved layout's positions for rows above never land on it.
    [
        { id: "j1", name: "J1 · /onboard Active Desktop · Dreamy Blue Edge + Orb + Slide Overlay (Recommended)", w: 1200, h: 760, render: mountDesk },
        { id: "j2", name: "J2 · Interactive Orb · Four Live States & Mini-Widget", w: 960, h: 520, render: mountOrbStates },
        { id: "j3", name: "J3 · In-App /onboard ↔ Desktop HUD Handoff", w: 1200, h: 640, render: mountHandoff },
    ],
    [
        { id: "k1", name: "K1 · Dreamy Blue Orb · Four Signature Directions", w: 1200, h: 640, render: mountOrbStudy },
    ],
];

const GAP = 120;
const ROW_GAP = 200;

export const ITEMS = [];
let y = 0;
for (const row of ROWS) {
    let x = 0;
    for (const item of row) {
        ITEMS.push({ ...item, x, y });
        x += item.w + GAP;
    }
    y += Math.max(...row.map(i => i.h)) + ROW_GAP;
}
