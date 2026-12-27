#!/usr/bin/env python3
"""Runs an application for a long time while its surroundings fail.

    python3 benchmarks/soak.py [--app scafra] [--seconds 600] [--restart "docker restart bench-postgres"]

It has mixed load all the time. Meanwhile the database closes every connection,
the database restarts, thousands of clients leave in the middle of a request,
and others send one byte at a time. Afterwards the application must answer as
before, with the same memory and the same number of open files.
"""
import argparse
import json
import re
import shlex
import socket
import subprocess
import sys
import time
import threading

import run


def files(group):
    return sum(len(list((process / "fd").iterdir())) for process in run.processes(group))


def resident(group):
    """What the application holds itself, in MB."""
    text = "".join((process / "status").read_text() for process in run.processes(group))
    return sum(int(size) for size in re.findall(r"RssAnon:\s+(\d+)", text)) / 1024


class Watch(threading.Thread):
    """Notes the memory while something else happens."""

    def __init__(self, group):
        super().__init__(daemon=True)
        self.group, self.notes, self.is_over = group, [], threading.Event()
        self.begin = time.monotonic()

    def run(self):
        while not self.is_over.wait(1):
            try:
                self.notes.append((time.monotonic() - self.begin, resident(self.group)))
            except OSError:
                return


def leave(count):
    """Clients that go away before they have asked, or before the answer."""
    for number in range(count):
        with socket.create_connection(("127.0.0.1", 8080), timeout=5) as client:
            text = b"PUT /products/1/stock HTTP/1.1\r\nhost: a\r\ncontent-type: application/json\r\ncontent-length: 13\r\n\r\n"
            client.sendall([text[:30], text + b'{"cha', b"GET /page HTTP/1.1\r\nhost: a\r\n\r\n"][number % 3])


def crawl(count, seconds):
    """Clients that send a header at one byte each second."""
    clients = [socket.create_connection(("127.0.0.1", 8080), timeout=5) for _ in range(count)]
    text = b"GET /json/Ada HTTP/1.1\r\nhost: a\r\nx-long: " + b"a" * 1000
    for position in range(seconds):
        for client in clients:
            try:
                client.sendall(text[position:position + 1])
            except OSError:
                pass
        time.sleep(1)
    for client in clients:
        client.close()


def recovery(patience=30):
    """How long until everything is right again."""
    begin = time.monotonic()
    while time.monotonic() - begin < patience:
        try:
            if run.call("GET", "/products/7")[0] == 200:
                return time.monotonic() - begin
        except OSError:
            pass
        time.sleep(0.05)
    sys.exit(f"no right answer {patience} s after the database was there again")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--app", default="scafra")
    parser.add_argument("--seconds", type=int, default=600)
    parser.add_argument("--restart", default="", help="a command that restarts the database")
    parser.add_argument("--kill", default="", help="a command that closes the connections of the database")
    parser.add_argument("--connections", type=int, default=64)
    parser.add_argument("--threads", type=int, default=1)
    parser.add_argument("--app-cores", default="")
    parser.add_argument("--load-cores", default="")
    options = parser.parse_args()
    app = next(app for app in json.loads((run.HERE / "applications.json").read_text()) if app["name"] == options.app)
    process, _ = run.start(app, options.app_cores)
    watch = Watch(process.pid)
    result = {}

    def disturbed(name, disturbance):
        """Load, with something that goes wrong in the middle of it."""
        loader = threading.Thread(target=lambda: result.update({name: run.load("mixed", 15, options)}))
        loader.start()
        time.sleep(3)
        disturbance()
        seconds = recovery()
        loader.join()
        run.check(app["name"])
        rate, _, p99, wrong = result[name]
        print(f"{name}: right again after {seconds:.2f} s, {wrong} failed of {rate * 15:,.0f}, "
              f"p99 {p99:.1f} ms, {resident(process.pid):.1f} MB, {files(process.pid)} files", flush=True)

    try:
        run.check(app["name"])
        run.load("mixed", 20, options)
        time.sleep(2)
        open_files, memory = files(process.pid), resident(process.pid)
        print(f"warm: {memory:.1f} MB, {open_files} files", flush=True)
        watch.start()
        quiet = max(10, options.seconds // 2)
        rate, _, p99, wrong = run.load("mixed", quiet, options)
        print(f"{quiet} s of load: {rate:,.0f}/s, p99 {p99:.1f} ms, {wrong} failed, {resident(process.pid):.1f} MB", flush=True)
        if wrong:
            sys.exit("requests failed though nothing was wrong")
        command = lambda text: (lambda: subprocess.run(shlex.split(text), check=True, capture_output=True))
        if options.kill:
            disturbed("connections closed", command(options.kill))
        if options.restart:
            disturbed("database restarted", command(options.restart))
        disturbed("6,000 clients that leave", lambda: leave(6000))
        disturbed("200 clients that crawl", lambda: crawl(200, 8))
        rate, _, p99, wrong = run.load("mixed", quiet, options)
        time.sleep(3)
        watch.is_over.set()
        after_files, after = files(process.pid), resident(process.pid)
        highest = max(size for _, size in watch.notes)
        print(f"{quiet} s of load again: {rate:,.0f}/s, p99 {p99:.1f} ms, {wrong} failed, {after:.1f} MB "
              f"(at most {highest:.1f}), {after_files} files")
        # Pages that the allocator keeps are not a leak, but growth is.
        if wrong or after > memory * 1.25 + 5 or after_files > open_files + 5:
            sys.exit("something was left behind")
    finally:
        run.stop(process)


if __name__ == "__main__":
    main()
