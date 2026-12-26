#!/usr/bin/env python3
"""Builds the documentation as a folder that a browser or a web server can open.

    python3 scripts/build-docs.py [folder]        # otherwise target/site

`index.html` is the first page, the guides are pages beside it, and `api/` has
every type and function, with a search field.
"""
import html
import os
import re
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SITE = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else ROOT / "target/site"
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]

GUIDES = [
    ("Begin", [
        ("getting-started.md", "Getting started", "The first application, in ten minutes."),
        ("guide.md", "The guide", "Every feature with a short example."),
        ("guides/README.md", "From other frameworks", "The same application in Spring Boot, ASP.NET Core, Laravel, Symfony and Scafra."),
        ("catalogue.md", "Catalogue", "What `scafra add` can add."),
        ("generated-code.md", "Generated code", "What `scafra new` writes, and how to see what the attributes write."),
    ]),
    ("Look up", [
        ("configuration-reference.md", "Settings", "Every key, its default and its limits."),
        ("configuration.md", "Where settings come from", "Files, profiles and the environment."),
        ("security.md", "Security", "Logins, tokens, roles and what is safe by itself."),
        ("error-codes.md", "Error codes", "What `SCF0101` and the others mean, and how to fix them."),
        ("http-errors.md", "Errors in answers", "What a client gets when something fails."),
    ]),
    ("Operate and move", [
        ("upgrading.md", "From 0.1 to 2.0", "Step by step, with `scafra upgrade`."),
        ("api-stability.md", "What stays the same", "Versions, features and platforms."),
        ("performance.md", "Performance", "What was measured, and how."),
        ("threat-model.md", "Threat model", "What an attacker could try, and what stops it."),
        ("security-review.md", "Our own review", "What was read before 2.0, and what was wrong."),
    ]),
]
# The order in which somebody new needs them.
FIRST = ["scafra", "scafra-web", "scafra-data", "scafra-security", "scafra-session", "scafra-views"]
STYLE = """.doc-anchor,.tooltip{display:none}
.rust .attr,.rust .kw{color:#a63a12}.rust .string,.rust .number{color:#1f6f43}.rust .comment,.rust .doccomment{color:var(--soft)}

:root{--ink:#1d2330;--soft:#5a6375;--line:#dfe3ea;--paper:#fff;--side:#f6f7f9;--code:#f3f5f8;--link:#a63a12}
@media(prefers-color-scheme:dark){:root{--ink:#e4e7ee;--soft:#a2abbd;--line:#333a48;--paper:#171b23;--side:#1d222c;--code:#222834;--link:#ff9a6b}}
*{box-sizing:border-box}body{margin:0;color:var(--ink);background:var(--paper);font:16px/1.6 system-ui,sans-serif}
a{color:var(--link)}header{border-bottom:1px solid var(--line);background:var(--side)}
header div,main{max-width:62rem;margin:auto;padding:1rem 1.25rem}header a{margin-right:1.25rem;text-decoration:none}
header a:first-child{font-weight:700;color:var(--ink)}h1{font-size:2rem;line-height:1.2}h2{margin-top:2.5rem}
h1,h2,h3{text-wrap:balance}pre{background:var(--code);padding:1rem;overflow-x:auto;border-radius:6px;font-size:.875rem;line-height:1.5}
code{font-family:ui-monospace,Menlo,Consolas,monospace;font-size:.9em}:not(pre)>code{background:var(--code);padding:.1em .3em;border-radius:3px}
.wide{overflow-x:auto}table{border-collapse:collapse;width:100%}th,td{text-align:left;vertical-align:top;padding:.5rem .75rem;border-bottom:1px solid var(--line)}
dl{display:grid;grid-template-columns:minmax(11rem,auto) 1fr;gap:.5rem 1.5rem}dt{font-weight:600}dd{margin:0;color:var(--soft)}
form{display:flex;gap:.5rem;margin:1.5rem 0}input{flex:1;font:inherit;padding:.6rem .8rem;color:inherit;background:var(--paper);border:1px solid var(--soft);border-radius:6px}
button{font:inherit;padding:.6rem 1.2rem;border:0;border-radius:6px;background:#a63a12;color:#fff;cursor:pointer}
nav ul{columns:16rem;padding-left:1.25rem}@media(max-width:40rem){dl{grid-template-columns:1fr;gap:.1rem}dd{margin-bottom:.8rem}}
"""


def page(title, body, up=""):
    return f"""<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>{html.escape(title)}</title><link rel="stylesheet" href="{up}style.css"></head>
<body><header><div><a href="{up}index.html">Scafra {VERSION}</a><a href="{up}guide.html">Guide</a><a href="{up}configuration-reference.html">Settings</a><a href="{up}api/scafra/index.html">Reference</a></div></header>
<main>{body}</main></body></html>
"""


def crates():
    found = {}
    for manifest in (ROOT / "crates").glob("*/Cargo.toml"):
        package = tomllib.loads(manifest.read_text())["package"]
        if (manifest.parent / "src/lib.rs").exists():
            found[package["name"]] = package["description"]
    first = [name for name in FIRST if name in found]
    return [(name, found[name]) for name in first + sorted(set(found) - set(first))]


