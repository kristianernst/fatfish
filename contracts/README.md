# Contract status and semantic checks

These files define proposed M1 interchange/storage contracts. They are not a running application. The persisted observation envelope is **not** accepted directly from a browser as trusted evidence: the core validates an intake candidate and constructs the persisted envelope itself.

`observation.schema.json` uses JSON Schema 2020-12. A validator must enable `format` checks explicitly. `text-payload.schema.json` describes the approved text bytes; PNG payload bytes live in the encrypted store, not as base64 in an observation. `examples/image-payload.png` is a synthetic approved raster fixture matching the image example's encoded byte count, stored dimensions, and opaque mask. It is not a real screenshot and does not validate native acquisition. The original-window geometry is an invented test scenario; no unmasked original is supplied. `observation-paired.json` demonstrates a native text/image pair. Diagrams under `assets/` are documentation assets, not captured observations.

Additional semantic validation is required beyond JSON Schema:

1. Parse sequence/nanosecond decimal strings into checked supported integer ranges. Enforce end >= start within the same clock domain and consistent boot/session IDs. Do not assume wall-clock timestamps order events across a clock discontinuity.
2. Representation capture intervals must lie within the observation acquisition interval. Review approval may occur later and is checked against its separate 60-second expiry.
3. At most one representation per modality; `modality_status=available` must exactly match the representations present. Two representations require the time-adjacent relationship, a capture group, compatible source/epochs, and the specified pairing tolerance.
4. Browser sources require browser sender identity; editor sources require resource identity; native sources require native process/window identity. Private browser contexts cannot construct persisted observations. Automatic browser/editor visuals are rejected in M1.
5. Text byte counts refer to the sum of UTF-8 block text bytes, not JSON envelope length or JavaScript character count. Preserve block order and uniqueness. The full structured text payload is limited to 512 KiB and its text to 256 KiB.
6. Image dimensions must multiply to <= 8,000,000 input pixels and fit the aggregate raw-memory budget. Crop/mask rectangles must be within their named coordinate spaces, with overflow-safe arithmetic. `source_scale` identifies the reference coordinate space and pixels per unit; M1 uses crop-only geometry with stored dimensions equal to the crop dimensions. Decoded pixels, dimensions and encoded bytes must agree. Automatic images have no review record; reviewed images must have a fresh explicit review record.
7. Source/workspace/payload foreign references, digest, author attribution, live epoch, grant, permissions and retention must be checked by the core. JSON syntax validity cannot establish any of them.
8. Invalid, oversized or unknown input is rejected with content-free error codes. No payload is logged. Schema evolution requires an explicit version migration and tests.

The SQL example contains no encryption key. Run it only on a connection already initialized and verified as SQLCipher in the actual app. Running it against ordinary SQLite in a structural test proves neither encryption nor production safety. Set keying and encryption-specific pragmas before schema queries, using the vetted native API rather than a logged SQL string.

The illustrative schema uses explicit transactional FTS maintenance by the single writer, not database triggers. Insert new text into FTS only when creating a text payload; delete FTS rows before deleting their payloads. `UNINDEXED` workspace fields are not an access-control system: joins and scope predicates remain mandatory.

`modality_status` describes availability at capture time. Read APIs must separately compute current `retained`, `expired`, or `deleted` availability from live payload references. A historical envelope is not authority to display an expired payload.
