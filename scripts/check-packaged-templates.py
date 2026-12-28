#!/usr/bin/env python3
"""Build and test what `scafra new` and `scafra add` write, against the packages.

Python 3.11+ and Cargo are required. OUTPUT must be a new directory outside the
checkout. The script first runs arch103-package-check.py, which packages every
crate in publish order and stages the archives as a replacement for crates.io.
It then installs `scafra-cli` from that source, as `cargo install scafra-cli`
does, so the command writes `version = ...` and not `path = ...`. Each project
it creates is built, tested and checked the way its own CI checks it, with only
the packaged crates. A path dependency reads the source of a crate, so the tests
in the workspace cannot see what a package lacks.

Cargo does not rebuild a crate from such a source when only its content
changed, so after a change to a crate use a new OUTPUT, not --skip-package-check.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import tomllib

ROOT = Path(__file__).resolve().parents[1]
SOURCE = "arch103-staged"

# (name, kind, a `scafra add` per list, also run Clippy as the project's own CI does)
CASES = [
    ("new-web", "web", [], True),
    ("new-api", "api", [], True),
    ("new-service", "service", [], True),
    ("new-monolith", "monolith", [], True),
    ("new-crud", "crud", [], True),
    ("new-fullstack", "fullstack", [], True),
    ("new-worker", "worker", [], True),
    ("new-cli", "cli", [], True),
    ("new-extension", "extension", [], True),
    ("add-views", "web", [["views"]], False),
    ("add-sqlite-notifications", "web", [["sqlite", "notifications"]], False),
    ("add-security", "api", [["security"]], False),
    ("add-sqlite-admin", "api", [["sqlite", "admin"]], False),
]

# (name, kind, a `scafra add` that must stop, text its answer must contain):
# without a terminal to ask in, the command stops and changes nothing.
REFUSALS = [
    ("add-admin", "api", ["admin"], "needs a database, and nothing was changed"),
]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("output", type=Path)
    parser.add_argument("--skip-package-check", action="store_true",
                        help="use the staged source that an earlier run left in OUTPUT")
    parser.add_argument("--case", action="append", choices=[case[0] for case in CASES + REFUSALS],
                        help="only this case; may be repeated")
    args = parser.parse_args()
    output = args.output.resolve()
    if output == ROOT or ROOT in output.parents:
        parser.error("output must be outside the checkout")
    vendor, target = output / "vendor", output / "target"

    if args.skip_package_check:
        results = output / "results.json"
        if not results.is_file() or len(json.loads(results.read_text()).get("consumers", {})) < 2:
            parser.error("OUTPUT holds no finished package check")
    else:
        subprocess.run([sys.executable, str(ROOT / "scripts/arch103-package-check.py"), str(output)], check=True)

    env = dict(os.environ, CARGO_TARGET_DIR=str(target))
    config = ["--config", f'source.crates-io.replace-with="{SOURCE}"',
              "--config", f"source.{SOURCE}.directory={json.dumps(str(vendor))}"]
    cargo = ["--offline", *config]
    packages = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=ROOT, text=True,
    ))["packages"]
    version = next(package["version"] for package in packages if package["name"] == "scafra-cli")

    # The command as a user installs it. Built from the staged package, it finds
    # no sister crates beside its source and writes versions.
    tools = output / "cli"
    subprocess.run(["cargo", "install", "scafra-cli", "--version", f"={version}", "--locked",
                    "--root", str(tools), "--force", *cargo], env=env, check=True)
    scafra = tools / "bin" / ("scafra.exe" if os.name == "nt" else "scafra")

    projects = output / "templates"
    projects.mkdir(exist_ok=True)
    selected = [case for case in CASES if not args.case or case[0] in args.case]
    outcomes = []
    for name, kind, additions, clippy in selected:
        started = time.monotonic()
        failure = check_case(projects / name, kind, additions, clippy, scafra, cargo, env)
        seconds = round(time.monotonic() - started)
        outcomes.append((name, failure, seconds))
        if failure:
            step, log, errors = failure
            print(f"FAIL {name} at {step} ({seconds} s); see {log}\n{errors}", flush=True)
        else:
            print(f"PASS {name} ({seconds} s)", flush=True)

    for name, kind, parts, answer in [case for case in REFUSALS if not args.case or case[0] in args.case]:
        started = time.monotonic()
        failure = check_refusal(projects / name, kind, parts, answer, scafra, env)
        seconds = round(time.monotonic() - started)
        outcomes.append((name, failure, seconds))
        if failure:
            step, log, errors = failure
            print(f"FAIL {name} at {step} ({seconds} s); see {log}\n{errors}", flush=True)
        else:
            print(f"PASS {name} ({seconds} s)", flush=True)

    report(outcomes)
    failed = [name for name, failure, _ in outcomes if failure]
    if failed:
        print(f"{len(failed)} of {len(outcomes)} generated projects failed: {', '.join(failed)}")
        sys.exit(1)
    print(f"All {len(outcomes)} generated projects build and pass their tests with the packaged crates")


def check_case(project, kind, additions, clippy, scafra, cargo, env):
    """The step that failed, its log and the errors in it; None when all passed."""
    if project.exists():
        raise RuntimeError(f"{project} exists; use a new OUTPUT")
    project.parent.mkdir(parents=True, exist_ok=True)
    steps = [(f"scafra new --kind {kind}", [str(scafra), "new", project.name, "--kind", kind], project.parent)]
    steps += [(f"scafra add {' '.join(parts)}", [str(scafra), "add", *parts], project) for parts in additions]
    for label, command, cwd in steps:
        if failure := run(project, label, command, cwd, env):
            return failure
    if local := path_dependencies(project / "Cargo.toml"):
        return ("dependencies", project / "Cargo.toml", f"path dependencies, not packages: {', '.join(local)}")
    steps = [
        ("cargo build", ["cargo", "build", *cargo]),
        ("cargo test", ["cargo", "test", *cargo]),
    ]
    if clippy:
        steps.append(("cargo clippy", ["cargo", "clippy", "--all-targets", *cargo, "--", "-D", "warnings"]))
    steps.append(("cargo fmt", ["cargo", "fmt", "--all", "--", "--check"]))
    for label, command in steps:
        if failure := run(project, label, command, project, env):
            return failure
    return None


def check_refusal(project, kind, parts, answer, scafra, env):
    """None when `scafra add` stops with `answer` and leaves Cargo.toml as it was."""
    if project.exists():
        raise RuntimeError(f"{project} exists; use a new OUTPUT")
    project.parent.mkdir(parents=True, exist_ok=True)
    label = f"scafra new --kind {kind}"
    if failure := run(project, label, [str(scafra), "new", project.name, "--kind", kind], project.parent, env):
        return failure
    manifest = (project / "Cargo.toml").read_bytes()
    label = f"scafra add {' '.join(parts)}"
    if run(project, label, [str(scafra), "add", *parts], project, env) is None:
        log = project.parent / f"{project.name}.{'-'.join(label.split())}.log"
        return (label, log, "the command succeeded, but it should have stopped")
    log = project.parent / f"{project.name}.{'-'.join(label.split())}.log"
    if answer not in log.read_text(errors="replace"):
        return (label, log, f"the answer does not say: {answer}")
    if (project / "Cargo.toml").read_bytes() != manifest:
        return (label, project / "Cargo.toml", "Cargo.toml changed although the command stopped")
    return None


def run(project, label, command, cwd, env):
    log = project.parent / f"{project.name}.{'-'.join(word for word in label.split() if word != '--kind')}.log"
    with log.open("w") as stream:
        stream.write(f"$ {' '.join(command)}\n")
        stream.flush()
        result = subprocess.run(command, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                                stdout=stream, stderr=subprocess.STDOUT)
    if result.returncode == 0:
        return None
    return (label, log, excerpt(log.read_text(errors="replace")))


def excerpt(text, limit=25):
    """The first errors of a log, or its end when it names none."""
    lines = text.splitlines()
    errors = [index for index, line in enumerate(lines)
              if line.startswith(("error", "Error", "thread '", "---- ")) or "panicked at" in line]
    if not errors:
        return "\n".join("    " + line for line in lines[-limit:])
    chosen = []
    for index in errors:
        for line in lines[index:index + 6]:
            if len(chosen) < limit:
                chosen.append("    " + line)
    return "\n".join(chosen)


def path_dependencies(manifest):
    data = tomllib.loads(manifest.read_text())
    tables = [data.get(name, {}) for name in ("dependencies", "dev-dependencies", "build-dependencies")]
    return sorted({name for table in tables for name, value in table.items()
                   if isinstance(value, dict) and "path" in value})


def report(outcomes):
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if not summary:
        return
    lines = ["| Generated project | Result | Seconds |", "| --- | --- | --- |"]
    for name, failure, seconds in outcomes:
        result = f"failed at `{failure[0]}`" if failure else "passed"
        lines.append(f"| {name} | {result} | {seconds} |")
    with open(summary, "a") as stream:
        stream.write("## Generated projects with the packaged crates\n\n" + "\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
