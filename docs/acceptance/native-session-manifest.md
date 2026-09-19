# Native-session acceptance manifest

Fill **one copy per qualifying run**. Leave other classes `NOT_RUN`.
Do not promote a class because a nearby class is green.

Store a filled copy as `docs/acceptance/YYYY-MM-DD-<class>-<shortsha>.md`
or attach the same fields on the owning Fleet issue.

**No keys, no captured personal content, no canary plaintext.** Counts,
booleans, hashes, command lines, and skip lists only.

This template does not change the locked software-integration Oracle trigger.

## Artifact identity

George requires `sh scripts/check.sh` exit 0 on a **clean** tree of the
**same** source commit that produced the executable under test, plus signed
Mac results for native classes (`signed_fixture`, `live_ax`, `physical`,
`personal_authz`).

A reviewed PR tip is not proof of a later-built artifact. BRA-49/#34 is the
example: reviewed tip `4bf7b82eb5de3c33f69b1408c804232881cc70c7`; squash
merge `6483766f8d67b9e46be25ca40248d2d1d4a16fc3` is a different commit.
Record the full SHA that `check.sh` and the executable actually used.

On Darwin, `scripts/check.sh` ends with an **ad-hoc** rebuild. For signed
classes, restore certificate/profile signing and hash **that** binary.

