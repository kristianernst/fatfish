# SP-03 signed macOS journal harness — BRA-48

> **Retired (FAT-1, 2026-11-02).** The Keychain / Personal Team continuity path is retired; fatfish keys its journal from an owner-only `agents.key` file. The harness, fixture and scripts named here are deleted (last present at `6cf37eb`). Kept as a historical record; nothing here is runnable.


The scoped signed-harness smoke passes on KristiaacStudio: the provisioned app
creates and retrieves its Data Protection Keychain key, writes the M1.2 encrypted
journal, reopens it in a fresh process, and fails closed on wrong/missing keys and
missing signing entitlements. The fixture key and encrypted directory are removed
after success. [Machine-readable evidence](sp03-macos-evidence.jsonl).

**The native release gate remains blocked.** This is a development identity and a
synthetic fixture, not proof of lock/logout/reboot behavior or capture permission.
No AX, ScreenCaptureKit or browser capture command is run.

## Identity and artifact

| Item | Observed value |
|---|---|
| Base | BRA-45/#22 `ebe37db8f57a8e37e63402d48b0cf90bd77f6bde` |
| Worktree | `/private/tmp/fatfish-bra48`, separate from BRA-45 and BRA-50 |
| Host | macOS 27.0, build `26A428`, arm64 |
| Signing certificate SHA-1 | `266FD1FCDF092478FD87E76F8B7E49018858E634` |
| TeamIdentifier | `3UB628Z9X5`; use the certificate OU/signature, not its display-name suffix |
| Application identifier / private group | `3UB628Z9X5.org.fatfish.m1.probe` |
| Profile | Apple-issued `e55ea78e-07dd-49a1-8d1d-e90589cced43`, this Mac, expires **2026-09-22 21:08:47 UTC** |
| Hardened runtime | Enabled; no library-validation exception, debugger entitlement or extra sharing group |
| SQLCipher | Community 4.19.0, existing pinned source/tarball; CommonCrypto |
| Signed dylib SHA-256 | `03cb17560b78cb11cbf3b92c585131701a624b5a533971550a99edfa5a2c0b64` |

The dylib is signed with the same team before its bytes are pinned. CommonCrypto
reports `unknown` for its version here; eligibility also requires the exact kernel
OS build. An OS update, different dylib/signature or provider fails the production
pin. Test artifacts have a separate cache/manifest and rebuild after OS changes.
Neither script silently updates the production pin. Certificate signatures can
change the hash on rebuild; the recorded artifact is host evidence, not a claim of
byte-reproducible signed distribution builds.

## What passed

| Check | Evidence |
|---|---|
| Provisioning | Existing Xcode Personal Team issued the matching profile; no new account or paid enrollment |
| Native loading | Certificate/profile app loads the same-team signed SQLCipher snapshot with hardened validation enabled |
| Key acquisition | `SecItemAdd` and subsequent process `SecItemCopyMatching` return 0; 32 bytes, `WhenUnlockedThisDeviceOnly`, synchronization false, exact private group |
| Duplicate creation | `-25299` (`errSecDuplicateItem`); subsequent journal reopen succeeds with the original key |
| Journal round trip | One synthetic observation committed, verified by search/read, closed, reopened in a separate process; starts paused |
| Wrong key | Actual journal open returns `sqlite_query_26` (`SQLITE_NOTADB`); DB/WAL/SHM/journal hashes unchanged |
| Plaintext scan | No SQLite plaintext header or synthetic canary in DB/WAL/SHM/journal, including the live WAL after commit |
| Missing key | `-25300` (`errSecItemNotFound`) before creation and after explicit fixture-key deletion; no new directory, existing files unchanged |
| Missing entitlement | Separately signed bundle without the expected entitlement rejects add/read/delete and store open before Security/database access |
| Plain SQLite | In-memory inspection is ineligible; actual journal creation rejects the missing pinned file before reserving a store (system SQLite resides in the dyld cache) |
| Repository checks | `sh scripts/check.sh`: rustfmt, Clippy, 177 Rust tests, synthetic fixtures, native compilation; frozen checksums pass |

The missing-entitlement control returns the harness's `errSecMissingEntitlement`
guard (`signing_access_group_valid: false`), not a claimed OS access-control test
against a second provisioned app. BRA-60 adds `keychain-cross` on a separately
provisioned `org.fatfish.m1.isolation` app; that OS isolation row stays **NOT_RUN**
until Kristian provisions the second identity. Before adding the profile, the original harness
also received **OSStatus -34018 from SecItemAdd**; certificate signing alone was
insufficient. All key operations forbid interaction. Keys cross the Swift/Rust ABI
only as a borrowed in-memory buffer; no argument, environment, log or key file is
used. Buffer clearing does not claim elimination of every framework/OS memory copy.

## Physical matrix and Keychain implementation (BRA-60)

The harness uses the **Data Protection Keychain** (`kSecUseDataProtectionKeychain`),
not the file-based login keychain. Item access is `WhenUnlockedThisDeviceOnly`,
synchronization false, private application-identifier group, interaction forbidden.
Operator runbook, isolation driver, and the honest **NOT_RUN** matrix:

