# CI notes (fatfish)

## Workflows

- `ci.yml` — one workflow, Rust checks once:
  - `rustfmt` / `clippy` on `ubuntu-24.04` (portable; pin from `rust-toolchain.toml`)
  - `sp03 evidence` on `ubuntu-24.04` (`python3 -B scripts/sp03_evidence.py`, same script as `scripts/check.sh`)
  - `test` on `macos-14` (SQLCipher test fixture + Cargo tests, including CommonCrypto)
  - `probes` on `macos-14` (fixtures, ad-hoc native probe, frozen checksums — not a second fmt/clippy/test)
- `scripts/check.sh` remains the local full loop (fmt, clippy, test, fixtures, Darwin native). CI does not invoke it.

Concurrency: cancel-in-progress per ref. Hosted Actions billing is BRA-55 and is not a workflow-correctness gate.

## Branch protection (owner)

In GitHub → Settings → Branches → rule for `main`, require these status checks before merge:

- `rustfmt`
- `clippy`
- `test`
- `probes`

Do not enable force-push to `main`. Kristian owns merges. Assistants may merge only after the Codex review gate passes and Kristian explicitly approves the merge.