Hosted GitHub Actions is [BRA-55](https://linear.app/brainf/issue/BRA-55)
and is non-gating.

## Acquisition type × content type

Record both. A real native adapter reading synthetic text is not a fake
adapter returning synthetic text.

| `acquisition_type` | `content_type` | Allowed class |
|---|---|---|
| `fake` | `synthetic` | `fake_acquisition` |
| `none` | `none` | `signed_fixture` or `physical` with no capture |
| `none` | `synthetic` | `signed_fixture` that wrote a synthetic journal payload |
| `live_ax` | `synthetic` | `live_ax` |
| `live_screencapture` | `synthetic` | only if that adapter actually ran; keep `live_screencapture=false` otherwise |
| `live_ax` | `personal` | `personal_authz` only, after George + Kristian |

Illegal: `live_ax=true` with `acquisition_type=fake`; `content_type=personal`
outside `personal_authz`; `capture_enabled=true` on `fake_acquisition` or
`signed_fixture`; `physical` PASS from in-process reopen only; class PASS
with dirty tree or `check.sh` ≠ 0 on that commit.

`capture_enabled` here is the **evidence-report honesty flag**, not the
fixture policy document field (policy JSON may set `capture_enabled: true`
while the report still says `false`).

## Classes

### `fake_acquisition`

Software integration with a **fake** adapter through live policy + encrypted
journal. Implementation: [BRA-49](https://linear.app/brainf/issue/BRA-49).

Required: `acquisition_type=fake`, `content_type=synthetic`, `live_ax=false`,
`live_screencapture=false`, `capture_enabled=false`. Linux `check.sh` is
enough for this class. Signed Mac results are not implied.

Cloud Agents re-run this class on Linux via
[linux-fake-lane.md](linux-fake-lane.md) ([BRA-86](https://linear.app/brainf/issue/BRA-86)).

### `signed_fixture`

Certificate-signed Keychain + journal **fixture** on a named executable.
Harness: [BRA-48](https://linear.app/brainf/issue/BRA-48). Repeat on the
integrated candidate; an older harness SHA does not cover a newer binary.

Required: executable SHA-256, signing identity, entitlements, profile
expiry, Keychain backend. `physical_*` stays `NOT_RUN` unless class
`physical`. Capture flags stay false.

### `live_ax`

Live Accessibility through the **integrated** runtime. Implementation:
[BRA-61](https://linear.app/brainf/issue/BRA-61). Synthetic documents only.

Required: `acquisition_type=live_ax`, `live_ax=true`,
`live_screencapture=false` unless that path also ran; pause / revoke /
restart / forget on **this** executable; acquisition bound to authorized
process/element/window. Same `check.sh` + signed-Mac rule as above.

### `physical`

Operator lock / unlock, sleep / wake, logout / login, reboot, fast user
switch; already-open journal **and** reopen; second independently signed
app cannot read the fatfish Keychain item. Implementation:
[BRA-60](https://linear.app/brainf/issue/BRA-60).

Required: operator timestamps (no content), profile expiry, isolation
result. Process-reopen alone is `signed_fixture`, not this class.

### `personal_authz`

George signs the exact build + session scope; Kristian separately authorizes
personal capture within that scope. Holding:
[BRA-64](https://linear.app/brainf/issue/BRA-64).

Required: `content_type=personal` only here; still no personal payload in
the manifest. Does not authorize browsers, ScreenCapture, unattended daily
recording, or M1 release.

## Fields (every qualifying run)

| Field | Record |
|---|---|
| `run_class` | exactly one class above |
| `fleet_issue` | owning Linear id |
| `recorded_utc` | ISO-8601 |
| `source_commit` | full SHA (`git rev-parse HEAD`) |
| `working_tree` | `clean` or `dirty` + `git status --short` |
| `check_sh_exit` | `0` on this commit, this tree |
| `check_sh_host` | hostname / OS |
| `executable_path` | binary under test; `n/a` only for `fake_acquisition` cargo tests |
| `executable_sha256` | of that binary; required for signed classes |
| `build_features` | cargo features / `cfg`; SQLCipher **test fixture** vs production pin |
| `macos_version` | product version; `n/a` on Linux fake runs |
| `macos_build` | e.g. `26A428`; `n/a` on Linux fake runs |
| `architecture` | `arm64` / `x86_64` / … |
| `signing_identity` | certificate SHA-1; `adhoc` or `n/a` |
| `team_identifier` | or `n/a` |
| `entitlements` | application-identifier, no extras claimed |
| `profile_uuid` | or `n/a` |
| `profile_expires_utc` | or `n/a` |
| `hardened_runtime` | true/false/`n/a` |
| `acquisition_type` | `fake` / `live_ax` / `live_screencapture` / `none` |
| `content_type` | `synthetic` / `personal` / `none` |
| `live_ax` | boolean |
| `live_screencapture` | boolean |
| `capture_enabled` | honesty flag |
| `commands` | each command + exit status |
| `executed_tests` | names |
| `explicit_skips` | names; include unrun classes |
| `class_result` | `PASS` / `FAIL` / `NOT_RUN` / `BLOCKED` |
| `release_approved` | `false` unless a later owner decision says otherwise |

## Blank run

```text
run_class:
fleet_issue:
recorded_utc:
source_commit:
working_tree:                 # clean | dirty (+ git status --short)
check_sh_exit:
check_sh_host:
executable_path:
executable_sha256:
build_features:
macos_version:
macos_build:
architecture:
signing_identity:
team_identifier:
entitlements:
profile_uuid:
profile_expires_utc:
hardened_runtime:
acquisition_type:
content_type:
live_ax:
live_screencapture:
capture_enabled:
commands:
  - cmd:
    exit:
executed_tests:
explicit_skips:
class_result:
release_approved: false
```

JSONL (same fields, no secrets):

```json
{
  "kind": "native_session_run",
  "run_class": null,
  "fleet_issue": null,
  "recorded_utc": null,
  "source_commit": null,
  "working_tree": null,
  "check_sh_exit": null,
  "executable_sha256": null,
  "build_features": null,
  "macos_version": null,
  "macos_build": null,
  "architecture": null,
  "signing_identity": null,
  "team_identifier": null,
  "profile_expires_utc": null,
  "acquisition_type": null,
  "content_type": null,
  "live_ax": false,
  "live_screencapture": false,
  "capture_enabled": false,
  "class_result": "NOT_RUN",
  "release_approved": false
}
```

## Worked classification (existing packets, not re-run here)

### BRA-49/#34 — `fake_acquisition`

| Field | Value |
|---|---|
| `run_class` | `fake_acquisition` |
| `fleet_issue` | BRA-49 |
| `source_commit` | reviewed tip `4bf7b82eb5de3c33f69b1408c804232881cc70c7` (`check.sh` 0 at 2026-09-17T01:03:05Z) |
| merge SHA | `6483766f8d67b9e46be25ca40248d2d1d4a16fc3` — **not** the reviewed tip |
| `working_tree` | clean (as reported on that tip) |
| `check_sh_host` | Linux |
| `executable_sha256` | n/a (cargo test; SQLCipher **test** fixture; production pin unset) |
| `acquisition_type` | `fake` |
| `content_type` | `synthetic` |
| `live_ax` | `false` |
| `live_screencapture` | `false` |
| `capture_enabled` | `false` |
| `class_result` | `PASS` for this class only |
| evidence | [`acceptance/m1.3-enrolled-app-evidence.md`](../../acceptance/m1.3-enrolled-app-evidence.md) |
| skips | `live_ax`, `live_screencapture`, `physical`, `personal_authz` |

That packet does not prove a signed executable later built from `6483766`
or from a dirty tree.

### BRA-48 signed harness — `signed_fixture`

| Field | Value |
|---|---|
| `run_class` | `signed_fixture` |
| `fleet_issue` | BRA-48 |
| `source_commit` | worktree base `ebe37db8f57a8e37e63402d48b0cf90bd77f6bde` (not current main) |
| host | macOS 27.0, build `26A428`, arm64 (KristiaacStudio) |
| `executable_sha256` | `3c9a978ac63321d8d5897bc831fa88f4ac88aceee5c124238beabd2e29459294` |
| `signing_identity` | `266FD1FCDF092478FD87E76F8B7E49018858E634` |
| `team_identifier` | `3UB628Z9X5` |
| `profile_expires_utc` | `2026-09-22T21:08:47Z` |
| `acquisition_type` | `none` (Keychain/journal fixture; payload synthetic when written) |
| `content_type` | `synthetic` |
| `live_ax` | `false` |
| `live_screencapture` | `false` |
| `capture_enabled` | `false` |
| `class_result` | `PASS` for this class on **that** executable only |
| evidence | [`acceptance/sp03-macos-signed-harness.md`](../../acceptance/sp03-macos-signed-harness.md) |
| skips | `physical`, `live_ax`, `personal_authz`; development identity |

Do not treat this harness as covering the BRA-49 integrated candidate.

### Not run

| Class | Owner | Status |
|---|---|---|
| `live_ax` | BRA-61 | `NOT_RUN` |
| `physical` | BRA-60 | `NOT_RUN` |
| `personal_authz` | BRA-64 | `NOT_RUN` |
