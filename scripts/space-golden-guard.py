#!/usr/bin/env python3
"""Fail when a ui/space golden copy or an inlined context golden drifts from tests/fixtures."""

from __future__ import annotations

import hashlib
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SPACE = ROOT / "ui/space"
CANON = ROOT / "tests/fixtures"
STRINGS = re.compile(r'"((?:\\.|[^"\\])*)"|`([^`$\\]*(?:\\.[^`$\\]*)*)`')


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def unescape(raw: str) -> str:
    return raw.replace(r"\\", "\\").replace(r"\"", '"').replace(r"\n", "\n").replace(r"\'", "'")


def literals(text: str) -> list[str]:
    return [unescape(a if a else b) for a, b in STRINGS.findall(text)]


def canon_paths() -> list[Path]:
    return [p for p in CANON.rglob("*") if p.is_file() and p.name != "SHA256SUMS"]


def copy_errors() -> tuple[list[str], int]:
    by_name: dict[str, list[Path]] = {}
    by_hash: dict[str, Path] = {}
    for path in canon_paths():
        by_name.setdefault(path.name, []).append(path)
        by_hash.setdefault(digest(path), path)
    errors, copies = [], 0
    for path in sorted((SPACE / "fixtures").iterdir()):
        if not path.is_file() or path.name == "SHA256SUMS":
            continue
        copies += 1
        twins = by_name.get(path.name, [])
        if twins:
            if not any(twin.read_bytes() == path.read_bytes() for twin in twins):
                errors.append(f"{path.relative_to(ROOT)} differs from {twins[0].relative_to(ROOT)}")
            continue
        if digest(path) not in by_hash:
            errors.append(f"{path.relative_to(ROOT)} has no tests/fixtures twin by name or sha256")
    return errors, copies


def inline_errors(pages: list[tuple[str, str]] | None = None) -> list[str]:
    """A page that quotes 3+ lines of a context golden must quote them in golden order."""
    if pages is None:
        pages = [(str(p.relative_to(ROOT)), p.read_text()) for p in [*SPACE.glob("*.html"), *SPACE.glob("*.js")]]
    errors = []
    for name, text in pages:
        if "from this device" in text:
            errors.append(f"{name} says from this device")
        quoted = literals(text)
        for golden in sorted(CANON.rglob("context-*.md")):
            lines = golden.read_text().splitlines()
            body = [line for line in lines if line.startswith("- [") or line.startswith("(+")]
            if len(body) < 3:
                continue
            known = set(lines)
            hits = [line for line in quoted if line in known]
            if len([line for line in hits if line in body or line == lines[0]]) < 3:
                continue
            expected = [line for line in lines if line in set(hits)]
            if hits != expected:
                errors.append(f"{name} inlines {golden.name} out of golden order")
    return errors


def self_test() -> None:
    swapped = (CANON / "bra188/context-fix-800.md").read_text().splitlines()
    bullets = [i for i, line in enumerate(swapped) if line.startswith("- [")]
    swapped[bullets[0]], swapped[bullets[1]] = swapped[bullets[1]], swapped[bullets[0]]
    stale = "\n".join(f'"{line}"' for line in swapped)
    if not inline_errors([("stale.html", stale)]):
        sys.exit("space-golden-guard: self-test did not catch a swapped golden")
    if inline_errors([("ok.html", "<p>no golden</p>")]):
        sys.exit("space-golden-guard: self-test flagged a page with no golden")


def main() -> int:
    self_test()
    errors, copies = copy_errors()
    errors += inline_errors()
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print(f"space-golden-guard: {copies} fixture copies match tests/fixtures")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
