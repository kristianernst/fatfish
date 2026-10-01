# Linux fake lane (BRA-86)

Cloud Agent path for [BRA-59](https://linear.app/brainf/issue/BRA-59) class
`fake_acquisition` only. No Mac, no Accessibility, no Studio prove.

This is not `live_ax`, `signed_fixture`, `physical`, or `personal_authz`.
A green run does not authorize personal capture or M1 release.

## Re-run

From a Linux worktree on the commit under test:

```sh
git rev-parse HEAD
git status --short
sh scripts/linux-fake-lane.sh
sh scripts/check.sh
```

`linux-fake-lane.sh` is the feature-path entrypoint. It reuses existing
FakeAdapter surfaces (no new acquisition):

| Step | Existing surface |
|---|---|
| owner enroll→start→pause→revoke→reopen | `cargo test --locked --lib owner` ([BRA-63](https://linear.app/brainf/issue/BRA-63)) |
| policy + journal E2E | `cargo test --locked --lib runtime::enrolled_app` ([BRA-49](https://linear.app/brainf/issue/BRA-49)) |
| journal inspector | `cargo test --locked --lib journal::tests::test_inspector` |
| policy contract | `cargo test --locked --test policy_contract` |
| synthetic fixtures | `cargo run --locked -- fixtures` |

`check.sh` remains the tip gate (fmt, Clippy, full `cargo test`, fixtures,
SP-03 evidence checker). It already includes the tests above.

Require exit 0 from both scripts. Reports must show
`run_class=fake_acquisition`, `acquisition_type=fake`,
`content_type=synthetic`, `live_ax=false`, `live_screencapture=false`,
`capture_enabled=false`, `release_approved=false`.

## Fail closed

- `FATFISH_LIVE_AX=1` exits 2. Unset it; this lane cannot promote live AX.
- Missing OpenSSL headers on Linux exits 2:
  `sudo DEBIAN_FRONTEND=noninteractive apt-get install -y libssl-dev`
  ([BRA-57](https://linear.app/brainf/issue/BRA-57)).
- Output that labels `live_ax` / `physical` / `personal_authz` / `signed_fixture`
  is rejected, including when libtest prefixes `test <name> ... ` on the same
  line as `Report::emit` JSON (`RUST_TEST_THREADS=1` / single-CPU).
- The SQLCipher test fixture is not the production pin in `native/sqlcipher-build.json`. The CLI exits 2 unless the library matches that pin.

## Gate labels

Copy [native-session-manifest.md](native-session-manifest.md) if filing a
qualifying `fake_acquisition` packet. Fill `run_class=fake_acquisition`.
Leave `live_ax`, `physical`, and `personal_authz` as `NOT_RUN`.

Lane B (Studio live AX) is [BRA-61](https://linear.app/brainf/issue/BRA-61) /
[BRA-64](https://linear.app/brainf/issue/BRA-64) and does not block this path.
