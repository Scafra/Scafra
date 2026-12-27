#!/usr/bin/env python3
"""Copies code from the example applications into docs/guide.md and docs/guides.

A comment in a guide says what to copy, and the block after it is replaced:

    <!-- code: examples/library/src/loans.rs `pub async fn lend` -->

It is the item that begins with this text, with its attributes and comments. Without a
text it is the whole file, and `[name]` is what stands between the comments
`// [name]` and `// [/name]`. `--check` fails when a guide is not up to date, so
every line that a reader copies is a line that a test has run.
"""
import re
import sys
import textwrap
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
KINDS = {".rs": "rust", ".cs": "csharp", ".php": "php", ".java": "java", ".yaml": "yaml", ".ftl": "ftl", ".html": "html"}
BLOCK = re.compile(r"(<!-- code: (\S+)(?: `(.+?)`)? -->\n)```.*?\n```\n", re.S)


def region(path, name):
    lines = path.read_text().splitlines()
    mark = re.compile(rf"\s*(//|#|\{{#) \[/?{re.escape(name)}\]")
    marks = [number for number, line in enumerate(lines) if mark.match(line)]
    if len(marks) != 2:
        sys.exit(f"{path.relative_to(ROOT)} has no part `{name}`")
    return textwrap.dedent("\n".join(lines[marks[0] + 1 : marks[1]])).strip("\n")


def item(path, text):
    if text and (name := re.fullmatch(r"\[([\w-]+)\]", text)):
        return region(path, name[1])
    lines = path.read_text().splitlines()
    if text is None:
        return "\n".join(lines).strip()
    found = [number for number, line in enumerate(lines) if line.lstrip().startswith(text)]
    if not found:
        sys.exit(f"{path.relative_to(ROOT)} has no `{text}`")
    first = last = found[0]
    while first and re.match(r"\s*(#\[|@|//|/\*|\*|\[)", lines[first - 1]):
        first -= 1
    open_brackets = 0
    while True:
        line = lines[last].rstrip()
        open_brackets += sum(line.count(b) for b in "([{") - sum(line.count(b) for b in ")]}")
        if open_brackets == 0 and line.endswith((";", "}")):
            break
        last += 1
    return textwrap.dedent("\n".join(lines[first : last + 1]))


def fill(match):
    path = ROOT / match[2]
    code = item(path, match[3])
    return f"{match[1]}```{KINDS.get(Path(path.name.removesuffix(".txt")).suffix, '')}\n{code}\n```\n"


old = []
for guide in [ROOT / "docs/guide.md", *sorted((ROOT / "docs/guides").glob("*.md"))]:
    before = guide.read_text()
    after = BLOCK.sub(fill, before)
    if after != before:
        old.append(guide.name)
        if "--check" not in sys.argv:
            guide.write_text(after)
if old and "--check" in sys.argv:
    sys.exit(f"run scripts/guide-code.py: {', '.join(old)}")
print(f"guides are up to date; changed: {', '.join(old) or 'none'}")
