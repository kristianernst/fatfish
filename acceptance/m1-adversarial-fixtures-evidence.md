# M1 adversarial fixtures — BRA-62 (Lars)

Black-box checks against public journal and policy APIs. No competing runtime.
Ryan’s in-tree hooks remain on main (#38).

## Reproduce

```sh
RUST_TEST_THREADS=1 sh scripts/check.sh
cargo test --locked --test it adversarial_boundaries -- --nocapture
cargo test --locked --lib journal::tests::blackbox -- --nocapture
```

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