- [Physical lifecycle runbook](../docs/test-plans/sp03-physical-lifecycle.md)
- [Physical matrix template](sp03-physical-matrix.json)

`journal-hold` keeps one keyed journal open for lock/sleep/fast-user-switch sampling.
Logout/reboot cannot keep that handle. `check-sp03.py` still deletes its own smoke
fixture and still reports `physical_lock: NOT_RUN`.

## Reproduce

> **Historical (pre-BRA-169):** these steps build and pin a dlopen SQLCipher artifact with `scripts/build-sqlcipher.sh`. BRA-169 removed that script, the per-platform artifact pins and the loader. SQLCipher is now statically linked — use `sh scripts/vendor-sqlcipher.sh --check`, see [`vendor/sqlcipher-4.19.0/PROVENANCE.md`](../vendor/sqlcipher-4.19.0/PROVENANCE.md) and [`build.rs`](../build.rs), and `cargo run --locked -- sqlcipher-linked`. This run is not reproducible as written. The evidence above is unchanged. Restore the old recipe with `git show c252deb4:scripts/build-sqlcipher.sh`.

Run from this worktree on the intended Mac. These are explicit synthetic Keychain
operations; they are not part of the ordinary `scripts/check.sh` loop.

```sh
security find-identity -v -p codesigning
sh scripts/provision-probe.sh 3UB628Z9X5
# HISTORICAL (pre-BRA-169): scripts/build-sqlcipher.sh was deleted — do not run.
# Restore with: git show c252deb4:scripts/build-sqlcipher.sh
# sh scripts/build-sqlcipher.sh 266FD1FCDF092478FD87E76F8B7E49018858E634
```

> **Historical (pre-BRA-169):** reviewing a signed dylib hash/provider/OS build and
> recording a new per-platform artifact entry no longer applies under the linked
> backend. Use the vendor check / PROVENANCE / `build.rs` / `sqlcipher-linked`
> pointers above instead.

Use the intended certificate fingerprint,
not the human-readable certificate suffix, for both builds.

```sh
sh scripts/check.sh
shasum -a 256 -c SHA256SUMS.txt
sh scripts/build-probe.sh 266FD1FCDF092478FD87E76F8B7E49018858E634 \
  target/sp03-provisioning/build/Build/Products/Debug/Probe.app/Contents/embedded.provisionprofile
# BRA-170: the library path is gone; the probe uses the linked SQLCipher.
python3 -B scripts/check-sp03.py 266FD1FCDF092478FD87E76F8B7E49018858E634 \
  /absolute/worktree/target/new-sp03-fixture
```

`scripts/check.sh` ends with an **ad-hoc rebuild**. Restore the certificate/profile
signature afterward. `check-sp03.py` requires a missing fixture key and two unused
directory names (the supplied name and its `-denied` sibling). It does not delete a
pre-existing key. A failed run after creation leaves its owned fixture for diagnosis;
after inspecting that failure, explicitly run `keychain-delete-fixture` with the
provisioned probe and remove only that run's synthetic directory before retrying.
Never use key deletion or creation as recovery for an existing journal.

`provision-probe.sh` uses the existing Xcode account and allows provisioning updates.
It requests the fixed probe bundle's macOS development profile. On this host Xcode
first failed loading `IDESimulatorFoundation` because `DVTDownloads` lacked a symbol;
the prescribed `xcodebuild -runFirstLaunch` completed successfully, after which
provisioning worked. No framework patch, entitlement bypass or key fallback was used.

## Remaining gates and owners

| Gate | Prerequisite owner / next evidence |
|---|---|
| Physical lock, user switching, sleep, logout and reboot | **Kristian** operates/timestamps the physical transitions using [the BRA-60 runbook](../docs/test-plans/sp03-physical-lifecycle.md). `journal-hold` covers already-open handles; logout/reboot are reopen-only. Matrix rows stay **NOT_RUN** until executed. |
| Isolation from another provisioned app | **Kristian** provisions `org.fatfish.m1.isolation` and runs `check-sp03-lifecycle.py isolation`. Missing-entitlement is not this test. |
| Profile renewal / distribution identity | **NOT_RENEWED**. Renewal is still Kristian via Al. The recorded profile expiry is in the table above. Record `expires_utc_after_renewal`. Prove pre-existing key/journal after re-sign (`-25299` on create, no silent replace). This repo does not implement Apple Developer portal steps. |
| Full temp/swap and physical durability evidence | Separate acceptance work; the scoped canary scan and existing fault tests do not establish absence of OS spill or real power-loss behavior. |

Apple references: [Data Protection Keychain and profile authorization](https://developer.apple.com/documentation/technotes/tn3137-on-mac-keychains),
[profile contents](https://developer.apple.com/documentation/technotes/tn3125-inside-code-signing-provisioning-profiles),
[private application access groups](https://developer.apple.com/documentation/security/sharing-access-to-keychain-items-among-a-collection-of-apps),
[hardened library validation](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.cs.disable-library-validation).
