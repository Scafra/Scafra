#!/usr/bin/env python3
"""Changes an application while somebody calls it, and counts the calls that fail.

    python3 scripts/check-dev-restart.py [path to the command scafra]

It makes a new project in a folder of its own, runs it with `cargo run`, and with
`scafra dev` when the command is given. The code is changed three times. Every
call must be answered, and the new code must answer in the end. Only the first
restart of a new project may refuse a single call: nobody knows its port before.
"""
import http.client
import os
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ENVIRONMENT = {**os.environ, "CARGO_TARGET_DIR": os.environ.get("CARGO_TARGET_DIR", str(ROOT / "target"))}


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def ask(port):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=20)
    try:
        connection.request("GET", "/hello/you")
        return connection.getresponse().read().decode()
    finally:
        connection.close()


def check(project, command, port, is_new):
    source = next(path for path in project.rglob("*.rs") if '"Hello,"' in path.read_text())
    before = source.read_text()
    wrong, slowest, count = [], 0.0, 0
    with open(project / "log.txt", "w") as log:
        process = subprocess.Popen(command, cwd=project, stdout=log, stderr=log, start_new_session=True,
                                   env={**ENVIRONMENT, "SCAFRA_SERVER_PORT": str(port)})
    try:
        limit = time.monotonic() + 300
        while True:
            try:
                ask(port)
                break
            except OSError:
                if time.monotonic() > limit or process.poll() is not None:
                    sys.exit("it did not start:\n" + (project / "log.txt").read_text()[-3000:])
                time.sleep(0.1)
        for number in range(3):
            source.write_text(before.replace('"Hello,"', f'"Hello{number},"'))
            limit = time.monotonic() + 120
            while True:
                begin, count = time.monotonic(), count + 1
                try:
                    answer = ask(port)
                except (OSError, http.client.HTTPException) as error:
                    answer = ""
                    wrong.append((number, repr(error)))
                slowest = max(slowest, time.monotonic() - begin)
                if f"Hello{number}" in answer:
                    break
                if time.monotonic() > limit:
                    sys.exit(f"the new code does not answer: {answer}")
                time.sleep(0.002)
    finally:
        os.killpg(process.pid, signal.SIGTERM)
        process.wait(20)
        source.write_text(before)
    print(f"{command[0]}: {count} calls during three changes, {len(wrong)} failed, the slowest took {slowest:.2f} s")
    if len(wrong) > is_new or any(number > 0 for number, _ in wrong):
        sys.exit("\n".join(sorted({error for _, error in wrong})))


def main():
    # The command runs in the folder of the new project, so a relative path must be made whole.
    scafra = str(Path(sys.argv[1]).resolve()) if len(sys.argv) > 1 else None
    with tempfile.TemporaryDirectory(prefix="dev-restart-") as folder:
        new = [scafra] if scafra else ["cargo", "run", "--quiet", "--manifest-path", str(ROOT / "crates/scafra-cli/Cargo.toml"), "--"]
        subprocess.run([*new, "new", "restart", "--kind", "web"], cwd=folder, env=ENVIRONMENT, check=True, stdout=subprocess.DEVNULL)
        project = Path(folder) / "restart"
        subprocess.run(["cargo", "build", "--quiet"], cwd=project, env=ENVIRONMENT, check=True)
        port = free_port()
        check(project, ["cargo", "run"], port, True)
        if scafra:
            check(project, [scafra, "dev"], port, False)


main()
