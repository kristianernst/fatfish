---
name: paper-design-handoff
description: Create or revise fatfish design-only Paper artifacts and export reviewable screenshots, tokens and a durable handoff.
---

# Paper design handoff

Use the scope of the owning design issue. Keep owner-facing designs separate from the synthetic test inspector and preserve the archived spec's privacy semantics.

## Local Paper workflow

- Paper's official local MCP endpoint is `http://127.0.0.1:29979/mcp`. Open the intended file in Paper.app first. If tools are not loaded into the agent, the documented Streamable HTTP endpoint can be called directly; discover `tools/list` instead of guessing schemas. See [Paper MCP docs](https://paper.design/docs/mcp).
- Read `get_guide` with `paper-mcp-instructions`, then `get_basic_info` and `get_selection`. Pass the intended `fileId` explicitly on every call when using standalone HTTP requests. `open_file` alone did not persist selection across requests when multiple files were open; verify the returned file name and URL. Check fonts with `get_font_family_info`; on the verified Mac, Helvetica Neue and Menlo worked while SF Pro/system-ui lookups did not.
- Create tokens before designing and reference them through CSS variables. Use one visual group per `write_html` call. An empty styled div becomes a Rectangle and cannot accept children; create a frame with a real first child. If a temporary zero-size child is used, remove it after adding content so it does not create an extra flex gap.
- Inspect `get_screenshot` after a meaningful section. A screenshot immediately after rapid writes can be stale even when the node tree is current. Inspect `get_tree_summary` or computed styles, then capture again when the screenshot contradicts them.
- Verify the final saved image bytes, especially stop controls and repeated rows. BRA-50 exports omitted a Pause group and later an app row despite correct nodes; recapture the affected board and inspect the saved file again. Fixed-size flex frames keep control bounds explicit, but do not replace export inspection. OCR can miss all text in a sparse screen; use it as a supplement to visual review, not a pass/fail oracle.
- If a JPEG review disagrees with the inspected pixels, export a fresh lossless PNG and inspect it before converting those exact pixels to the requested JPEG format. Keep the PNG as supplementary proof and check the converted file too; never paint missing controls into a screenshot.
- Preserve screenshot MIME type: the verified Paper response was `image/jpeg`; save those bytes as `.jpg`, not `.png`. Recapture after the final token change because a token edit updates every board.
- Verify backdrop-filter effects outside the edited panel. In the dark BRA-50 profile, `backdropFilter: blur(30px)` also softened neighboring board labels in screenshots. Translucent fills, a subtle gradient and shadows provided a reliable static material specimen; document native blur separately rather than claiming the export proves it.
- An absolutely positioned frame with only an invisible seed can produce no nodes. Give it a real temporary text child and an explicit starting height, add the content, remove the seed, then set the height to fit content. Inspect the measured bottom edge before sizing its containing specimen.
- Keep repeated columns in fixed-width **frame slots**. Paper's combined PDF export was observed to misplace direct text-node column headings despite a correct canvas screenshot; wrapping the headings in fixed-width frames fixed the PDF. Verify the exported PDF separately.

## Durable handoff

Keep the editable Paper URL and normal access controls. `export_combined_pdf` writes to Downloads and orders boards by canvas position. Read its returned path, copy the final file to the issue's documented durable folder, and render/check the PDF. Do not assume an export filename or that a screenshot proves PDF fidelity.

Export live tokens with `get_tokens` in JSON and CSS formats. Document native-font, logical-point and shadow mappings separately; do not describe a partial dark palette as a complete theme. Save a `.webloc` beside local review exports when useful. A PDF is a static review copy, not an editable native Paper file.

Call `finish_working_on_nodes` when done. Record artifact paths, scope and proof in the issue's handoff. No account, public-link or sharing change is implied by exporting a design.
