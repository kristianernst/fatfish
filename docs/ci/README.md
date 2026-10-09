# CI notes (fatfish)

`sh scripts/check.sh` is the local merge gate. `.github/workflows/ci.yml` is a partial mirror of that script and triggers on every PR, pushes to main, and workflow_dispatch but fails on billing (GitHub Actions). Tracked as BRA-55. Its job names are not a merge gate.

What `ci.yml` lists:

- `rustfmt` / `clippy` on `ubuntu-24.04`: `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -- -D warnings`
- `sp03 evidence`: `python3 -B scripts/sp03_evidence.py`
- `fake lane report self-test`: `python3 -B scripts/linux_fake_lane_reports.py --self-test`
- `test` on `macos-14`: `cargo test --locked`
- `probes` on `macos-14`: `cargo run --locked -- fixtures`, `sh scripts/build-probe.sh`, `shasum -a 256 -c SHA256SUMS.txt`

`check.sh` also runs these, which `ci.yml` does not:

- `scripts/no-network.sh`
- `scripts/test-install.sh`
- `scripts/test-supply-chain.sh` (offline tool lookup; not `scripts/supply-chain.sh`)
- `cargo clippy --locked --all-targets --features owner-ui -- -D warnings`
- `scripts/test-unshare-smoke.sh`

On Darwin, `check.sh` runs `scripts/build-probe.sh` as well (the `ci.yml` probes job lists that script). `shasum -a 256 -c SHA256SUMS.txt` is only in that probes job, not in `check.sh`.

`scripts/supply-chain.sh` (`cargo deny`, and `cargo audit` when installed) is not in `check.sh`, and no workflow runs it.

Do not enable force-push to `main`. George merges small / ordinary PRs; Kristian merges large / critical-path. While the Astra/Codex tip-review gate is paused (2026-10-02), hand off Ready with proofs and `sh scripts/check.sh` exit 0 and merge without Astra CLEAR.
