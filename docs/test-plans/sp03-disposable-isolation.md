# Disposable Keychain isolation — BRA-72

> **Retired (FAT-1, 2026-11-02).** The Keychain / Personal Team continuity path is retired; fatfish keys its journal from an owner-only `agents.key` file. The harness, fixture and scripts named here are deleted (last present at `6cf37eb`). Kept as a historical record; nothing here is runnable.


This standalone helper proves isolation for disposable items under the same
Data Protection Keychain policy and private application identifiers as the
SP-03 probe. It does not open the journal, use AX, or establish personal-capture
approval. George decides whether this equivalent-policy evidence discharges
the broader [BRA-60](https://linear.app/brainf/issue/BRA-60) isolation gate.

The original service `org.fatfish.m1.sp03.synthetic`, account `fixture-key-v1`,
journal and signed candidate remain separate read-only continuity evidence.
**Do not run `keychain-cross` or `check-sp03-lifecycle.py isolation` against a
preserved baseline.** Those older mutation commands target its original key.

## Build and source checks

```sh
sh scripts/build-keychain-isolation.sh
```

The build uses Swift warnings-as-errors, runs `self-test` without Keychain or
signing calls, and creates a fresh `target/keychain-isolation.XXXXXX` directory.
The two app bundles contain the same helper executable with distinct bundle
identifiers. Building does not provision, sign with an identity, or run native
Keychain operations. Require `DISPOSABLE_ISOLATION_SELF_TEST_PASS`,
`keychain_operations: 0`, and `signed_isolation: NOT_RUN`.

The pure checks cover fixed namespaces, UUID account validation, private signing
identities, stored-item policy validation, and exact OSStatus matching. They
reject authentication failure, locked-Keychain denial, duplicate-item and
parameter errors as substitutes for the expected isolation result.

## Sign the independent apps

The operator supplies the absolute helper directory printed by the build,
certificate SHA-1, and existing matching owner/tester profiles. Profiles are
read and copied into the new helpers; this does not renew them or change the
original candidate. Use the same authorized team for both apps.

```sh
set -eu
# Set HELPERS, IDENTITY, OWNER_PROFILE and TESTER_PROFILE to verified values.
test -d "$HELPERS/Owner.app"
test -d "$HELPERS/Tester.app"
for ROLE in Owner Tester; do
  case "$ROLE" in
    Owner) PROFILE=$OWNER_PROFILE ;;
    Tester) PROFILE=$TESTER_PROFILE ;;
  esac
  APP="$HELPERS/$ROLE.app"
  security cms -D -i "$PROFILE" > "$HELPERS/$ROLE-profile.plist"
  python3 scripts/probe-entitlements.py "$HELPERS/$ROLE-profile.plist" "$IDENTITY" \
    "$APP/Contents/Info.plist" "$HELPERS/$ROLE-entitlements.plist"
  cp "$PROFILE" "$APP/Contents/embedded.provisionprofile"
  codesign --force --sign "$IDENTITY" --options runtime --timestamp=none \
    --entitlements "$HELPERS/$ROLE-entitlements.plist" "$APP"
  codesign --verify --strict --verbose=2 "$APP"
  codesign -d --verbose=4 "$APP" 2> "$HELPERS/$ROLE-signature.txt"
  codesign -d --entitlements - "$APP" > "$HELPERS/$ROLE-signed-entitlements.txt"
  shasum -a 256 "$APP/Contents/MacOS/KeychainIsolation" > "$HELPERS/$ROLE-executable.sha256"
done
shasum -a 256 native/KeychainIsolation.swift scripts/build-keychain-isolation.sh > "$HELPERS/source.sha256"
git rev-parse HEAD > "$HELPERS/source-commit.txt"
```

Inspect both signed entitlement text files: owner is `TEAM.org.fatfish.m1.probe`, tester
is `TEAM.org.fatfish.m1.isolation`. Neither gets the other's group or any shared
Keychain group. The helper itself rejects mismatched team/application identifiers
and an explicit Keychain access-group array other than its own single identifier.

## Run the bounded proof

Run from an unlocked operator session. Every Keychain call creates a fresh
`LAContext` with `interactionNotAllowed = true`; no prompt or login-Keychain
fallback is allowed. The services are fixed in the source:

| Item | Service | Private group |
| --- | --- | --- |
| Owner canary | `org.fatfish.m1.sp03.disposable.owner.v1` | `TEAM.org.fatfish.m1.probe` |
| Tester control | `org.fatfish.m1.sp03.disposable.tester.v1` | `TEAM.org.fatfish.m1.isolation` |

Both use account `bra72-disposable-<UUID>`, generic password,
`kSecUseDataProtectionKeychain = true`,
`WhenUnlockedThisDeviceOnly`, and `synchronizable = false`. The stored policy,
32-byte length and value are checked on successful reads. Only the random owner
canary's SHA-256 digest is printed; no item bytes are logged.

```sh
set -eu
OWNER="$HELPERS/Owner.app/Contents/MacOS/KeychainIsolation"
TESTER="$HELPERS/Tester.app/Contents/MacOS/KeychainIsolation"
EVIDENCE=$(mktemp -d "$HELPERS/evidence.XXXXXX")
TOKEN=$(uuidgen | tr '[:upper:]' '[:lower:]')
printf '%s\n' "$TOKEN" > "$EVIDENCE/run-token.txt"
"$OWNER" owner-create "$TOKEN" > "$EVIDENCE/owner-before.jsonl"
CANARY_SHA256=$(python3 - "$EVIDENCE/owner-before.jsonl" <<'PY'
import json
import sys
from pathlib import Path

rows = [json.loads(line) for line in Path(sys.argv[1]).read_text().splitlines()]
ready = [row for row in rows if row.get("status") == "DISPOSABLE_OWNER_READY"]
assert len(ready) == 1 and ready[0]["stored_policy_valid"] is True
print(ready[0]["canary_sha256"])
PY
)
"$TESTER" tester-exercise "$TOKEN" > "$EVIDENCE/tester.jsonl"
"$OWNER" owner-verify "$TOKEN" "$CANARY_SHA256" > "$EVIDENCE/owner-after.jsonl"
cat "$EVIDENCE/owner-before.jsonl" "$EVIDENCE/tester.jsonl" "$EVIDENCE/owner-after.jsonl"
```

Every command must exit 0. Require this ordered evidence:

1. `owner_add` and `owner_read_before`: `0`, then `DISPOSABLE_OWNER_READY`.
2. Tester `control_add`, `control_read_before`, `control_update`,
   `control_read_after`, `control_delete`: all `0`; deletion reread: `-25300`.
3. `foreign_read_default`: `-25300`; `foreign_read_named`,
   `foreign_update_named`, `foreign_delete_named`: exactly `-34018`.
4. `DISPOSABLE_FOREIGN_OPERATIONS_DENIED`, then owner `owner_read_after`: `0`
   and `DISPOSABLE_OWNER_UNCHANGED` with the initial digest.

The tester summary alone is incomplete: an owner canary must exist before the
foreign attempts and remain readable with the same digest afterwards. The
helper stops at the first unexpected status/value, exits 2, and never resets or
replaces an item. On failure, retain logs/items and investigate; do not silently
retry with another token. The owner canary is deliberately retained, with no
delete command. The tester deletes only its own newly added disposable control.

Preserve source/diff, source and signed-executable hashes, profiles' expiry
metadata, signed entitlements, command exits, and all three JSONL files. Keep
this disposable proof distinct from original-key read denial, original journal
marker continuity, physical lifecycle rows, and George's acceptance decision.
