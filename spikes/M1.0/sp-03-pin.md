# SP-03 pin and Linux encryption evidence — BRA-42

Resolves the SQLCipher source/build half of SP-03. The Keychain, signing and physical-lock
half is unchanged and still blocked; see [Still blocked](#still-blocked).

The M1.0 candidate, SQLCipher Community 4.19.0, is still current: it is the newest tag on
`sqlcipher/sqlcipher` as of this run, published 2026-09-08. No change of candidate is
needed.

## What is pinned

[`native/sqlcipher-build.json`](../../native/sqlcipher-build.json) is the acceptance pin;
[`scripts/build-sqlcipher.sh`](../../scripts/build-sqlcipher.sh) is the build recipe. The
split keeps one source of truth for each: the script decides how to build, the pin decides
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
`artifacts["linux/x86_64"]` is recorded from this run. `artifacts["macos/aarch64"]` is still
`null`, so the gate stays closed on the release platform. The probe resolves the entry from
`std::env::consts::OS` and `ARCH`; a host with no recorded artifact cannot open a store.

## Build and linkage on this host

`sh scripts/build-sqlcipher.sh` verifies the tarball hash, then configures
`--with-tempstore=always --fts5 --disable-load-extension --disable-static --disable-tcl`
with `-DSQLITE_HAS_CODEC`, the two `SQLITE_EXTRA_*` hooks SQLCipher requires, and the
platform crypto provider: `SQLCIPHER_CRYPTO_OPENSSL` with `-lcrypto` on Linux,
`SQLCIPHER_CRYPTO_CC` with the Security framework on macOS.

Observed here: Ubuntu clang 18.1.3, glibc 2.39, OpenSSL 3.0.13, linking `libm.so.6`,
`libz.so.1`, `libcrypto.so.3`, `libc.so.6`. Artifact SHA-256
`d923f8c042e15ec4336bf516a8abdc235f9fe71a07e5ddb1e861d8f4600c1f4f`. Two builds from
different directories produced the identical hash, so the recipe is reproducible for this
toolchain. A different compiler or OpenSSL will produce a different hash and must record
its own artifact entry after review.

## Evidence

Content-free JSON lines are in [`evidence/sqlcipher-linux.jsonl`](evidence/sqlcipher-linux.jsonl).

| Check | Command | Result |
|---|---|---|
| Build pin gate | `cargo run --locked -- sqlcipher-inspect target/sqlcipher/sqlcipher-4.19.0/libsqlite3.so` | Exit 0, `build_pinned: true`, `missing_compile_options: []`, `storage_test_eligible: true` |
| Correct-key round trip | `cargo run --locked -- sqlcipher-exercise <library> /absolute/new/dir` | Exit 0, `SYNTHETIC_STORAGE_PASS`; canary read back, FTS5 `MATCH` hit, WAL enabled, reopen after close |
| Wrong key | same run | `SQLITE_NOTADB`, database file hash unchanged |
| Missing key | same run | `SQLITE_NOTADB`; no query succeeds without keying |
| No plaintext on disk | same run | Encrypted file has no `SQLite format 3\0` header and no canary in `.db`, `-wal`, `-shm` or `-journal` |
| Reject plaintext backend | `cargo run --locked -- sqlcipher-inspect /usr/lib/x86_64-linux-gnu/libsqlite3.so.0` | Exit 2, `BLOCKED`; system SQLite 3.45.1 lacks `HAS_CODEC`, `TEMP_STORE=3`, `OMIT_LOAD_EXTENSION`; no directory or file created |
| Reject missing library | `cargo run --locked -- sqlcipher-inspect /fatfish/nonexistent/library.so` | Exit 2, `library_unavailable`, before any path is reserved |
| Repository checks | `sh scripts/check.sh`, `shasum -a 256 -c SHA256SUMS.txt` | Exit 0; 8 Rust tests, 31 checksums |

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
| macOS artifact entry | Build the same pinned source with `SQLCIPHER_CRYPTO_CC`, review it, record `artifacts["macos/aarch64"]`. Until then macOS stays `BLOCKED`. |
| CommonCrypto provider behavior | The provider is unverified: only OpenSSL 3.0.13 has been exercised. KDF cost, FIPS posture and error codes may differ. |
| Keychain key lifecycle | Create, read, update and delete under a certificate-backed identity; confirm the access group and entitlements; confirm another signed app cannot read the item. Only a scoped read returning `-25291` exists today. |
| Lock, logout and restart | Hold a keyed database across keyboard, menu, idle and switch-user lock, sleep/wake, logout and restart. Record OSStatus with an external transition timestamp. |
| Signing identity | `security find-identity -v -p codesigning` still reports zero valid identities, so every signed-app claim is untested. |
| Crash and power-loss durability | `synchronous=FULL` recovery, WAL checkpoint behavior and migration rollback under fault injection. |
| Full temp-file and swap scan | `TEMP_STORE=3` is verified as a compile option, not as an absence of OS-level spill. |

Do not promote SP-03 to passed on the strength of this document. The storage release gate
stays blocked until the macOS artifact and Keychain evidence exist.
