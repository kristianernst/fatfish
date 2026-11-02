# CI notes (fatfish)

`sh scripts/check.sh` exit 0 on the PR's head is the only merge gate. `.github/workflows/ci.yml` is an advisory partial mirror of that script. It runs only when started by hand (workflow_dispatch): GitHub Actions fails on billing within seconds, before any step runs, so running it on every PR and push only produced red runs (BRA-55, FAT-2). Its job names and results are not a merge gate.

What `ci.yml` lists:

- `rustfmt` / `clippy` on `ubuntu-24.04`: `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -- -D warnings`
- `fake lane report self-test`: `python3 -B scripts/linux_fake_lane_reports.py --self-test`
- `test` on `macos-14`: `cargo test --locked`
- `probes` on `macos-14`: `cargo run --locked -- fixtures`, `sh scripts/build-app.sh`, `shasum -a 256 -c SHA256SUMS.txt`

`check.sh` also runs these, which `ci.yml` does not:

- `scripts/no-network.sh`
- `scripts/test-install.sh`
- `scripts/test-supply-chain.sh` (offline tool lookup; not `scripts/supply-chain.sh`)
- `cargo clippy --locked --all-targets --features owner-ui -- -D warnings`
- `scripts/test-unshare-smoke.sh`

On Darwin, `check.sh` runs `scripts/build-app.sh` as well (the `ci.yml` probes job lists that script). The SP-03 Keychain probe (`build-probe.sh`) and its evidence check (`sp03_evidence.py`) were removed in FAT-1. `shasum -a 256 -c SHA256SUMS.txt` is only in that probes job, not in `check.sh`.

`scripts/supply-chain.sh` (`cargo deny`, and `cargo audit` when installed) is not in `check.sh`, and no workflow runs it.

Do not enable force-push to `main`. George merges small / ordinary PRs; Kristian merges large / critical-path. A PR is ready with its proofs and `sh scripts/check.sh` exit 0 on its head.
