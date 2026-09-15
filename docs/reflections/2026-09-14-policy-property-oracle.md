# Property tests without a property-testing crate

- Date: 2026-09-14
- Session: `bc-1f27b33d-9638-548c-bd81-6633c5e9c4d9`
- Related issue: BRA-41 (M1.1-A), relevant to BRA-43 (M1.1-B conformance)
- Area: testing, dependency policy

## What we hit

§20.1 asks for property tests on deny precedence, epoch monotonicity, deletion and
idempotency. The obvious move is `proptest`, which brings about ten transitive crates into a
repository whose entire dependency list is five, all pinned with `=`, in a product whose
selling point is that it does not do anything surprising with your data.

## Why it matters

BRA-43 needs conformance tests for the pause barrier, and M1.2 needs them for idempotency
and deletion. Whatever the first stream picks becomes the default for the rest of M1, and a
test dependency lands in the same build manifest and license review as a product one (§3.3).

## Options / tradeoffs

- **`proptest`/`quickcheck`.** Shrinking is the real feature: a 40-field counterexample is
  much easier to read after it has been minimized. Costs the dependency, and a random seed
  per run means a flaky failure can be hard to reproduce from CI output alone.
- **Seeded generator plus an independent model.** About 60 lines: an xorshift, a scenario
  generator over a small fixed universe, and an expected-state model written from the
  contract document rather than from the implementation. No dependency, hermetic CI, and a
  failure reproduces from its scenario index. No shrinking, so a counterexample is read in
  full — bearable while the universe stays small (BRA-41 used 3 bundles, 2 origins, 3 paths,
  2 workspaces, 6,000 cases).
- **Exhaustive enumeration.** Already used in `tests/probes.rs`
  (`every_block_position_rejects_old_source_and_epoch`). Best when the space is genuinely
  small; the policy space is not.

BRA-41 took the second option.

## What actually caught bugs

The generator found nothing the targeted cases missed. The model did, twice, and both were
ordering mistakes rather than logic mistakes: adapter routing ran after source binding, so a
rerouted source got an epoch entry it should never have had, and the version check ran after
shape validation, so a future policy document would have been reported as corrupt rather
than as a newer version.

That is the lesson worth keeping: the value was in writing the oracle from the contract
document instead of from the code, not in the randomness. A model that calls the
implementation, or that is written by reading it, proves only that the code equals itself.

## Where that went wrong in this very file

A later review caught the oracle doing exactly what the paragraph above warns about. The
implementation gated editor routing on "does the policy contain a path-scoped editor rule",
which was a narrowing of §8.3 and a real hole — generic native capture, including automatic
whole-window screenshots, could read an editor window whose files the editor adapter was
refusing. The oracle recomputed that gate from the same two iterators the implementation
used, so the property test did not merely miss the hole: it failed when the hole was fixed,
and would have been read as evidence that the fix was wrong.

Two smaller mirrors in the same file: the model's path-prefix rule diverged from the
implementation's on a trailing slash, which the generator never produced, and the exclusion
list was copy-pasted rather than restated from the contract.

Three things to copy from the repair, not just the intent:

- Write each oracle branch from a sentence in the contract, and cite the sentence. If a
  branch cannot be written that way, the contract is missing something.
- Let the generator *record* facts it creates — this one now sets `identity_valid` where the
  identity is generated — instead of recomputing them with a second copy of a rule.
- Assert coverage floors. Measurement showed 41% of the budget going into refusals that
  never reached admission and only 43 of 6,000 scenarios issuing a lease; seven deny reasons
  were never produced at all. A floor turns that into a test failure rather than a fact
  nobody measures.

## Recommended next step

BRA-43 should reuse the shape — seeded generator, model written from
`contracts/policy-authority.md` §5 and `contracts/journal-handoff.md` §5, comparison on
observable outcomes — before reaching for a dependency. If a counterexample ever gets too
large to read, that is the moment to argue for `proptest` on its merits, with the specific
case as evidence.
