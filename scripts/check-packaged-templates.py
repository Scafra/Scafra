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

One project of each kind also gets many parts at once, one `scafra add` after
the other with `cargo metadata` after each; it is built, tested and started.
The kinds `crud` and `extension` start a container while they develop, so the
start needs Docker or Podman.

Cargo does not rebuild a crate from such a source when only its content
changed, so after a change to a crate use a new OUTPUT, not --skip-package-check.
With --checkout the command is built from the checkout and writes paths to its
crates instead: quicker, but it cannot see what a package lacks.
"""
import argparse
import http.client
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import time
import tomllib
import urllib.error
import urllib.request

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

# The parts that a project with a server can have together and still start
# here. Left out, as they need what CI does not have: a server (redis, kafka,
# nats, rabbitmq, ldap, saml, oidc), a key (ai), a secret store (vault, aws,
# azure, google), or a collector (telemetry). graphql and seaorm are left out
# as well: default features of async-graphql and sea-orm need crates that the
# workspace does not use (fast_chemail, bigdecimal), so the staged source does
# not have them. `each_part_can_be_added_to_each_kind`
# in crates/scafra-cli/tests/generated_projects.rs adds every part to every kind.
SERVER_PARTS = [
    "sqlite", "openapi", "security", "actuator", "sessions", "views", "mail", "devui",
    "admin", "jobs", "batch", "flags", "chrono", "uuid", "client", "cache", "messaging",
    "api-keys", "passkeys", "storage", "channels", "notifications", "languages",
    "mcp", "github-actions",
]
# A program without a server.
PROGRAM_PARTS = [
    "sqlite", "mail", "jobs", "batch", "flags", "chrono", "uuid", "client", "cache",
    "messaging", "storage", "github-actions",
]
# `proxy` answers every address that no route takes, so the test of the part
# `test` and the tests of `fullstack`, which expect 404, fail with it on purpose.
# It is in the kinds without those tests.
WITH_TESTS = [*SERVER_PARTS, "test"]
WITH_PROXY = [*SERVER_PARTS, "proxy"]

# (name, kind, folder of the application in the project, parts, how it shows that it started)
COMBINED = [
    ("all-web", "web", ".", WITH_TESTS, "health"),
    ("all-api", "api", ".", WITH_PROXY, "health"),
    ("all-service", "service", ".", WITH_TESTS, "health"),
    ("all-monolith", "monolith", ".", WITH_PROXY, "health"),
    # It has PostgreSQL: no sqlite.
    ("all-crud", "crud", ".", [part for part in WITH_TESTS if part != "sqlite"], "health"),
    ("all-fullstack", "fullstack", ".", SERVER_PARTS, "health"),
    ("all-worker", "worker", ".", PROGRAM_PARTS, "log"),
    ("all-cli", "cli", ".", PROGRAM_PARTS, "exit"),
    # The parts go in the application beside the library, a member of its
    # workspace. Its main.rs has `mod tests { ... }`, and `scafra add test`
    # writes a second `mod tests;` there, so `test` is left out until that is
    # fixed. Its tests call routes without signing in, so the parts that close
    # them are left out on purpose.
    ("all-extension", "extension", "example",
     [part for part in SERVER_PARTS if part not in ("security", "sessions", "admin", "api-keys", "passkeys")],
     "health"),
]

# (name, kind, a `scafra add` that must stop, text its answer must contain):
# without a terminal to ask in, the command stops and changes nothing.
REFUSALS = [
    ("add-admin", "api", ["admin"], "needs a database, and nothing was changed"),
]

# A first start may download and start a database in a container.
START_SECONDS = 300


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("output", type=Path)
    parser.add_argument("--skip-package-check", action="store_true",
                        help="use the staged source that an earlier run left in OUTPUT")
    parser.add_argument("--checkout", action="store_true",
                        help="use the crates of the checkout by path, not the packages")
    names = [case[0] for case in CASES + COMBINED + REFUSALS]
    parser.add_argument("--case", action="append", choices=names, help="only this case; may be repeated")
    args = parser.parse_args()
    output = args.output.resolve()
    if output == ROOT or ROOT in output.parents:
        parser.error("output must be outside the checkout")
    vendor, target = output / "vendor", output / "target"
    env = dict(os.environ, CARGO_TARGET_DIR=str(target))

    if args.checkout:
        # As the tests of the workspace: `cargo fetch --locked` there first.
        cargo = ["--offline"]
        subprocess.run(["cargo", "build", "-p", "scafra-cli", "--locked"], cwd=ROOT, env=env, check=True)
        scafra = target / "debug" / ("scafra.exe" if os.name == "nt" else "scafra")
    else:
        scafra, cargo = install_packaged_cli(args, parser, output, vendor, target, env)

    projects = output / "templates"
    projects.mkdir(parents=True, exist_ok=True)
    chosen = lambda cases: [case for case in cases if not args.case or case[0] in args.case]
    outcomes = []

    def record(name, started, failure):
        seconds = round(time.monotonic() - started)
        outcomes.append((name, failure, seconds))
        if failure:
            step, log, errors = failure
            print(f"FAIL {name} at {step} ({seconds} s); see {log}\n{errors}", flush=True)
        else:
            print(f"PASS {name} ({seconds} s)", flush=True)

    for name, kind, additions, clippy in chosen(CASES):
        started = time.monotonic()
        record(name, started, check_case(projects / name, kind, additions, clippy, scafra, cargo, env,
                                         packaged=not args.checkout))

    for name, kind, folder, parts, sign in chosen(COMBINED):
        started = time.monotonic()
        record(name, started, check_combined(projects / name, kind, folder, parts, sign, scafra, cargo, env,
                                             packaged=not args.checkout))

    for name, kind, parts, answer in chosen(REFUSALS):
        started = time.monotonic()
        record(name, started, check_refusal(projects / name, kind, parts, answer, scafra, env))

    report(outcomes)
    failed = [name for name, failure, _ in outcomes if failure]
    if failed:
        print(f"{len(failed)} of {len(outcomes)} generated projects failed: {', '.join(failed)}")
        sys.exit(1)
    crates = "the crates of the checkout" if args.checkout else "the packaged crates"
    print(f"All {len(outcomes)} generated projects build and pass their tests with {crates}")


def install_packaged_cli(args, parser, output, vendor, target, env):
    """The command as a user installs it, and the arguments of Cargo for the staged source."""
    if args.skip_package_check:
        results = output / "results.json"
        if not results.is_file() or len(json.loads(results.read_text()).get("consumers", {})) < 2:
            parser.error("OUTPUT holds no finished package check")
    else:
        subprocess.run([sys.executable, str(ROOT / "scripts/arch103-package-check.py"), str(output)], check=True)

    config = ["--config", f'source.crates-io.replace-with="{SOURCE}"',
              "--config", f"source.{SOURCE}.directory={json.dumps(str(vendor))}"]
    cargo = ["--offline", *config]
    packages = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=ROOT, text=True,
    ))["packages"]
    version = next(package["version"] for package in packages if package["name"] == "scafra-cli")

    # Built from the staged package, it finds no sister crates beside its
    # source and writes versions.
    tools = output / "cli"
    subprocess.run(["cargo", "install", "scafra-cli", "--version", f"={version}", "--locked",
                    "--root", str(tools), "--force", *cargo], env=env, check=True)
    return tools / "bin" / ("scafra.exe" if os.name == "nt" else "scafra"), cargo


def create(project, kind, scafra, env):
    """`scafra new`; the step that failed, or None."""
    if project.exists():
        raise RuntimeError(f"{project} exists; use a new OUTPUT")
    project.parent.mkdir(parents=True, exist_ok=True)
    return run(project, f"scafra new --kind {kind}", [str(scafra), "new", project.name, "--kind", kind],
               project.parent, env)


def check_case(project, kind, additions, clippy, scafra, cargo, env, packaged):
    """The step that failed, its log and the errors in it; None when all passed."""
    if failure := create(project, kind, scafra, env):
        return failure
    for parts in additions:
        if failure := run(project, f"scafra add {' '.join(parts)}", [str(scafra), "add", *parts], project, env):
            return failure
    if packaged and (local := path_dependencies(project / "Cargo.toml")):
        return ("dependencies", project / "Cargo.toml", f"path dependencies, not packages: {', '.join(local)}")
    return build_and_test(project, clippy, cargo, env)


def build_and_test(project, clippy, cargo, env):
    steps = [
        ("cargo build", ["cargo", "build", "--workspace", *cargo]),
        ("cargo test", ["cargo", "test", "--workspace", *cargo]),
    ]
    if clippy:
        steps.append(("cargo clippy", ["cargo", "clippy", "--workspace", "--all-targets", *cargo, "--", "-D", "warnings"]))
    steps.append(("cargo fmt", ["cargo", "fmt", "--all", "--", "--check"]))
    for label, command in steps:
        if failure := run(project, label, command, project, env):
            return failure
    return None


def check_combined(project, kind, folder, parts, sign, scafra, cargo, env, packaged):
    """Many parts in one project, which must still build, pass its tests and start."""
    if failure := create(project, kind, scafra, env):
        return failure
    application = (project / folder).resolve()
    # Cargo must be able to read the manifests after each part, not only at the end.
    for part in parts:
        if failure := run(project, f"scafra add {part}", [str(scafra), "add", part], application, env):
            return failure
        if failure := run(project, f"cargo metadata after {part}",
                           ["cargo", "metadata", "--format-version", "1", *cargo], application, env, quiet=True):
            return failure
    manifests = [project / "Cargo.toml", application / "Cargo.toml"]
    if packaged and (local := sorted({name for manifest in manifests for name in path_dependencies(manifest)})):
        # The library of an extension is a path dependency of its example.
        library = tomllib.loads((project / "Cargo.toml").read_text()).get("package", {}).get("name")
        local = [name for name in local if name != library]
        if local:
            return ("dependencies", application / "Cargo.toml",
                    f"path dependencies, not packages: {', '.join(local)}")
    if failure := build_and_test(project, False, cargo, env):
        return failure
    name = tomllib.loads((application / "Cargo.toml").read_text())["package"]["name"]
    binary = Path(env["CARGO_TARGET_DIR"]) / "debug" / (name + (".exe" if os.name == "nt" else ""))
    return start(project, application, binary, sign, env)


def start(project, application, binary, sign, env):
    """None when the program shows `sign`: /health answers 200, it logs its work,
    or it ends well. A server and a worker must stop at SIGTERM with 0."""
    label = "start"
    log = project.parent / f"{project.name}.start.log"
    port = free_port()
    command = [str(binary), "Ada"] if sign == "exit" else [str(binary)]
    # Without the process of a debug build that watches the source and starts
    # the program again: the program itself, as it runs in production.
    environment = dict(env, SCAFRA_SERVER_PORT=str(port), SCAFRA_DEV_RELOAD="false")
    with log.open("w") as stream:
        stream.write(f"$ {' '.join(command)}\n")
        stream.flush()
        process = subprocess.Popen(command, cwd=application, env=environment, stdin=subprocess.DEVNULL,
                                   stdout=stream, stderr=subprocess.STDOUT)
        try:
            if sign == "exit":
                try:
                    code = process.wait(timeout=START_SECONDS)
                except subprocess.TimeoutExpired:
                    return (label, log, f"it did not end in {START_SECONDS} s")
                if code != 0:
                    return (label, log, excerpt(log.read_text(errors="replace")))
                if "Ada" not in log.read_text(errors="replace"):
                    return (label, log, "it did not greet Ada")
                return None
            deadline = time.monotonic() + START_SECONDS
            while not shown(sign, port, log):
                if process.poll() is not None:
                    return (label, log, f"it stopped with {process.returncode}:\n"
                            + excerpt(log.read_text(errors="replace")))
                if time.monotonic() > deadline:
                    return (label, log, f"no {sign} in {START_SECONDS} s:\n" + excerpt(log.read_text(errors="replace")))
                time.sleep(0.5)
            process.send_signal(signal.SIGTERM)
            try:
                code = process.wait(timeout=60)
            except subprocess.TimeoutExpired:
                return (label, log, "it did not stop within 60 s of SIGTERM")
            if code != 0:
                return (label, log, f"it stopped with {code} after SIGTERM:\n" + excerpt(log.read_text(errors="replace")))
            return None
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()


def shown(sign, port, log):
    if sign == "log":
        # The worker of `scafra new --kind worker` logs each step.
        return "worked" in log.read_text(errors="replace")
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=5) as response:
            return response.status == 200
    # A server that is still starting may close the connection or answer half.
    except (urllib.error.URLError, http.client.HTTPException, ConnectionError, TimeoutError):
        return False


def free_port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


def check_refusal(project, kind, parts, answer, scafra, env):
    """None when `scafra add` stops with `answer` and leaves Cargo.toml as it was."""
    if failure := create(project, kind, scafra, env):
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


def run(project, label, command, cwd, env, quiet=False):
    """Writes the output in a log beside the project. With `quiet`, standard
    output is left out, as `cargo metadata` writes much there."""
    log = project.parent / f"{project.name}.{'-'.join(word for word in label.split() if word != '--kind')}.log"
    with log.open("w") as stream:
        stream.write(f"$ {' '.join(command)}\n")
        stream.flush()
        result = subprocess.run(command, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                                stdout=subprocess.DEVNULL if quiet else stream,
                                stderr=stream if quiet else subprocess.STDOUT)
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
    tables.append(data.get("workspace", {}).get("dependencies", {}))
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