def inline(text):
    return re.sub(r"`(.+?)`", r"<code>\1</code>", html.escape(text))


def anchor(text):
    text = re.sub(r"<.*?>", "", html.unescape(text)).strip().lower()
    return re.sub(r"[^\w\- ]", "", text).replace(" ", "-")


def link(target, source, pages):
    """Links between files become links between pages, or to the repository."""
    if re.match(r"(\w+:|#|/)", target):
        return target
    path, _, part = target.partition("#")
    file = (source.parent / path).resolve()
    if file in pages:
        up = "../" * (len(source.relative_to(ROOT / "docs").parts) - 1)
        return up + pages[file] + ("#" + part if part else "")
    if not file.exists():
        print(f"warning: {source.relative_to(ROOT)} points at {target}, which is not there")
    inside = file.relative_to(ROOT) if file.is_relative_to(ROOT) else path
    return f"https://github.com/Scafra/Scafra/blob/main/{inside}"


def main():
    names = crates()
    selected = [part for name, _ in names for part in ("-p", name)]
    # Crates that were documented earlier would stay in the search and the list.
    shutil.rmtree(TARGET / "doc", ignore_errors=True)
    subprocess.run(["cargo", "doc", "--no-deps", "--all-features", "--lib", *selected], cwd=ROOT, check=True)
    if SITE.exists():
        if not (SITE / "style.css").exists() and any(SITE.iterdir()):
            sys.exit(f"{SITE} has other files; choose an empty folder")
        shutil.rmtree(SITE)
    shutil.copytree(TARGET / "doc", SITE / "api")
    (SITE / "style.css").write_text(STYLE)
    shutil.copy(ROOT / "docs/llms.txt", SITE / "llms.txt")

    files = [ROOT / "docs" / name for _, group in GUIDES for name, _, _ in group]
    # The others are notes for those who work on Scafra.
    files += [file for folder in ("", "guides") for file in sorted((ROOT / "docs" / folder).glob("*.md"))
              if file not in files]
    files = [file for file in files if file.exists()]
    pages = {}
    for file in files:
        inside = file.relative_to(ROOT / "docs")
        pages[file] = str(inside.with_name("index.html" if inside.name == "README.md" and len(inside.parts) > 1 else
                                           "all.html" if inside.name == "README.md" else inside.stem + ".html"))
    for file, name in pages.items():
        text = file.read_text()
        title = next((line[2:] for line in text.splitlines() if line.startswith("# ")), file.stem)
        body = f"<h1>{inline(title)}</h1>" + markdown(re.sub(r"\A\s*# .*\n", "", text))
        body = re.sub(r"<(h[1-4])>(.*?)</\1>", lambda m: f'<{m[1]} id="{anchor(m[2])}">{m[2]}</{m[1]}>', body)
        body = re.sub(r'(?<=href=")[^"]+', lambda m: link(html.unescape(m[0]), file, pages), body)
        body = body.replace("<table>", '<div class="wide"><table>').replace("</table>", "</table></div>")
        output = SITE / name
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(page(f"{title} - Scafra", body, "../" * name.count("/")))

    body = [f"<h1>Scafra {VERSION}</h1>",
            "<p>A framework for web applications and services in Rust. What can be checked is checked when the program is built.</p>",
            '<form action="api/scafra/index.html"><input name="search" type="search" aria-label="Search the reference" '
            'placeholder="Search types, functions and attributes"><button>Search</button></form>']
    for heading, group in GUIDES:
        body.append(f"<h2>{heading}</h2><dl>")
        body += [f'<dt><a href="{pages[ROOT / "docs" / name]}">{title}</a></dt><dd>{inline(text)}</dd>'
                 for name, title, text in group if ROOT / "docs" / name in pages]
        body.append("</dl>")
    body.append("<h2>Reference</h2><p>Every type, function and attribute, by crate. Start with <code>scafra</code>.</p><dl>")
    body += [f'<dt><a href="api/{name.replace("-", "_")}/index.html">{name}</a></dt><dd>{inline(text)}</dd>' for name, text in names]
    body.append('</dl><p><a href="all.html">All other documents</a></p>')
    (SITE / "index.html").write_text(page("Scafra", "\n".join(body)))
    print(f"{len(names)} crates and {len(pages)} documents: {SITE / 'index.html'}")


def markdown(text):
    """rustdoc reads the same Markdown as in the comments of the code."""
    with_title = text if text.startswith("% ") else "% page\n" + text
    folder = TARGET / "markdown"
    folder.mkdir(parents=True, exist_ok=True)
    source = folder / "page.md"
    # Without this every block without a language is read as Rust.
    source.write_text(re.sub(r"^```$(?=\n(?:(?!^```).*\n)*?^```$)", "```text", with_title, flags=re.M))
    subprocess.run(["rustdoc", "--markdown-no-toc", str(source), "-o", str(folder)], check=True, capture_output=True)
    made = (folder / "page.html").read_text()
    return re.search(r'<h1 class="title">.*?</h1>(.*?)<script|<h1 class="title">.*?</h1>(.*)</body>', made, re.S)[0] \
        .replace('<h1 class="title">page</h1>', "").removesuffix("<script").removesuffix("</body>")


main()
