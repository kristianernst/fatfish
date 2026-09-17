# M1 adversarial fixtures — BRA-62 (Lars)

Black-box checks against public journal and policy APIs. No competing runtime.
Ryan’s in-tree hooks remain on main (#38).

## Reproduce

```sh
RUST_TEST_THREADS=1 sh scripts/check.sh
cargo test --locked --test adversarial_boundaries -- --nocapture
cargo test --locked --lib journal::tests::blackbox -- --nocapture
```

## Tip prove (Linux, not Darwin)

- Fixtures tip after restack: `f7fca18f9b0288072f3b384bc7958ab9534eded7`
- Parent / main: `239f33f328606487d77bdce9078e1a4648254c46` (#38 squash `5a37ba0e` + #42)
- Restack: `git rebase --onto origin/main 39f15623` — 5 commits, no conflicts
- Host: Linux `6.12.94+` x86_64. Darwin live: not claimed.
- `RUST_TEST_THREADS=1 sh scripts/check.sh` exit 0 at 2026-09-17T13:31:00Z
- `cargo test --locked --test adversarial_boundaries -- --nocapture` 4/4 exit 0 at 2026-09-17T13:32:20Z
- `cargo test --locked --lib journal::tests::blackbox -- --nocapture` 3/3 exit 0 at 2026-09-17T13:32:25Z
- `shasum -a 256 -c SHA256SUMS.txt` OK at 2026-09-17T13:30:00Z

## Oracle

| Case | Outcome |
|---|---|
| `pause` after admit | Recheck/validate `Paused`; admission closed. |
| `retire_generation` after admit | Recheck/validate `EpochChanged`; a fresh admit still succeeds. |
| Permission change | Outstanding recheck `EpochChanged`; browser text may still admit. |
| Missing / unverified library or empty key | `Journal::create`/`open` fail; no new directory; planted bytes unchanged. |
| Pause inside `commit_accepted` via policy recheck | `RevokedInFlight(Paused)`; inspect/search empty. |
| Retire after accept | `RevokedInFlight(PolicyExcluded)`; admission stays open. |
| Forget vs in-flight | Invalidate failure leaves the row and pending work; successful retire deletes and reports `RevokedInFlight(SourceChanged)`. No reopen resurrection. |
