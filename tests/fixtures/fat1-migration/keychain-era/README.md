# Keychain-era synthetic layout

`agents/` is present; `agents.key` is absent.

This is **not** a dump of a real Keychain item. The SP-03 harness that used
Keychain is retired (FAT-1, #270); no released build keyed a
journal via Keychain. Tests that plant this layout expect a clear refuse
(`key_missing`, stderr `Journal found but no key`), not a migrate-in-place.
