# Frozen handoff checksums vs live M1.2 contracts

- Date: 2026-09-16
- Session: `bc-a6004a61-a270-50f4-8541-aa90f248934b`
- Related issue: BRA-54, BRA-44
- Area: contracts, checksum guard

## What we hit

Astra max on PR #26 tip `906f6d5` had `check.sh` 0 / 108 OK. George elevated the
rewritten root `SHA256SUMS.txt` entries for six protected contracts/examples to a
merge block. `scripts/check.sh` does not run `shasum`; `probes.yml` does.

## Why it matters

Root `SHA256SUMS.txt` is the original handoff package (`AGENTS.md`: preserve
checksummed artifacts). Updating hashes to match live M1.2 files makes the guard
decorative. BRA-44 already covers splitting the manifest so contracts/acceptance
can be live; that split is not this PR.

## Options / tradeoffs

- Restore originals and put live copies under `contracts/m12/` and `examples/m12/`.
  Frozen hashes stay; check.sh-visible test pins the six original digests.
- Implement BRA-44 now (drop contracts/acceptance/README from the root manifest).
  Larger hygiene change, not needed to clear the merge block.
- Weaken `probes.yml`. Rejected.

## Recommended next step

Keep the versioned copies. Leave BRA-44 Holding until someone scopes the split.
