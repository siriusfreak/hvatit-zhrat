#!/usr/bin/env python3
"""Checks the store texts of docs/app/store against the length limits of App Store Connect and Play Console.

A field is a fenced ```text block directly under a marker line:

    <!-- field: appstore.subtitle max=30 -->
    ```text
    Дневник еды по фото с ИИ
    ```

Flags after max=N: `keywords` (comma-separated App Store keywords: no empty, repeated or space-padded items),
`single-line`. The files in whatsnew/ are Google Play release notes (500 characters each).

    python3 docs/app/store/check.py        # exit 1 on any problem
"""

from __future__ import annotations

import pathlib
import re
import sys
import unicodedata

# Markers start a line; a marker quoted inside a sentence (README.md) is not a field.
FIELD = re.compile(
    r"^<!--\s*field:\s*(?P<name>[\w.\-]+)\s+max=(?P<max>\d+)(?P<flags>[^>]*?)\s*-->[ \t]*\n"
    r"```text\n(?P<body>.*?)\n```",
    re.S | re.M,
)
MARKER = re.compile(r"^<!--\s*field:", re.M)
PLAY_RELEASE_NOTES_MAX = 500


def length(text: str) -> int:
    # Both stores count characters, not bytes.
    return len(unicodedata.normalize("NFC", text))


def check_text(where: str, name: str, body: str, limit: int, flags: set[str]) -> list[str]:
    problems = []
    n = length(body)
    if n == 0:
        problems.append(f"{where}: {name} is empty")
    if n > limit:
        problems.append(f"{where}: {name} has {n} characters, the limit is {limit}")
    if body != body.strip():
        problems.append(f"{where}: {name} starts or ends with whitespace")
    if any(line != line.rstrip() for line in body.splitlines()):
        problems.append(f"{where}: {name} has trailing spaces")
    if "single-line" in flags and "\n" in body:
        problems.append(f"{where}: {name} must be one line")
    if "keywords" in flags:
        items = body.split(",")
        if any(not item for item in items):
            problems.append(f"{where}: {name} has an empty keyword")
        if any(item != item.strip() for item in items):
            problems.append(f"{where}: {name}: no spaces around commas (they count against the limit)")
        lowered = [item.strip().lower() for item in items]
        repeated = sorted({k for k in lowered if lowered.count(k) > 1})
        if repeated:
            problems.append(f"{where}: {name} repeats {', '.join(repeated)}")
    return problems


def main() -> int:
    root = pathlib.Path(__file__).resolve().parent
    problems: list[str] = []
    fields = 0
    for path in sorted(root.glob("*.md")):
        text = path.read_text(encoding="utf-8")
        found = list(FIELD.finditer(text))
        if len(found) != len(MARKER.findall(text)):
            problems.append(f"{path.name}: a field marker is not followed by a ```text block")
        names = [m["name"] for m in found]
        for dup in sorted({n for n in names if names.count(n) > 1}):
            problems.append(f"{path.name}: field {dup} appears twice")
        for m in found:
            fields += 1
            line = text.count("\n", 0, m.start()) + 1
            flags = set(m["flags"].split())
            problems += check_text(f"{path.name}:{line}", m["name"], m["body"], int(m["max"]), flags)
    for path in sorted((root / "whatsnew").glob("whatsnew-*")):
        fields += 1
        body = path.read_text(encoding="utf-8").rstrip("\n")
        problems += check_text(f"whatsnew/{path.name}", "release notes", body, PLAY_RELEASE_NOTES_MAX, set())
    if fields == 0:
        problems.append("no store fields found")
    for p in problems:
        print(p, file=sys.stderr)
    print(f"{fields} fields checked, {len(problems)} problem(s)")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
