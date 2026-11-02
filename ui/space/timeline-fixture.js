/* Synthetic data for the timeline plate (timeline.html): it stands in for native/App.swift's message
   handler, so app.js runs unchanged. The clock is fixed at 15:10 local time on Oct 13, 2026. */
(() => {
    const RealDate = Date;
    const NOW = new RealDate(2026, 9, 13, 15, 10).getTime();
    window.Date = class extends RealDate {
        constructor(...a) { super(...(a.length ? a : [NOW])); }
        static now() { return NOW; }
    };
    // A plate is a still: no refresh when the frame gains focus.
    const add = window.addEventListener.bind(window);
    window.addEventListener = (type, ...rest) => type === "focus" || add(type, ...rest);
    const at = (d, h, m) => new RealDate(2026, 9, d, h, m).toISOString();
    const items = [
        [13, 15, 2, "git", "fatfish", "Tighten row padding in the sources panel"],
        [13, 15, 6, "note", "Notes", "Try 44px rows with type hints"],
        [13, 14, 52, "note", "Notes", "Ask about search ranking weights"],
        [13, 14, 31, "window", "Editor", "app.css - Editor\n.tl-range { min-height: 44px; } Row padding 12 to 8px; tiles stay 24px with 16px icons."],
        [13, 14, 38, "git", "fatfish", "Tighten timeline row height to 44px\n3 files changed, 18 insertions(+), 11 deletions(-)\n ui/space/app.css | 22 +++++++-----\n ui/space/app.js  |  7 ++--"],
        [13, 14, 41, "note", "Notes", "Run the proofs\nrender-proofs.py on Linux, then update the sums."],
        [13, 14, 44, "window", "Browser", "Design file: v5 timeline frames - Browser\n[image: A dark timeline with 44px rows and icon tiles; one row has a steel ring]"],
        [13, 14, 21, "window", "Browser", "Release checklist - Browser"],
        [13, 14, 5, "note", "Notes", "Context budget: try 600 tokens"],
        [13, 13, 50, "git", "fatfish", "Fix gap suffix for idle sources"],
        [13, 13, 18, "window", "Terminal", "fatfish status - Terminal"],
        [13, 13, 3, "window", "Editor", "App.swift - Editor"],
        [13, 11, 40, "note", "Notes", "Synthetic standup notes"],
        [12, 17, 48, "git", "fatfish", "Merge search quality branch"],
        [12, 17, 50, "window", "Terminal", "cargo test --workspace - Terminal"],
        [12, 16, 33, "window", "Browser", "Inter type specimen - Browser"],
    ].map(([d, h, m, feeder, locator, snippet], i) => ({ id: `syn-${i}`, feeder, locator, at: at(d, h, m), snippet }));
    const status = {
        v: 1, generated_at: at(13, 15, 10), stored_on: "this_device", encrypted: true, capture_enabled: true,
        continuity: "healthy", continuous_since: at(1, 9, 12), paused: null, gap: null,
        sources: ["git", "note", "window"].map(id => ({ id, label: { git: "Git", note: "Notes", window: "Window captures" }[id],
            state: "live", detail: "This machine", last_event_at: at(13, 15, 6), failed_at: null })),
    };
    const q = new URLSearchParams(location.search);
    const reply = m => m.cmd === "status" ? { code: 0, out: JSON.stringify(status), err: "" }
        : m.cmd === "recent" || m.cmd === "search" ? { code: 0, out: q.has("empty") ? "" : items.map(i => JSON.stringify(i)).join("\n") + "\n", err: "" }
        : m.cmd === "capabilities" && q.has("bridge") ? { code: 0, out: JSON.stringify({ capture: true }), err: "" }
        : { code: 1, out: "", err: "not in the plate\n" };
    window.webkit = { messageHandlers: { fatfish: { postMessage: m => Promise.resolve(reply(m)) } } };
    // A plate is a still: no view transition either.
    delete Document.prototype.startViewTransition;
    // ?focus=N selects row N; ?hover=N reveals its type labels; ?preview=N presses Space;
    // ?open=N clicks it; ?empty and ?palette are the empty journal and the command palette.
    // ?bridge advertises capture, so the empty state keeps Capture front window.
    const focus = q.get("focus"), pv = q.get("preview"), open = q.get("open"), hover = q.get("hover");
    const done = setInterval(() => {
        if (document.documentElement.dataset.ready !== "1") return;
        clearInterval(done);
        const row = n => document.querySelectorAll(".tl-range")[+n];
        if (focus !== null) row(focus).classList.add("is-focus");
        if (hover !== null) row(hover).classList.add("is-hover");
        if (pv !== null) row(pv).dispatchEvent(new KeyboardEvent("keydown", { key: " ", bubbles: true }));
        if (open !== null) row(open).click();
        if (q.has("palette")) window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", ctrlKey: true, bubbles: true }));
        requestAnimationFrame(() => { document.documentElement.dataset.plate = "1"; });
    }, 20);
})();
