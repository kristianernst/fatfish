# The Linux walker on a real Chromium

- Date: 2026-10-14
- Session: https://claude.ai/code/session_01RMvjRuQR84bi9Po19cVL4n
- Related issue: BRA-281
- Area: Linux window capture

## What we hit

The PR #233 proof uses a GTK fixture and xterm. We ran the walker against Playwright's Chromium 1194 (`--force-renderer-accessibility`) on the proof's private Xvfb, D-Bus and AT-SPI bus, showing a local fixture page: a nav link, a heading, a paragraph with a link, a password input holding a canary, a textarea and 1,500 paragraphs. No real session, no real content.

- Works: the page URL (DocURL), headings, link URLs from Hyperlink, the textarea text. The password canary is not read. Chromium's bus pid matches `_NET_WM_PID`.
- Slow: 3,234 nodes in 7.1 s with a release walker (19.5 s debug), about 2.2 ms a node. Each node costs about eight sequential D-Bus round trips (role, state, attributes, name, description, interfaces, text, children). At the 20,000-node cap that is about 45 s.
- Text noise: Chromium's containers expose `Text` with U+FFFC for each embedded child. The walker reads it, so the item has `Ships the walker. See ￼.` and then `Ships the walker. See [the note](...)` from the children.
- Fixed here: with xterm focused and a GTK window open behind it, the walker read the GTK window (an unmatched pid fell back to any active frame).

## Why it matters

A capture the owner waits 7 to 45 s for will not be used. The U+FFFC lines put noise and duplicates into every Chromium and Electron capture (VS Code, Slack, Obsidian).

## Options / tradeoffs

- Speed: issue each node's calls concurrently (zbus is async; `futures-util` is already in the walker graph), or walk siblings concurrently with a cap. `Cache.GetItems` is one call per app but returns every window of the app.
- U+FFFC: drop a value that contains U+FFFC when the node has text-leaf children (Chromium). Firefox does not expose text leaves, so there the value with U+FFFC removed is the only copy of the text. Needs a Firefox probe before choosing.

## Recommended next step

Concurrent per-node calls with a total walk deadline, measured on the same Chromium page. Then the U+FFFC rule with a Chromium golden.
