/* H1: the menu-bar fish in four states. The bar never shows words: state is the badge on the fish.
   Its menu is solid and says only what needs a person; a healthy fish's menu has no status line. */
import { html, glyph, fish } from "./shared.js";

const ROWS = {
    idle: { label: "Idle (capture off)", name: "fatfish: capture is off", menu: [["Start capturing…"], "-", ["Open fatfish"]] },
    live: { label: "Live", name: "fatfish: capturing", menu: [["Explain a task…", "⌥⌘E"], ["Take appshot", "⇧⌘6"], "-", ["Pause capture"], ["Open fatfish"]] },
    paused: { label: "Paused", name: "fatfish: paused until 15:00", menu: [{ note: "Paused until 15:00" }, ["Resume capture"], "-", ["Explain a task…", "⌥⌘E"], ["Open fatfish"]] },
    attention: { label: "Needs attention", name: "fatfish: needs attention", menu: [{ note: "Git stopped at 09:40", glyph: "commit", act: "Restart" }, "-", ["Explain a task…", "⌥⌘E"], ["Take appshot", "⇧⌘6"], ["Open fatfish"]] },
};

const item = i => i === "-" ? '<hr class="mb-sep">'
    : i.note ? `<div class="mb-note">${i.glyph ? glyph(i.glyph, 14) : ""}<span>${i.note}</span>${i.act ? `<button class="fx-link" type="button" role="menuitem">${i.act}</button>` : ""}</div>`
        : `<button class="mb-item" type="button" role="menuitem"><span>${i[0]}</span>${i[1] ? `<kbd>${i[1]}</kbd>` : ""}</button>`;

export function mountMenuBar(frame) {
    const strips = Object.entries(ROWS).map(([k, r]) => `<div class="mb-strip"><p class="mb-label">${r.label}</p><div class="mb-bar">
        <span class="mb-sys">${glyph("search", 14)}</span><span class="mb-anchor"><button class="mb-fish" type="button" aria-haspopup="menu" aria-expanded="false" aria-label="${r.name}" data-k="${k}">${fish(k, 18)}</button></span>
        <span class="mb-clock">Sun 6 Dec 14:31</span></div></div>`).join("");
    const root = html(`<div class="mb-stage">${strips}</div>`);
    frame.append(root);
    let open = null;

    function close(focus = false) {
        if (!open) return;
        const { menu, button } = open;
        open = null;
        button.setAttribute("aria-expanded", "false");
        menu.classList.remove("is-in");
        setTimeout(() => menu.remove(), 100);
        if (focus) button.focus();
    }

    root.addEventListener("click", e => {
        const button = e.target.closest(".mb-fish");
        if (!button) return close();
        const same = open?.button === button;
        close();
        if (same) return;
        const menu = html(`<div class="mb-menu" role="menu" aria-label="fatfish">${ROWS[button.dataset.k].menu.map(item).join("")}</div>`);
        button.parentElement.append(menu);
        button.setAttribute("aria-expanded", "true");
        open = { menu, button };
        requestAnimationFrame(() => menu.classList.add("is-in"));
        if (e.detail === 0) menu.querySelector("button")?.focus();
    });
    root.addEventListener("keydown", e => {
        if (e.key === "Escape" && open) { e.stopPropagation(); close(true); }
    });
}
