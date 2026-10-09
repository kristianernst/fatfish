# SQLCipher 4.19.0 amalgamation

Hand-maintained. `sh scripts/vendor-sqlcipher.sh` regenerates `sqlite3.c` and `LICENSE.md` only; `--check` compares those two files with the pinned tarball and does not read or write this file.

- Source tarball: https://github.com/sqlcipher/sqlcipher/archive/refs/tags/v4.19.0.tar.gz
- Tarball sha256: `7075f96cbabe45b4ecfc2e6b1745a625f856f695b0827a5506ce9ed85b906aa0`
- Commit: `c4b275a47932888216bade83aff2bbc73df0ff85` (tag `v4.19.0`)
- Command: `./configure --disable-tcl && make sqlite3.c`
- `sqlite3.c` sha256: `8640c653acadf665cce6331646f60b5b74a4690746f2c4a2d8f688a0570a0c0c`
- SQLITE_SOURCE_ID: `2026-07-24 19:02:57 bf7c7f30031888f4e796e429ab3978879485813aaca6f641c7b33e4e0945alt1`
- `LICENSE.md`: copied unchanged from the tarball (SQLCipher Community, BSD-style).

The pins above come from `native/sqlcipher-build.json`. `build.rs` refuses to compile a `sqlite3.c` with any other sha256.
