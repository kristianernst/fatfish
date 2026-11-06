# SP-03 physical lifecycle, Keychain isolation, profile renewal — BRA-60

> **Retired (FAT-1, 2026-11-02).** The Keychain / Personal Team continuity path is retired; fatfish keys its journal from an owner-only `agents.key` file. The harness, fixture and scripts named here are deleted (last present at `6cf37eb`). Kept as a historical record; nothing here is runnable.


Harness/evidence scaffolding for Kristian’s Mac. Software checks in this repo do
**not** pass physical gates. Do not record PASS without an operator timestamp.

Living companion to the BRA-48 smoke: [signed harness](../../acceptance/sp03-macos-signed-harness.md),
[honest matrix](../../acceptance/sp03-physical-matrix.json). Ryan owns production
Keychain/runtime fixes; this stream only extends the signed probe and evidence.

## Keychain implementation the harness uses

| Item | Value |
|---|---|
| Implementation | **Data Protection Keychain** (`kSecUseDataProtectionKeychain = true`) |
| Not used | File-based login keychain; no `kSecUseDataProtectionKeychain = false` fallback |
| Accessibility | `WhenUnlockedThisDeviceOnly` |
| Synchronizable | false |
| Access group | Private application identifier (`TEAMID.org.fatfish.m1.probe`) |
| Sharing groups | None |
| Service / account | `org.fatfish.m1.sp03.synthetic` / `fixture-key-v1` |
| Interaction | `LAContext.interactionNotAllowed = true` |
| Create | `SecItemAdd` only; duplicate returns `-25299`; no silent replace |
| Isolation app | Bundle `org.fatfish.m1.isolation`; own service `org.fatfish.m1.sp03.isolation` |

Confirm on the signed binary: `"$probe" keychain-policy`.

## Non-claims

- Physical rows in the matrix stay `NOT_RUN` until Kristian executes them.
- Missing-entitlement (empty entitlements, bundle `org.fatfish.m1.denied`) is **not**
  second-app isolation.
- `sh scripts/check.sh` proving the template is honest is not a physical pass.
- No capture approval or release from BRA-60 alone.
- Profile renewal is an owner action via Al. The matrix status is `NOT_RENEWED`; the recorded deadline has passed. This repo does
  not drive the Apple Developer portal.

## Software already proven (no Mac)

`sh scripts/check.sh` includes `python3 -B scripts/sp03_evidence.py` and the journal
fail-closed tests named in the matrix `software_proven` object: wrong/missing key
must not create or reset a store; a held open handle samples then releases for
reopen. Those tests do not prove lock/sleep/logout/reboot.

## Kristian runbook

Host: the intended signed Mac. Synthetic fixture only. Do not attach keys or
personal content.

```sh
security find-identity -v -p codesigning
sh scripts/check.sh
sh scripts/provision-probe.sh 3UB628Z9X5
sh scripts/provision-probe.sh 3UB628Z9X5 org.fatfish.m1.isolation
sh scripts/build-probe.sh 266FD1FCDF092478FD87E76F8B7E49018858E634 \
  path/to/fatfish.provisionprofile
sh scripts/build-probe.sh 266FD1FCDF092478FD87E76F8B7E49018858E634 \
  path/to/isolation.provisionprofile \
  native/IsolationInfo.plist target/native/FatFishIsolation.app
```

Leave a fixture key and journal in place for transitions (do **not** finish with
`check-sp03.py`, which deletes them):

```sh
PROBE=target/native/FatFishProbe.app/Contents/MacOS/FatFishProbe
DIR=/absolute/new-sp03-lifecycle
"$PROBE" keychain-create   # expect 0, or -25299 if the item already exists
# BRA-170: empty library slot selects the linked SQLCipher.
"$PROBE" journal-create "" "$DIR"
python3 -B scripts/check-sp03-lifecycle.py snapshot "$DIR"
```

### Physical rows (operator timestamps required)

For **lock/unlock**, **sleep/wake**, and **fast user switching**, hold the open
handle, perform the transition, then reopen in a new process:

```sh
python3 -B scripts/check-sp03-lifecycle.py hold "$DIR" 120
# during the 120s window: lock/unlock, or sleep/wake, or fast user switch
python3 -B scripts/check-sp03-lifecycle.py after "$DIR"
```

For **logout/login** and **reboot**, the process cannot survive. Snapshot, perform
the transition, then `after`. `already_open_handle` is `n/a_process_does_not_survive`.

Copy observed JSON into `acceptance/sp03-physical-matrix.json` with `operator`,
`operator_utc` (RFC3339 `Z`), reopen status, journal hash equality, and
`resume_paused: true`. For lock/sleep/FUS/`open_handle_then_reopen`, PASS also
needs `already_open_handle: true` and an integer `keychain_os_status_during`
from the hold sample. Logout/reboot keep `already_open_handle:
n/a_process_does_not_survive`. The checker accepts completed evidence; it does
not require the committed file to stay `NOT_RUN`.

Expected privacy: capture stays paused after reopen; failed key retrieval must not
create a replacement journal or change fixture bytes.

### Second independently signed app

```sh
python3 -B scripts/check-sp03-lifecycle.py isolation \
  266FD1FCDF092478FD87E76F8B7E49018858E634 "$DIR"
```

PASS requires: isolation app creates/reads **its own** item (`own_item_os_status:
0`); default-group cross-read `-25300` (`errSecItemNotFound`); named-foreign-group
read/update/delete `-34018` (`errSecMissingEntitlement`); fatfish can still read
its item; journal hashes unchanged. Any other nonzero OSStatus is not isolation.
Missing isolation.app is `NOT_RUN`, not FAIL. Missing-entitlement-only results
must not be recorded as isolation PASS.

### Profile renewal (via Al; record exact expiry)

Renew the development profile via Al. The matrix status is `NOT_RENEWED`; the recorded deadline has passed. Do not wait on AX.

After Al returns the new profile and you re-sign:

```sh
python3 -B scripts/check-sp03-lifecycle.py record-profile path/to/new.provisionprofile
python3 -B scripts/check-sp03-lifecycle.py resign "$DIR"
```

`after` must show `duplicate_create_os_status: -25299` (no silent replace),
`key_read_os_status: 0`, journal reopen PASS, hashes unchanged. Set
`profile_renewal.status` to `RENEWED` and put the same
`expires_utc_after_renewal` on the renewal object and the resign row. A
row-only timestamp without `RENEWED` is not resign PASS.
If access fails, leave the journal untouched; do not `keychain-create` a new key
as recovery.

## Cleanup

Only after the matrix is recorded:

```sh
"$PROBE" keychain-delete-fixture
rm -rf "$DIR"
```

Never delete a pre-existing non-fixture item.
