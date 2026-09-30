# Native-session acceptance

Living bookkeeping for [BRA-59](https://linear.app/brainf/issue/BRA-59/native-session-acceptance-gate-manifest-fake-vs-live-vs-physical-vs).
Copy [native-session-manifest.md](native-session-manifest.md) for each qualifying run.

This tree does not redefine the locked software-integration Oracle trigger.
[BRA-61](https://linear.app/brainf/issue/BRA-61) live-AX software has landed.
The operator `live_ax` class stays NOT_RUN until a qualifying run.
Physical lifecycle ([BRA-60](https://linear.app/brainf/issue/BRA-60)) and
personal-session authorization
([BRA-64](https://linear.app/brainf/issue/BRA-64)) are not implemented.
A filled class is not an M1 release.

| Class | What passed | Honest flags |
|---|---|---|
| `fake_acquisition` | Software integration; fake adapter; synthetic text | `live_ax=false`, `live_screencapture=false`, `capture_enabled=false` |
| `signed_fixture` | Signed Keychain/journal fixture on a named executable | same capture flags; `physical_*` still `NOT_RUN` unless class `physical` |
| `live_ax` | Real AX through the integrated runtime (synthetic documents) | `acquisition_type=live_ax`, `live_ax=true`, `live_screencapture=false` until that path ran |
| `physical` | Operator lock/sleep/logout/reboot + Keychain isolation | process-reopen is not this class |
| `personal_authz` | George-signed build + Kristian-scoped personal session | `content_type=personal` only here |

Linux Cloud Agents re-run `fake_acquisition` with
[`linux-fake-lane.md`](linux-fake-lane.md) (`sh scripts/linux-fake-lane.sh`).
That path does not promote `live_ax` or later classes.

Slice evidence stays under [`acceptance/`](../../acceptance/). Hosted Actions
billing is [BRA-55](https://linear.app/brainf/issue/BRA-55) and is non-gating.
