# SP-03 pin and Linux encryption evidence — BRA-42

> **Historical (pre-BRA-169):** this page describes the dlopen artifact pin: `scripts/build-sqlcipher.sh`, `sqlcipher-inspect <library>` and the per-platform artifact hashes. BRA-169 removed all three. SQLCipher is now statically linked from the vendored amalgamation (`linked` in `native/sqlcipher-build.json`). Current checks: `sh scripts/vendor-sqlcipher.sh --check`, [`vendor/sqlcipher-4.19.0/PROVENANCE.md`](../../vendor/sqlcipher-4.19.0/PROVENANCE.md), [`build.rs`](../../build.rs), and `cargo run --locked -- sqlcipher-linked`. Restore the old recipe with `git show c252deb4:scripts/build-sqlcipher.sh`. The present tense below describes the BRA-42 state, and the evidence is unchanged.

**macOS follow-up:** [BRA-48 signed-harness evidence](../../acceptance/sp03-macos-signed-harness.md)
records the macOS artifact, provisioned Keychain round trip and journal failures.
The Linux run below is historical; its missing-certificate/artifact observations
are superseded there. Physical native release gates remain blocked.

Resolves the SQLCipher source/build half of SP-03. Signed Keychain/journal harness
landed in [BRA-48](../../acceptance/sp03-macos-signed-harness.md); physical lock/sleep/logout/reboot
stay BRA-60 Holding. See [Still blocked](#still-blocked).

The M1.0 candidate, SQLCipher Community 4.19.0, is still current: it is the newest tag on
`sqlcipher/sqlcipher` as of this run, published 2026-09-08. No change of candidate is
needed.

## What is pinned

[`native/sqlcipher-build.json`](../../native/sqlcipher-build.json) is the acceptance pin;
`scripts/build-sqlcipher.sh` was the build recipe (removed in BRA-169; SQLCipher is now
statically linked — see `scripts/vendor-sqlcipher.sh --check` and `build.rs`). The
split kept one source of truth for each: the script decided how to build, the pin decided
what the result must be.

| Pinned value | Value |
|---|---|
| Source | `github.com/sqlcipher/sqlcipher`, tag `v4.19.0`, commit `c4b275a47932888216bade83aff2bbc73df0ff85` |
| Tarball SHA-256 | `7075f96cbabe45b4ecfc2e6b1745a625f856f695b0827a5506ce9ed85b906aa0` |
| Embedded SQLite | 3.53.4, source id `2026-07-24 19:02:57 bf7c7f30031888f4e796e429ab3978879485813aaca6f641c7b33e4e0945alt1` |
| Minimum SQLite | 3.51.3, for the WAL-reset fix required by spec §13.3 |
| Compile options | `HAS_CODEC`, `ENABLE_FTS5`, `TEMP_STORE=3`, `THREADSAFE=1`, `OMIT_LOAD_EXTENSION` |

The commit is the authoritative source identity. GitHub's generated tarball is convenient,
not immutable by contract: if its hash ever stops matching, the build fails closed and the
operator re-verifies against the commit before touching the pin.

Artifact hashes are per platform, because a shared library is not portable between hosts.
`artifacts["linux/x86_64"]` is recorded from this run. `artifacts["macos/aarch64"]` is now
recorded in the same pin (signed CommonCrypto artifact; [BRA-48 harness](../../acceptance/sp03-macos-signed-harness.md)).
The probe resolves the entry from `std::env::consts::OS` and `ARCH`; a host that does not
match a recorded artifact cannot open a store.

## Pinning the crypto provider

A hash of the SQLCipher library says nothing about the crypto library the loader binds to
it. With a dynamic `libcrypto.so.3`, the recorded artifact could pass the gate while a
different OpenSSL build did the actual encryption. Both halves of that hole are closed.

**The provider is inside the artifact.** On Linux the build links `-l:libcrypto.a`, so
`ldd` reports only `libm`, `libz` and `libc`, and the artifact SHA-256 covers the crypto
code. Rebuilding against a different OpenSSL changes the hash and fails the pin. macOS
cannot do this: CommonCrypto is a system framework in the dyld shared cache, so there the
provider's identity is the OS build and Apple's signing, not our hash. That is a stated
boundary, not a claim. The macOS artifact is now recorded; eligibility also pins the kernel OS build.

**Eligibility checks the provider at runtime.** `inspect` keys an in-memory database, which
is what creates the codec context, then reads `PRAGMA cipher_provider` and
`PRAGMA cipher_provider_version` and requires both to equal the values in the platform's
artifact entry. The check is load-bearing: with the pin temporarily claiming
`OpenSSL 3.0.14 4 Jun 2024` against the same library, `build_pinned` and
`storage_test_eligible` both go false and `sqlcipher-exercise` reserves no directory. That
control is the last line of the evidence file.

## Build and linkage on this host

> **Historical (pre-BRA-169):** `scripts/build-sqlcipher.sh` no longer exists (`git show c252deb4:scripts/build-sqlcipher.sh`).

`sh scripts/build-sqlcipher.sh` verifies the tarball hash, then configures
`--with-tempstore=always --fts5 --disable-load-extension --disable-static --disable-tcl`
with `-DSQLITE_HAS_CODEC`, the two `SQLITE_EXTRA_*` hooks SQLCipher requires, and the
platform crypto provider: `SQLCIPHER_CRYPTO_OPENSSL` with `-l:libcrypto.a` on Linux,
`SQLCIPHER_CRYPTO_CC` with the Security framework on macOS.

Observed here: Ubuntu clang 18.1.3, glibc 2.39, OpenSSL 3.0.13 statically linked, leaving
only `libm.so.6`, `libz.so.1` and `libc.so.6` dynamic. Artifact SHA-256
`329fa7b030256d8ebee01ac5ad38211979d8a161ec8ebdaafbc09689f6de7a53`. Repeated builds produce
the identical hash, so the recipe is reproducible for this toolchain. A different compiler
or OpenSSL will produce a different hash and must record its own artifact entry after
review.

## Evidence

> **Historical (pre-BRA-169):** the commands in this table take a `<library>` argument that the current CLI no longer accepts. `sqlcipher-inspect` is gone, and today `sqlcipher-exercise` takes only `/absolute/new/dir`.

Content-free JSON lines are in [`evidence/sqlcipher-linux.jsonl`](evidence/sqlcipher-linux.jsonl).

| Check | Command | Result |
|---|---|---|
| Build pin gate | `cargo run --locked -- sqlcipher-inspect <library>` | Exit 0, `build_pinned: true`, `missing_compile_options: []`, `crypto_provider: openssl`, `storage_test_eligible: true` |
| Provider mismatch control | same, with the pin temporarily claiming OpenSSL 3.0.14 | Exit 2, `build_pinned: false`, `storage_test_eligible: false`; `sqlcipher-exercise` reserves no directory |
| Correct-key round trip | `cargo run --locked -- sqlcipher-exercise <library> /absolute/new/dir` | Exit 0, `SYNTHETIC_STORAGE_PASS`; canary read back, FTS5 `MATCH` hit, WAL enabled, reopen after close |
| Wrong key | same run | `SQLITE_NOTADB`, database file hash unchanged |
| Missing key | same run | `SQLITE_NOTADB`; no query succeeds without keying |
| No plaintext on disk | same run | Encrypted file has no `SQLite format 3\0` header and no canary in `.db`, `-wal`, `-shm` or `-journal` |
| Reject plaintext backend | `cargo run --locked -- sqlcipher-inspect /usr/lib/x86_64-linux-gnu/libsqlite3.so.0` | Exit 2, `BLOCKED`; system SQLite 3.45.1 lacks `HAS_CODEC`, `TEMP_STORE=3`, `OMIT_LOAD_EXTENSION`; no directory or file created |
| Reject missing library | `cargo run --locked -- sqlcipher-inspect /fatfish/nonexistent/library.so` | Exit 2, `library_unavailable`, before any path is reserved |
| Repository checks | `sh scripts/check.sh`, `shasum -a 256 -c SHA256SUMS.txt` | Exit 0 on this BRA-42 Linux run (then 8 Rust tests, 31 checksums; current tree is larger) |

The plaintext oracle is discriminating, not vacuous. The same library with no key writes
`53 51 4c 69 74 65 20 66 6f 72 6d 61 74 20 33 00` ("SQLite format 3\0") and stores the
canary in clear; keyed, the first 16 bytes are the random salt and the canary does not
appear. The header differs between runs because the salt is per database.

The key for `sqlcipher-exercise` is 32 bytes from `/dev/urandom`, held only in memory for
the process and reported as `key_source: ephemeral_process_only_no_key_store`. It exercises
the cipher, not the key lifecycle.

## Still blocked

None of these can be closed on a Linux Cloud Agent. Each needs the owner's signed macOS
build.

| Blocked item | Owner action |
|---|---|
| CommonCrypto provider behavior | The provider is unverified beyond the BRA-48 signed-harness smoke: KDF cost, FIPS posture and error codes may differ, and CommonCrypto cannot be pulled inside the artifact hash the way OpenSSL is on Linux. |
| Keychain key lifecycle | Signed create/read/delete and journal round trip landed ([BRA-48 harness](../../acceptance/sp03-macos-signed-harness.md)). Independently signed second-app isolation and physical lock/sleep/logout/reboot stay BRA-60 Holding. |
| Lock, logout and restart | Hold a keyed database across keyboard, menu, idle and switch-user lock, sleep/wake, logout and restart. Record OSStatus with an external transition timestamp. |
| Signing identity | Linux, including this BRA-42 run, cannot sign or run the macOS app, so signed-app claims are untested there. On the Mac, the [BRA-48 harness](../../acceptance/sp03-macos-signed-harness.md) used a development certificate (TeamIdentifier `3UB628Z9X5`) with an Apple-issued profile; the distribution identity remains Kristian's (BRA-60). BRA-60 records a Personal Team renewal/re-sign on 4cedf7c (results attached to that executable only); renewal continuity for the current build stays BRA-60 Holding. |
| Crash and power-loss durability | `synchronous=FULL` recovery, WAL checkpoint behavior and migration rollback under fault injection. |
| Full temp-file and swap scan | `TEMP_STORE=3` is verified as a compile option, not as an absence of OS-level spill. |

Do not promote SP-03 to passed on the strength of this document. The storage release gate
stays blocked until BRA-60 physical and isolation evidence exists. The macOS artifact and
signed Keychain/journal harness are recorded.
