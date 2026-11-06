# Reproducible release (BRA-203)

Two clean release builds of the same commit should produce the same `sha256` for the shipped binaries, or the differences should be listed here with causes.

## What ships

`scripts/package.sh` builds into `dist/`:

- `fatfish` (every target)
- `fatfish-walker` on Linux
- `fatfish.app` on macOS (not covered by the Linux repro script)

## Command

From a clean checkout of the commit you are releasing:

```sh
sh scripts/repro-release.sh
```

Optional: `REPRO_WORKDIR=/path/to/empty-dir sh scripts/repro-release.sh`.
The default is a `mktemp` directory the script owns and removes on exit. If
`REPRO_WORKDIR` is set, it must not exist yet or must be an empty directory:
a non-empty path is refused (exit 2) and never deleted.

The script clones the current commit into two different paths under the workdir, builds each with its own wall-clock time, and compares `sha256` of `fatfish` and (on Linux) `fatfish-walker`. Exit 0 on a match, exit 1 listing which files differ. It is a manual / release step: a cold pair of builds is several minutes, so it is not part of `scripts/check.sh`.

`scripts/package.sh` sources the same flags helper so a normal package build matches what the repro script checks.

## Flags

`scripts/repro-release-flags.sh` (sourced, not run) sets:

| Variable | Value |
|---|---|
| `SOURCE_DATE_EPOCH` | `git log -1 --pretty=%ct` (HEAD committer time, UTC seconds), unless already set |
| `RUSTFLAGS` | `--remap-path-prefix=<checkout>=/fatfish`, `<CARGO_HOME>=/cargo-home`, `<CARGO_TARGET_DIR>=/target` (appended to any existing `RUSTFLAGS`) |

Why each one:

- **SOURCE_DATE_EPOCH** — OpenSSL's `mkbuildinf.pl` writes `built on: <date> UTC` into `libcrypto`. Without the epoch, two builds a minute apart embed different dates and the `fatfish` hash moves. gcc/clang also honour it for `__DATE__` / `__TIME__`.
- **remap-path-prefix** — Rust panic paths otherwise record the absolute checkout and registry paths (`/tmp/repro-a/src/engine/lens.rs`, `~/.cargo/registry/...`). Remapping to stable prefixes makes two trees compare equal.
- **No checkout-specific `CFLAGS`** — OpenSSL records the full compiler command line in libcrypto (`compiler: cc ...`). A `-ffile-prefix-map=/tmp/.../tree-a=...` vs `tree-b` would itself become a hash diff. Leave `CFLAGS` alone.
- **Fixed `CARGO_TARGET_DIR` inside the repro script** — OpenSSL's Configure `--prefix` embeds `ENGINESDIR` and `MODULESDIR` as absolute paths under the target dir. `RUSTFLAGS` remaps do not rewrite those C string constants. The repro script therefore builds A and B sequentially into one absolute target dir (wiped between runs). A package build that uses a different absolute `CARGO_TARGET_DIR` will embed that path and will not match a build from another path, even with the same flags.

`version --json` does not print a build timestamp. It prints `git_sha` (from `build.rs` → `FATFISH_GIT_SHA`), `sqlite_source_id` (baked into the vendored SQLCipher amalgamation, not the build clock), and cipher / self-check fields. Those stay as they are.

## Proof on Linux (x86_64)

Recorded on the FAT-8 BRA-203 lane by running `sh scripts/repro-release.sh` against commit `1bc6347` (with the flags helper, no checkout-specific `CFLAGS`):

```
repro-release: commit 1bc634720924cc3ae0f48530237c865f061bb6ae
repro-release: build a at 2026-11-06T01:12:45Z SOURCE_DATE_EPOCH=1793926432
repro-release: build b at 2026-11-06T01:14:35Z SOURCE_DATE_EPOCH=1793926432
repro-release: hashes
  fatfish a=1e2ddfe88ab645a355e9da4b8dd95d8d2bfcc5f1e47ac00f65bb1ca9df22e4d2
  fatfish b=1e2ddfe88ab645a355e9da4b8dd95d8d2bfcc5f1e47ac00f65bb1ca9df22e4d2
  fatfish: match
  fatfish-walker a=04d09f8c1fbf12b91d4d4548f8c001a9fece197e1b0a5386fcbf5ac9bf2a97d9
  fatfish-walker b=04d09f8c1fbf12b91d4d4548f8c001a9fece197e1b0a5386fcbf5ac9bf2a97d9
  fatfish-walker: match
repro-release: elapsed 217s
repro-release: ok
```

Without the flags, the same two checkouts at different times differed: OpenSSL `built on:` timestamps, `ENGINESDIR` / `MODULESDIR` under each target dir, and Rust paths such as `/tmp/repro-a/src/engine/lens.rs`. `fatfish-walker` already matched without flags (no OpenSSL / SQLCipher). An earlier attempt that put `-ffile-prefix-map=<checkout>=/fatfish` into `CFLAGS` made OpenSSL's embedded `compiler:` string differ by `tree-a` vs `tree-b` (23 bytes) and broke the match.

Re-run `sh scripts/repro-release.sh` on the commit you care about; the hashes above are an example from one machine, not a lock.

Rough runtime on a warm cargo registry: about 3–4 minutes for the pair (each release build around 1.5–2 minutes including vendored OpenSSL + SQLCipher). A cold registry is longer. Do not add this to `check.sh`.

## Remaining differences

| Difference | Cause | Status |
|---|---|---|
| `ENGINESDIR` / `MODULESDIR` absolute paths | openssl-src Configure `--prefix=$OUT_DIR/...`; not affected by `RUSTFLAGS` remaps | Accepted: repro script and a given package build pin one absolute `CARGO_TARGET_DIR`. Two package builds with different absolute target paths will not match. fatfish only uses OpenSSL for SQLCipher crypto (no engine/module load at runtime). |
| macOS `fatfish` / `fatfish.app` | No Mac runner on this lane | Not checked. The script exits 2 on Darwin rather than claiming a match. Run the same script on an arm64 Mac to extend the proof. |
| GNU build-id | Hash of linked content; matches when the rest matches | No separate action. |
| Toolchain / distro drift | Different `rustc`, `cc`, or libc across machines | Out of scope for same-machine repro. Record `rustc -vV` and `cc --version` next to a release hash if you compare across hosts. |

## Out of scope

- Reproducible tarball metadata (`tar` mtimes inside `dist/*.tar.gz`) — compare the binaries, not the archive, until someone pins tar `--mtime`.
- Bit-identical builds across different OS images or rustc versions.
