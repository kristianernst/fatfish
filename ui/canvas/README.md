# fatfish design canvas (FAT-27)

A pan-and-zoom canvas of design explorations for the calm timeline, the appshot HUD and the
`/onboard` companion. Dev only: `scripts/build-app.sh` copies `ui/space` alone, so nothing here
reaches `fatfish.app`. Every preview runs on synthetic data (`data.js`); nothing reads a journal,
the screen or the network.

Open it from a loopback server (ES modules don't load from `file://`):

    python3 -m http.server 8765 --bind 127.0.0.1 --directory ui
    open http://127.0.0.1:8765/canvas/

- `canvas.js`, `canvas.css`: camera, gestures, labels, move handles, saved layout, light tokens.
- `registry.js`: every item (id, name, size, row). Add an item here, nowhere else.
- `previews/`: the explorations. `control.html` + `control.js` mount today's `ui/space` app
  unchanged behind a stand-in bridge (Row A).

Pan: drag empty space, hold Space and drag, middle-drag, or two-finger scroll. Zoom: pinch or
Ctrl/⌘ + wheel. With the canvas focused: arrows pan, `+`/`-` zoom, `0` resets to 100%, `1` fits
all. Click a name to copy it; drag (or arrow-key) the grip beside it to move an item. Hold ⌥ over a
calm surface to see the clocks and counts it leaves out.
