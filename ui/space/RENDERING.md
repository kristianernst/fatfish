# Rendering the ui/space proofs

The proofs in `proof/` that render-proofs.py writes are rendered on Linux. That is the canonical
renderer: the gate and the cloud agents run on Linux, so a proof from any other machine is not
committed.

## The renderer

- Headless Chrome or Chromium on Linux. The committed proofs come from Google Chrome
  154.0.8037.97 on Debian 13, tested again on 156.0.8078.47 with identical bytes.
  render-proofs.py refuses to run on any other OS.
- Each job has a fixed viewport, a device scale factor of 1 and no font hinting.
- Inter and Geist Mono must be installed, and fc-match must resolve both. The script checks that
  before it starts. No font, and nothing else, is fetched from the network.
- Fixed waits: every iframe, font and image has loaded, the page's ready signal holds, the layout
  is unchanged for 3 frames, then a fixed 250 ms.
- On the first-run and status-context cells, the terminal card is a fixed grid: two 671px columns
  of 86 Geist Mono columns each. A block with a line over 86 characters spans both, and a line
  wider than its block wraps at the edge. Font metrics never decide the layout.

## The command

From the repo root:

```sh
python3 ui/space/render-proofs.py ui/space/proof
(cd ui/space/proof && sha256sum -c SHA256SUMS)
```

With CHROME=/path/to/chrome you can pick the browser. After a render, update the changed lines in
proof/SHA256SUMS. A second render into an empty folder must match the first byte for byte:

```sh
python3 ui/space/render-proofs.py /tmp/proofs-a
python3 ui/space/render-proofs.py /tmp/proofs-b
for f in /tmp/proofs-a/*.png; do cmp "$f" "/tmp/proofs-b/${f##*/}"; done
```

The postinstall-*-build PNGs are rendered but not committed. The plate, before-after,
plate-vs-build and plate-vs-demo images in proof/ are composites made by hand, not by this script.
