#!/usr/bin/env python3
"""Fail when a ui/space golden copy or an inlined context golden drifts from tests/fixtures, or a
page writes a CLI line itself instead of loading it from the goldens in ui/space/fixtures."""

from __future__ import annotations

import hashlib
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SPACE = ROOT / "ui/space"
CANON = ROOT / "tests/fixtures"
HELP = ROOT / "src/bin/fatfish/help.rs"
# A 64-column status row: the label, padding, the state at the right edge.
STATUS_ROW = re.compile(r"^(\S.*\S) {2,}\S+$")
# UI-only labels: the app's own words that are also a CLI line, and the files that may write them.
UI_ONLY = {
    # The Sources panel: its section label over the sources that aren't set up, and their row titles.
    "Not set up": {"app-frame.js", "status.html"},
    "Agent transcripts": {"app-frame.js"},
    "Editor extension": {"app-frame.js"},
    "Browser extension": {"app-frame.js"},
}


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def unescape(raw: str) -> str:
    return raw.replace(r"\\", "\\").replace(r"\"", '"').replace(r"\n", "\n").replace(r"\'", "'")


def literals(text: str) -> list[str]:
    """The string literals in a page, in order: quoted strings, and template literals with no
    ${} (the code inside a ${} is scanned too). Comments are skipped. A quote that isn't closed on
    its line (an apostrophe in HTML text) is not a string."""
    out, i, n = [], 0, len(text)
    while i < n:
        if text.startswith("//", i) and text[i - 1:i] != ":":
            i = text.find("\n", i) % (n + 1)
        elif text.startswith("/*", i):
            i = text.find("*/", i) % (n + 1) + 2
        elif text[i] in "\"'":
            j = i + 1
            while j < n and text[j] not in (text[i], "\n"):
                j += 2 if text[j] == "\\" else 1
            if j < n and text[j] == text[i]:
                out.append(unescape(text[i + 1:j]))
            i = j + 1
        elif text[i] == "`":
            j, parts, start = i + 1, [], i + 1
            while j < n and text[j] != "`":
                if text[j] == "\\":
                    j += 2
                elif text.startswith("${", j):
                    depth, k = 1, j + 2
                    while k < n and depth:
                        depth += {"{": 1, "}": -1}.get(text[k], 0)
                        k += 1
                    parts.append(text[j + 2:k - 1])
                    j = k
                else:
                    j += 1
            if not parts:
                out.append(unescape(text[start:j]))
            for code in parts:
                out += literals(code)
            i = j + 1
        else:
            i += 1
    return out


def cli_lines() -> set[str]:
    """Every line of the text goldens and the help screens, as the CLI prints it. A status row counts
    by its label. A lone unindented word (Git, Notes, Sources) is shared with the app, so it doesn't
    count; an indented one ("  Parked") is a terminal line."""
    texts = [p.read_text() for p in canon_paths() if p.suffix in (".txt", ".md")]
    texts += [unescape(t) for t in re.findall(r'= "\\\n(.*?)(?<!\\)";', HELP.read_text(), re.S)]
    lines = set()
    for text in texts:
        for line in text.splitlines():
            row = STATUS_ROW.match(line)
            line = row[1] if row and len(line) == 64 else line
            if len(line.split()) >= 2 or line[:1] == " " and line.strip():
                lines.add(line)
    return lines


def cli_errors(pages: list[tuple[str, str]] | None = None) -> list[str]:
    """A page string that is a whole CLI line, unless it is a UI-only label in that file."""
    if pages is None:
        pages = [(p.name, p.read_text()) for p in sorted([*SPACE.glob("*.html"), *SPACE.glob("*.js")])]
    cli = cli_lines()
    return [f"ui/space/{name} writes the CLI line {line!r}; load it from ui/space/fixtures"
            for name, text in pages for line in dict.fromkeys(literals(text))
            if line in cli and name not in UI_ONLY.get(line, ())]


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
    for page in ['const S = "Stored on this machine, encrypted";', "['  Parked']", '`Not set up`', '"Usage: fatfish forget --id ID [--dry-run] [--json]"']:
        if not cli_errors([("stale.html", page)]):
            sys.exit(f"space-golden-guard: self-test did not catch {page}")
    if cli_errors([("app-frame.js", 'label("Not set up")'), ("ok.html", '"Git", "Not connected", "Parked"')]):
        sys.exit("space-golden-guard: self-test flagged a UI-only label")


def main() -> int:
    self_test()
    errors, copies = copy_errors()
    errors += inline_errors()
    errors += cli_errors()
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print(f"space-golden-guard: {copies} fixture copies match tests/fixtures")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
