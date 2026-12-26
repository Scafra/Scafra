#!/usr/bin/env python3
"""Counts the lines of the application of the guides, in five frameworks.

Written by hand, without empty lines, comments and what each framework makes.
"""
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent / "examples/library"
KINDS = {".rs", ".java", ".cs", ".php", ".sql", ".yaml", ".json"}
SKIPPED = {"target", "bin", "obj", "compare"}


def count(folder):
    code = tests = files = 0
    for path in sorted(folder.rglob("*")):
        inside = path.relative_to(folder)
        if path.suffix not in KINDS or SKIPPED & set(inside.parts):
            continue
        files += 1
        lines = 0
        for line in path.read_text().splitlines():
            line = line.strip()
            comment = line.startswith(("//", "/*", "*", "--")) or (
                line.startswith("#") and not line.startswith("#[")
            )
            lines += bool(line) and not comment
        if "test" in str(inside).lower():
            tests += lines
        else:
            code += lines
    return code, tests, files


print(f"{'':14}{'code':>6}{'tests':>7}{'files':>7}")
for name, folder in [("Scafra", ROOT)] + [
    (path.name, path) for path in sorted((ROOT / "compare").iterdir())
]:
    code, tests, files = count(folder)
    print(f"{name:14}{code:6}{tests:7}{files:7}")
