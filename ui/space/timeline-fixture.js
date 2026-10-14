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
        [13, 14, 31, "window", "Editor", "app.css - Editor"],
        [13, 14, 38, "git", "fatfish", "Tighten timeline row height to 44px"],
        [13, 14, 44, "window", "Browser", "Design file: v5 timeline frames - Browser"],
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
    const reply = m => m.cmd === "status" ? { code: 0, out: JSON.stringify(status), err: "" }
        : m.cmd === "recent" ? { code: 0, out: items.map(i => JSON.stringify(i)).join("\n") + "\n", err: "" }
        : { code: 1, out: "", err: "not in the plate\n" };
    window.webkit = { messageHandlers: { fatfish: { postMessage: m => Promise.resolve(reply(m)) } } };
    // ?focus=N marks row N as keyboard-focused once the timeline has drawn.
    const focus = new URLSearchParams(location.search).get("focus");
    const done = setInterval(() => {
        if (document.documentElement.dataset.ready !== "1") return;
        clearInterval(done);
        if (focus !== null) document.querySelectorAll(".tl-range")[+focus]?.classList.add("is-focus");
        document.documentElement.dataset.plate = "1";
    }, 20);
})();
