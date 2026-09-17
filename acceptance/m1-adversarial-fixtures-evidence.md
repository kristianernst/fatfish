# M1 adversarial fixtures — BRA-62 (Lars)

Black-box checks against public journal and policy APIs. No competing runtime.
Ryan’s in-tree hooks remain on #38.

## Reproduce

```sh
RUST_TEST_THREADS=1 sh scripts/check.sh
cargo test --locked --test adversarial_boundaries -- --nocapture
cargo test --locked --lib journal::tests::blackbox -- --nocapture
```

## Tip prove (Linux, not Darwin)

- Fixtures tip after rebase: `57b9437b167075086bc1ff9c057d7a50e023cd3c`
- Parent / frozen #38: `39f15623ee8eb050f3fb15a9c9a9c7db15d35605`
- Main: `1c9370fb9321b585d87f3131d734f09b02637bbb`
- Host: Linux `6.12.94+` x86_64. Darwin live: not claimed.
- `RUST_TEST_THREADS=1 sh scripts/check.sh` exit 0 at 2026-09-17T10:04:40Z
- `cargo test --locked --test adversarial_boundaries -- --nocapture` 4/4 exit 0 at 2026-09-17T10:04:45Z
- `cargo test --locked --lib journal::tests::blackbox -- --nocapture` 3/3 exit 0 at 2026-09-17T10:04:46Z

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
