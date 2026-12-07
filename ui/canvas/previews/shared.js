/* Helpers the previews share: glyphs, stand-in app icons, a synthetic desktop and its windows.
   Nothing here reads a journal, a screen or the network. */

export const esc = s => String(s).replace(/[&<>"']/g, c => `&#${c.charCodeAt(0)};`);
export const reduced = () => document.documentElement.dataset.motion === "reduce";

export function html(markup) {
    const t = document.createElement("template");
    t.innerHTML = markup.trim();
    return t.content.firstElementChild;
}

export async function copyText(text) {
    try {
        await navigator.clipboard.writeText(text);
        return true;
    } catch {
        return false;
    }
}

// Marks each .fade-end whose text runs past its box, so only cut text fades. Never an ellipsis.
export function fades(root) {
    requestAnimationFrame(() => {
        for (const n of root.querySelectorAll(".fade-end")) n.classList.toggle("is-cut", n.scrollWidth > n.clientWidth + 1);
    });
}

// A rect in frame coordinates: frames sit in the canvas's scaled world, so undo its zoom.
export function local(node, frame) {
    const f = frame.getBoundingClientRect(), r = node.getBoundingClientRect(), k = f.width / frame.offsetWidth || 1;
    return { x: (r.left - f.left) / k, y: (r.top - f.top) / k, w: r.width / k, h: r.height / k };
}

// Holding ⌥ over (or inside) root shows what the human surface leaves out: clocks, counts, sources.
export function holdAlt(root) {
    const set = on => root.classList.toggle("is-meta", on);
    root.addEventListener("keydown", e => e.key === "Alt" && set(true));
    root.addEventListener("keyup", e => e.key === "Alt" && set(false));
    root.addEventListener("pointermove", e => set(e.altKey));
    root.addEventListener("pointerleave", () => set(false));
}

const GLYPHS = {
    search: '<circle cx="7" cy="7" r="4.25"/><path d="m10.25 10.25 3.25 3.25"/>',
    copy: '<rect x="5.5" y="5.5" width="8" height="8" rx="2"/><path d="M10.5 3.25A1.5 1.5 0 0 0 9 2.5H4A1.5 1.5 0 0 0 2.5 4v5A1.5 1.5 0 0 0 3.25 10.5"/>',
    check: '<path d="m3.5 8.5 3 3 6-7"/>',
    back: '<path d="m10 3.5-4.5 4.5 4.5 4.5"/>',
    undo: '<path d="M5.5 3.5 2.5 6.5l3 3"/><path d="M2.5 6.5h7a3.5 3.5 0 0 1 0 7H7"/>',
    mask: '<rect x="2.5" y="3.5" width="11" height="9" rx="2"/><path d="M2.5 9.5 13.5 4"/>',
    text: '<path d="M3.5 4h9M8 4v8.5"/>',
    textOff: '<path d="M3.5 4h9M8 4v8.5"/><path d="m2.5 2.5 11 11"/>',
    shield: '<path d="M8 1.75 2.75 3.5v4.25c0 3 2.25 5.25 5.25 6.5 3-1.25 5.25-3.5 5.25-6.5V3.5Z"/>',
    eyeOff: '<path d="M2 8s2.25-4.25 6-4.25S14 8 14 8s-2.25 4.25-6 4.25S2 8 2 8Z"/><circle cx="8" cy="8" r="1.75"/><path d="m2.5 2.5 11 11"/>',
    record: '<circle cx="8" cy="8" r="5.25"/><circle cx="8" cy="8" r="2" fill="currentColor" stroke="none"/>',
    mic: '<rect x="6" y="2" width="4" height="7.5" rx="2"/><path d="M3.75 7.5a4.25 4.25 0 0 0 8.5 0M8 11.75v2.25"/>',
    enter: '<path d="M12.5 3.5v3.5a2 2 0 0 1-2 2H3.5"/><path d="M6 6.5 3.5 9 6 11.5"/>',
    close: '<path d="m4.5 4.5 7 7M11.5 4.5l-7 7"/>',
    lock: '<rect x="3.5" y="7" width="9" height="6.5" rx="1.75"/><path d="M5.5 7V5.25a2.5 2.5 0 0 1 5 0V7"/>',
    play: '<path d="M5 3.5v9l7-4.5Z" fill="currentColor"/>',
    pause: '<path d="M5.5 3.5v9M10.5 3.5v9"/>',
    prev: '<path d="m9.5 4-4 4 4 4"/>',
    next: '<path d="m6.5 4 4 4-4 4"/>',
    plus: '<path d="M8 3.5v9M3.5 8h9"/>',
    replay: '<path d="M3 8a5 5 0 1 0 1.5-3.55"/><path d="M3 2.75v2.5h2.5"/>',
    pin: '<path d="M2.5 8h11M9.5 4l4 4-4 4"/>',
    note: '<rect x="3.5" y="2.5" width="9" height="11" rx="2"/><path d="M6 6h4M6 8.5h4M6 11h2.5"/>',
    window: '<rect x="2.25" y="3" width="11.5" height="10" rx="2"/><path d="M2.25 6h11.5"/>',
    commit: '<circle cx="8" cy="8" r="2.25"/><path d="M2 8h3.75M10.25 8H14"/>',
    gear: '<circle cx="8" cy="8" r="2"/><path d="M8 1.75v2M8 12.25v2M1.75 8h2M12.25 8h2M3.6 3.6 5 5M11 11l1.4 1.4M3.6 12.4 5 11M11 5l1.4-1.4"/>',
    panel: '<rect x="2.25" y="3" width="11.5" height="10" rx="2"/><path d="M9.75 3v10"/>',
    open: '<path d="M5.5 10.5 11 5M6.5 5H11v4.5"/>',
};

// One line weight at every size: `line` px on screen (1.5 unless asked) whatever the glyph's box.
export const glyph = (name, size = 16, line = 1.5) => `<svg class="glyph" width="${size}" height="${size}" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="${((line * 16) / size).toFixed(2)}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${GLYPHS[name]}</svg>`;

// Stand-ins for the real app icons the native timeline shows (appicon/<app>). Flat, no gradients,
// and no one's actual logo.
const INK = "#f0f0f0";
const APPS = {
    figma: { name: "Figma", bg: "#1e1e21", art: '<path d="M12 5 7.25 12.75 12 18.5l4.75-5.75Z" fill="#ff7262"/><circle cx="12" cy="12.75" r="1.5" fill="#1e1e21"/><path d="M12 5v6.25" stroke="#1e1e21" stroke-width="1"/>' },
    cursor: { name: "Cursor", bg: "#0f0f10", art: `<path d="M12 5 18 8.5v7L12 19l-6-3.5v-7Z" fill="#2a2a2d" stroke="${INK}" stroke-width="1" stroke-linejoin="round"/><path d="M12 12 18 8.5M12 12v7M12 12 6 8.5" stroke="${INK}" stroke-width="1"/>` },
    safari: { name: "Safari", bg: "#f2f4f7", art: '<circle cx="12" cy="12" r="7.5" fill="#2f8cf0"/><path d="m15 9-1.75 4.25L9 15l1.75-4.25Z" fill="#fff"/><path d="m15 9-1.75 4.25-2.5-2.5Z" fill="#ff5a4f"/>' },
    ghostty: { name: "Ghostty", bg: "#2b2c33", art: `<path d="M7 17.5V11a5 5 0 0 1 10 0v6.5l-1.65-1.2-1.7 1.2L12 16.3l-1.65 1.2-1.7-1.2Z" fill="none" stroke="${INK}" stroke-width="1.2" stroke-linejoin="round"/><path d="m9.75 10 1.5 1.25-1.5 1.25M12.5 12.5h2" stroke="${INK}" stroke-width="1.1" fill="none" stroke-linecap="round" stroke-linejoin="round"/>` },
    notes: { name: "Notes", bg: "#48484c", art: `<rect x="7" y="6" width="10" height="12" rx="2" fill="none" stroke="${INK}" stroke-width="1.2"/><path d="M9.5 9.5h5M9.5 12h5M9.5 14.5h3" stroke="${INK}" stroke-width="1.2" stroke-linecap="round"/>` },
    git: { name: "Git", bg: "#48484c", art: `<circle cx="12" cy="12" r="2.6" fill="none" stroke="${INK}" stroke-width="1.3"/><path d="M5.5 12h3.9M14.6 12h3.9" stroke="${INK}" stroke-width="1.3" stroke-linecap="round"/>` },
    passwords: { name: "Passwords", bg: "#f2f4f7", art: '<circle cx="9.5" cy="12" r="3" fill="none" stroke="#3a3a3e" stroke-width="1.4"/><path d="M12.5 12h6M16.5 12v2.5" stroke="#3a3a3e" stroke-width="1.4" stroke-linecap="round"/>' },
    settings: { name: "System Settings", bg: "#8e8e93", art: `<circle cx="12" cy="12" r="3" fill="none" stroke="${INK}" stroke-width="1.4"/><path d="M12 5.5v2M12 16.5v2M5.5 12h2M16.5 12h2M7.4 7.4l1.4 1.4M15.2 15.2l1.4 1.4M7.4 16.6l1.4-1.4M15.2 8.8l1.4-1.4" stroke="${INK}" stroke-width="1.4" stroke-linecap="round"/>` },
};

export const appName = id => APPS[id].name;

export const appIcon = (id, size = 24, label = true) => `<svg class="app-icon" width="${size}" height="${size}" viewBox="0 0 24 24" ${label ? `role="img" aria-label="${APPS[id].name}"` : 'aria-hidden="true"'}><rect width="24" height="24" rx="5.5" fill="${APPS[id].bg}"/>${APPS[id].art}<rect x="0.25" y="0.25" width="23.5" height="23.5" rx="5.25" fill="none" stroke="#000" stroke-opacity="0.14" stroke-width="0.5"/></svg>`;

// Up to three real app icons, overlapped, the first on top. Never a count.
export const stack = (ids, size = 20) => `<span class="stack" style="--s:${size}px">${ids.slice(0, 3).map(id => `<span class="stack-i">${appIcon(id, size)}</span>`).join("")}</span>`;

// The menu-bar fish: a template glyph, with its state as a badge (never words in the bar).
export const fish = (state = "idle", size = 18) => `<span class="fish is-${state}"><svg width="${size}" height="${Math.round(size * 0.72)}" viewBox="0 0 18 13" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" aria-hidden="true"><path d="M1.25 6.5C3.25 3.25 6 1.75 8.75 1.75c1.9 0 3.4.8 4.6 2.1L16.75 1.5 15.4 6.5l1.35 5-3.4-2.35c-1.2 1.3-2.7 2.1-4.6 2.1-2.75 0-5.5-1.5-7.5-4.75Z"/><circle cx="5.25" cy="5.75" r="0.9" fill="currentColor" stroke="none"/></svg></span>`;

// Window pictures, laid out fluidly so the same markup reads as a desktop window or a thumbnail.
const SHOTS = {
    figma: () => `<div class="ws ws-figma"><div class="wf-tools"><i></i><i></i><i></i><i></i><span>Checkout redesign</span></div>
        <div class="wf-main"><div class="wf-layers"><b>Payment</b><i></i><i class="is-on"></i><i></i><i></i><i></i><i></i></div>
        <div class="wf-board"><div class="wf-phone"><p class="wf-h">Payment</p><div class="wf-pay">Apple Pay</div><p class="wf-or">or pay with card</p>
        <div class="wf-field"><span>Card number</span><em>4242 4242 4242 4242</em></div>
        <div class="wf-pair"><div class="wf-field"><span>Expiry</span><em>12 / 28</em></div><div class="wf-field"><span>CVC</span><em>•••</em></div></div>
        <p class="wf-hint">3 digits on the back of the card</p><div class="wf-field"><span>Name on card</span><em></em></div><div class="wf-cta">Pay $48.00</div></div></div>
        <div class="wf-props"><i></i><i></i><i></i><i></i><i></i></div></div></div>`,
    rfc: () => `<div class="ws ws-web"><div class="wb-bar"><span class="wb-url">docs.example.dev</span></div><div class="wb-page">
        <p class="wb-kicker">RFC 0042</p><h3 class="wb-h">Brief objects</h3>
        <p class="wb-p">A brief is one living object that gathers what someone shows and says, so an agent starts from it instead of from zero.</p>
        <h4 class="wb-h2">Payment order</h4><p class="wb-p">Wallet buttons sit above the card form. A buyer who has one never scrolls past fields they will not fill.</p>
        <i class="wb-line"></i><i class="wb-line is-short"></i><i class="wb-line"></i></div></div>`,
    signin: ({ masked }) => `<div class="ws ws-web"><div class="wb-bar"><span class="wb-url">dashboard.example.dev</span></div><div class="wb-page is-center">
        <div class="wb-card"><h3 class="wb-h">Sign in</h3><p class="wb-label">Email</p><p class="wb-input">dev@example.dev</p>
        <p class="wb-label">Password</p><p class="wb-input${masked ? " is-masked" : ""}">••••••••••••<span class="wb-mask">${glyph("lock", 12)}</span></p>
        <p class="wb-btn">Continue</p></div></div></div>`,
    cursor: () => `<div class="ws ws-code"><div class="wc-side"><b>fatfish</b><span>src</span><span class="is-on">lens.rs</span><span>journal.rs</span><span>search.rs</span><span>status.rs</span></div>
        <div class="wc-main"><p class="wc-tab">lens.rs</p><pre class="wc-code"><span class="k">pub fn</span> <span class="f">rank</span>(items: &amp;[Item], now: Instant) -&gt; Vec&lt;Item&gt; {
    <span class="k">let mut</span> out = items.to_vec();
    out.sort_by_key(|i| (Reverse(i.at), i.kind.weight()));
    <span class="c">// recent windows above older notes</span>
    out
}

<span class="k">#[test]</span>
<span class="k">fn</span> <span class="f">recent_windows_first</span>() { … }</pre></div></div>`,
    ghostty: () => `<div class="ws ws-term"><pre><b>$</b> cargo test lens::ranking
   Compiling fatfish v0.9.0
    Finished test profile in 3.41s
running 12 tests
test lens::ranking::recent_windows_first ... ok
test lens::ranking::notes_keep_order ... ok
test result: ok. 12 passed; 0 failed</pre></div>`,
    passwords: () => `<div class="ws ws-web is-list"><div class="wb-bar"><span class="wb-url">Passwords</span></div><div class="wb-page">
        <i class="wb-row"></i><i class="wb-row"></i><i class="wb-row"></i><i class="wb-row"></i></div></div>`,
};

export const shot = (kind, opts = {}) => SHOTS[kind](opts);

// A window picture scaled into a w-wide box. The picture is laid out at 800×500 so it never reflows.
export const thumb = (kind, w, opts = {}) => `<span class="thumb" style="width:${w}px;height:${Math.round(w * 0.625)}px"><span class="thumb-in" style="transform:scale(${w / 800})">${shot(kind, opts)}</span></span>`;

// A desktop: wallpaper, a menu bar with the fish, and windows ({ kind, title, app, x, y, w, h }).
export const desktop = (windows, { fishState = "live", front = "Figma" } = {}) => `<div class="dk">
    <div class="dk-bar" aria-hidden="true"><b>${esc(front)}</b><span>File</span><span>Edit</span><span>View</span><span class="dk-right">${fish(fishState, 16)}<span>Sun 6 Dec 14:31</span></span></div>
    ${windows.map(win).join("")}</div>`;

export const win = w => `<section class="dk-win" data-win="${w.id || w.kind}" style="left:${w.x}px;top:${w.y}px;width:${w.w}px;height:${w.h}px${w.z ? `;z-index:${w.z}` : ""}" aria-label="${esc(w.title)}">
    <div class="dk-chrome"><i></i><i></i><i></i><span>${esc(w.title)}</span></div><div class="dk-body">${w.body ?? shot(w.kind, w)}</div></section>`;
