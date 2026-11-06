# Keychain-era synthetic layout

`agents/` is present; `agents.key` is absent.

This is **not** a dump of a real Keychain item. The SP-03 harness that used
Keychain is retired (FAT-1 / `ryan/fat-1-keyfile`); no released build keyed a
journal via Keychain. Tests that plant this layout expect a clear refuse
(`key_missing`), not a migrate-in-place. Exact TTY wording is pinned against
the Ryan branch head when that test is un-ignored; JSON `code` is stable on main.
