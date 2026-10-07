# CI notes (fatfish)

## Workflows

- `ci.yml` — one workflow, Rust checks once:
  - `rustfmt` / `clippy` on `ubuntu-24.04` (portable; pin from `rust-toolchain.toml`)
  - Ubuntu Python tails, same commands as `scripts/check.sh` (not `scripts/linux-fake-lane.sh`):
    - `sp03 evidence`: `python3 -B scripts/sp03_evidence.py`
    - `fake lane report self-test`: `python3 -B scripts/linux_fake_lane_reports.py --self-test`
  - `test` on `macos-14` (SQLCipher test fixture + Cargo tests, including CommonCrypto)
  - `probes` on `macos-14` (fixtures, ad-hoc native probe, frozen checksums — not a second fmt/clippy/test)
- `scripts/check.sh` remains the local full loop (fmt, clippy, test, fixtures, Darwin native). CI does not invoke it.

Concurrency: cancel-in-progress per ref. Hosted Actions billing is BRA-55 and is not a workflow-correctness gate.

## Branch protection (owner)

In GitHub → Settings → Branches → rule for `main`, require these status checks before merge:

- `rustfmt`
- `clippy`
- `sp03 evidence`
- `fake lane report self-test`
- `test`
- `probes`

Do not enable force-push to `main`. George merges small / ordinary PRs; Kristian merges large / critical-path. While the Astra/Codex tip-review gate is paused (2026-10-02), hand off Ready with proofs and `sh scripts/check.sh` exit 0 and merge without Astra CLEAR.
