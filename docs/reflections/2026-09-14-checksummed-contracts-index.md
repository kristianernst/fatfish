# The checksummed handoff manifest freezes the contracts index

- Date: 2026-09-14
- Session: `bc-65f90658-a053-56b6-a43d-4687d11f2241`
- Related issue: BRA-42
- Area: repo hygiene, contracts, CI

## What we hit

`contracts/journal-handoff.md` is a new live contract, but `contracts/README.md` is the
natural place to index it and that file is listed in root `SHA256SUMS.txt`, which
`probes.yml` verifies. Adding one pointer line means regenerating a manifest entry, and the
synthetic-feedback skill says not to regenerate checksum manifests to make a loop pass.

We left both files alone, so the new contract is reachable from `docs/changelog/m1.md` and
from the test plan but not from the contracts index a reader would check first.

## Why it matters

Root `SHA256SUMS.txt` is doing two jobs. It records the integrity of the original handoff
package, and it happens to cover directories that are now live and expected to grow. Every
future contract addition hits the same choice: leave the index stale, or touch a manifest
whose purpose is to be untouched. The second option erodes the signal the manifest exists
to give.

## Options / tradeoffs

- **Leave as is.** No manifest churn, but the contracts index drifts out of date with every
  addition, and the drift is invisible.
- **Split the manifest.** Keep root `SHA256SUMS.txt` scoped to files that really are frozen
  handoff artifacts (`docs/archive/`, `assets/`, `examples/`), and let `contracts/README.md`
  and `acceptance/` be live. Small change to one workflow step, and the remaining entries
  mean something specific.
- **Regenerate on every change.** Cheapest per change, and it makes the check decorative.

## Recommended next step

Split the manifest. Boarded as BRA-44 (Holding) rather than folded into a product PR. Until
it lands, add new contract files without editing the index.
