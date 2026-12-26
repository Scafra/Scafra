#!/usr/bin/env python3
"""Measures what an application with the feature `starter-api` costs.

    SCAFRA_DATA_URL=postgres://... python3 scripts/check-footprint.py [--no-limits]

It builds `examples/orders` from nothing in a folder of its own, builds it again
after a change, and starts the release build. It fails when a number is higher
than the requirement for Scafra 2.0. The limits for the builds are for a computer
with four cores.
"""
import json
import os
import re
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ORDERS = ROOT / "examples/orders"
LIMITS = {
    "first debug build s": 60,
    "debug build after a change s": 2,
    "release binary MB": 15,
    "first answer ms": 20,
    "memory at rest MB": 15,
}


def as_in_a_new_project():
    """The settings `scafra new` writes. Scafra is a dependency there, and here
    it is in the workspace, so its packages are named."""
    found = subprocess.run(["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=ROOT, check=True,
                           capture_output=True, text=True).stdout
    names = [package["name"] for package in json.loads(found)["packages"] if package["name"].startswith("scafra")]
    settings = ['profile.dev.debug="line-tables-only"', 'profile.dev.package."*".debug=false',
                *(f'profile.dev.package.{name}.debug=false' for name in names)]
    return [part for setting in settings for part in ("--config", setting)]


SETTINGS = as_in_a_new_project()


def build(target, *arguments):
    begin = time.monotonic()
    environment = {**os.environ, "CARGO_TARGET_DIR": str(target)}
    # The settings of whoever measures would give other numbers than users get.
    for name in ("CARGO_INCREMENTAL", "CARGO_PROFILE_DEV_DEBUG"):
        environment.pop(name, None)
    subprocess.run(["cargo", "build", "--locked", "-p", "orders", *SETTINGS, *arguments], cwd=ROOT, env=environment, check=True,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return time.monotonic() - begin


def start(binary):
    """Milliseconds to the first answer, and the memory a second later."""
    environment = {**os.environ, "SCAFRA_SERVER_PORT": "18080", "SCAFRA_SECURITY_BASIC_PASSWORD": "correct horse battery",
                   "SCAFRA_DATA_MIGRATE": "true", "SCAFRA_PROFILE": "production"}
    direct = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    begin = time.monotonic()
    process = subprocess.Popen([binary], cwd=ORDERS, env=environment, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    try:
        while True:
            try:
                direct.open("http://127.0.0.1:18080/actuator/health/live", timeout=1).read()
                break
            except OSError as error:
                if isinstance(error, urllib.error.HTTPError):
                    break
                if process.poll() is not None or time.monotonic() - begin > 20:
                    sys.exit(f"it did not start: {process.stderr.read(2000).decode() if process.poll() is not None else error}")
                time.sleep(0.0005)
        answered = (time.monotonic() - begin) * 1000
        time.sleep(1)
        status = Path(f"/proc/{process.pid}/status").read_text()
        return answered, int(re.search(r"VmRSS:\s+(\d+)", status)[1]) / 1024
    finally:
        process.send_signal(signal.SIGTERM)
        process.wait(20)


def main():
    found = {}
    target = Path(tempfile.mkdtemp(prefix="footprint-"))
    changed = ORDERS / "src/main.rs"
    before = changed.read_bytes()
    try:
        subprocess.run(["cargo", "fetch", "--locked"], cwd=ROOT, check=True, stdout=subprocess.DEVNULL)
        found["first debug build s"] = build(target)
        rounds = []
        for number in range(3):
            changed.write_bytes(before + b"\n#[allow(dead_code)]\nfn changed() -> u32 { %d }\n" % number)
            rounds.append(build(target))
        found["debug build after a change s"] = statistics.median(rounds)
        changed.write_bytes(before)
        build(target, "--release")
        binary = target / "release/orders"
        found["release binary MB"] = binary.stat().st_size / 1024 / 1024
        start(binary)  # makes the tables
        starts = [start(binary) for _ in range(7)]
        found["first answer ms"] = statistics.median(answered for answered, _ in starts)
        found["memory at rest MB"] = statistics.median(memory for _, memory in starts)
    finally:
        changed.write_bytes(before)
        shutil.rmtree(target, ignore_errors=True)
    wrong = False
    for name, value in found.items():
        print(f"{name:30} {value:6.1f}  at most {LIMITS[name]}")
        wrong |= value > LIMITS[name]
    print(json.dumps({name: round(value, 1) for name, value in found.items()}))
    if wrong and "--no-limits" not in sys.argv:
        sys.exit("more than an application with Scafra may cost")


main()
