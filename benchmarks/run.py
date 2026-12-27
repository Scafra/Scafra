#!/usr/bin/env python3
"""Runs every application under the same load. See README.md.

    python3 benchmarks/run.py [--seconds 10] [--rounds 3] [--only scafra,axum] [--scenario json]

Needs `wrk` and a PostgreSQL that `DATABASE_URL` names. The results are written
to results.json beside this file, and `--print` shows them again as a table.
"""
import argparse
import base64
import hashlib
import hmac
import json
import os
import platform
import re
import signal
import socket
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
ADDRESS = "http://127.0.0.1:8080"
SECRET = "f3c1b7a90d5e4c2f8b6a7d1e0c9f3a5b2d8e6f4a1c7b9d0e5f2a8c6b4d1e7f30"  # of nothing else
DATABASE = os.environ.get("DATABASE_URL", "postgres://postgres:postgres@127.0.0.1:5432/bench")
SCENARIOS = ["json", "read", "write", "page", "login", "mixed"]


def token():
    def part(value):
        return base64.urlsafe_b64encode(value).rstrip(b"=")
    claims = {"sub": "ada", "roles": ["editor"], "iat": 1700000000, "exp": 4102444800}
    text = b".".join(part(json.dumps(value).encode()) for value in ({"alg": "HS256", "typ": "JWT"}, claims))
    return (text + b"." + part(hmac.new(SECRET.encode(), text, hashlib.sha256).digest())).decode()


# One request of each kind, chosen as the scenario says.
SCRIPT = """
local kind, token = "%s", "%s"
local random = math.random
local open = { ["accept"] = "*/*" }
local signed = { ["authorization"] = "Bearer " .. token }
local typed = { ["content-type"] = "application/json" }
local make = {
  json = function() return wrk.format("GET", "/json/Ada", open) end,
  read = function() return wrk.format("GET", "/products/" .. random(10000), open) end,
  write = function() return wrk.format("PUT", "/products/" .. random(10000) .. "/stock", typed, '{"change":-1}') end,
  page = function() return wrk.format("GET", "/page", open) end,
  login = function() return wrk.format("GET", "/me", signed) end,
}
function init() math.randomseed(os.time()) end
function request()
  if kind ~= "mixed" then return make[kind]() end
  local n = random(100)
  if n <= 50 then return make.read() end
  if n <= 70 then return make.page() end
  if n <= 85 then return make.login() end
  if n <= 95 then return make.write() end
  return make.json()
end
function done(summary, latency)
  local wrong = summary.errors.status + summary.errors.connect + summary.errors.read + summary.errors.write + summary.errors.timeout
  io.write(string.format("RESULT %%f %%f %%f %%d\\n", summary.requests / summary.duration * 1e6,
    latency:percentile(50) / 1000, latency:percentile(99) / 1000, wrong))
end
"""


def call(method, path, body=None, headers=None):
    request = urllib.request.Request(ADDRESS + path, method=method, data=body, headers=headers or {})
    try:
        with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(request, timeout=10) as answer:
            return answer.status, answer.read().decode()
    except urllib.error.HTTPError as error:
        return error.code, error.read().decode()


def check(name):
    """All of them do the same work, or the numbers say nothing."""
    def same(what, found, wanted):
        if found != wanted:
            sys.exit(f"{name}: {what} is {found!r}, and not {wanted!r}")
    status, text = call("GET", "/json/Ada")
    same("json", (status, json.loads(text)), (200, {"message": "Hello, Ada!"}))
    status, text = call("GET", "/products/7")
    before = json.loads(text)
    stock = before.pop("stock")
    same("read", (status, before), (200, {"id": 7, "name": "Product <7>", "price": 175}))
    typed = {"content-type": "application/json"}
    status, text = call("PUT", "/products/7/stock", b'{"change":-1}', typed)
    same("write", (status, json.loads(text)["stock"]), (200, stock - 1))
    same("a wrong change", call("PUT", "/products/7/stock", b'{"change":1000}', typed)[0] in (400, 422), True)
    status, text = call("GET", "/page")
    same("page", (status, len(re.findall("<tr><td>", text))), (200, 20))
    same("escaping", bool(re.search("Product (&lt;|&#60;|&#x3[cC];)7", text)), True)
    same("login without a token", call("GET", "/me")[0], 401)
    wrong = {"authorization": "Bearer " + token()[:-3] + "abc"}
    same("login with a wrong token", call("GET", "/me", headers=wrong)[0], 401)
    status, text = call("GET", "/me", headers={"authorization": "Bearer " + token()})
    same("login", (status, json.loads(text)), (200, {"name": "ada", "editor": True}))


def pinned(cores, command):
    return ["taskset", "-c", cores, *command] if cores else command


def processes(group):
    """The processes of an application, with those that it has started."""
    found = []
    for entry in Path("/proc").iterdir():
        if entry.name.isdigit():
            try:
                if os.getpgid(int(entry.name)) == group:
                    found.append(entry)
            except OSError:
                pass
    return found


def memory(group):
    """In MB, with shared pages divided among those that share them."""
    total = 0
    for process in processes(group):
        try:
            text = (process / "smaps_rollup").read_text()
            total += int(re.search(r"^Pss:\s+(\d+)", text, re.M)[1])
        except (OSError, TypeError):
            pass
    return total / 1024


def start(app, cores, recording=False):
    # The same database, as each of them wants it written.
    at = urllib.parse.urlsplit(DATABASE)
    name, port, user, password = at.path[1:], str(at.port or 5432), at.username or "postgres", at.password or "none"
    archive = HERE / app["folder"] / "app.aot"
    known = {"DATABASE_URL": DATABASE, "JWT_SECRET": SECRET, "HERE": str(HERE),
             "BENCH_TARGET": os.environ.get("CARGO_TARGET_DIR", str(HERE.parent / "target/bench")),
             "DB_HOST": at.hostname, "DB_PORT": port, "DB_NAME": name, "DB_USER": user, "DB_PASSWORD": password,
             "JDBC_URL": f"jdbc:postgresql://{at.hostname}:{port}/{name}",
             "REACTIVE_URL": f"postgresql://{at.hostname}:{port}/{name}",
             "NPGSQL": f"Host={at.hostname};Port={port};Database={name};Username={user};Password={password};"
                       "Maximum Pool Size=16;Max Auto Prepare=20;Auto Prepare Min Usages=2",
             "AOT": f"-XX:AOTCacheOutput={archive}" if recording else f"-XX:AOTCache={archive}",
             "JWK": json.dumps({"kty": "oct", "alg": "HS256", "k": base64.urlsafe_b64encode(SECRET.encode()).decode().rstrip("=")}),
             "WORKERS": str(app.get("workers", 4))}

    def fill(text):
        return re.sub(r"\$\{(\w+)\}", lambda match: known[match[1]], text)
    environment = {**os.environ, **known, **{key: fill(value) for key, value in app.get("env", {}).items()}}
    if "prepare" in app:
        subprocess.run([fill(part) for part in app["prepare"]], cwd=HERE / app["folder"], env=environment, check=True)
    with socket.socket() as probe:
        if probe.connect_ex(("127.0.0.1", 8080)) == 0:
            sys.exit("something else answers at port 8080, and it would be measured in place of the application")
    log = open(Path(tempfile.gettempdir()) / f"bench-{app['name']}.log", "w")
    begin = time.monotonic()
    process = subprocess.Popen(pinned(cores, [fill(part) for part in app["run"]]), cwd=HERE / app["folder"], env=environment,
                               stdout=log, stderr=log, start_new_session=True)
    while True:
        try:
            if call("GET", "/json/Ada")[0] == 200:
                return process, (time.monotonic() - begin) * 1000
        except OSError:
            pass
        if process.poll() is not None or time.monotonic() - begin > 90:
            stop(process)
            sys.exit(f"{app['name']} did not start; see {log.name}")
        time.sleep(0.002)


def stop(process, patience=15):
    try:
        os.killpg(process.pid, signal.SIGTERM)
    except ProcessLookupError:
        return
    try:
        process.wait(patience)
    except subprocess.TimeoutExpired:
        pass
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    process.wait()
    time.sleep(0.5)


def load(kind, seconds, options):
    with tempfile.NamedTemporaryFile("w", suffix=".lua") as script:
        script.write(SCRIPT % (kind, token()))
        script.flush()
        command = ["wrk", "-t", str(options.threads), "-c", str(options.connections), "-d", f"{seconds}s",
                   "--timeout", "10s", "-s", script.name, ADDRESS]
        text = subprocess.run(pinned(options.load_cores, command), capture_output=True, text=True, check=True).stdout
    rate, p50, p99, wrong = re.search(r"RESULT (\S+) (\S+) (\S+) (\S+)", text).groups()
    return float(rate), float(p50), float(p99), int(wrong)


def table(results):
    apps = results["applications"]
    lines = []
    for kind in SCENARIOS:
        rows = [(name, app["load"][kind]) for name, app in apps.items() if kind in app.get("load", {})]
        if not rows:
            continue
        lines += [f"\n### {kind}\n", "| Application | Requests per second | p50 ms | p99 ms |", "| --- | ---: | ---: | ---: |"]
        for name, row in sorted(rows, key=lambda row: -row[1]["rate"]):
            lines.append(f"| {name} | {row['rate']:,.0f} | {row['p50']:.2f} | {row['p99']:.2f} |")
    lines += ["\n### Start and memory\n", "| Application | First answer ms | Memory at rest MB | After load MB |",
              "| --- | ---: | ---: | ---: |"]
    for name, app in sorted(apps.items(), key=lambda item: item[1]["after"]):
        lines.append(f"| {name} | {app['start']:,.0f} | {app['rest']:,.0f} | {app['after']:,.0f} |")
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--only", default="")
    parser.add_argument("--scenario", default="")
    parser.add_argument("--seconds", type=int, default=10)
    parser.add_argument("--warmup", type=int, default=5)
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--connections", type=int, default=64)
    parser.add_argument("--threads", type=int, default=1)
    parser.add_argument("--app-cores", default="", help="for example 0,1")
    parser.add_argument("--load-cores", default="", help="for example 2")
    parser.add_argument("--output", type=Path, default=HERE / "results.json")
    parser.add_argument("--applications", type=Path, default=HERE / "applications.json")
    parser.add_argument("--record", default="", help="record the AOT cache of a Java application, for build.sh")
    parser.add_argument("--print", action="store_true")
    options = parser.parse_args()
    if options.print:
        print(table(json.loads(options.output.read_text())))
        return
    apps = json.loads(options.applications.read_text())
    if options.record:
        app = next(app for app in apps if app["name"] == options.record)
        process, _ = start(app, options.app_cores, recording=True)
        try:
            check(app["name"])
            for kind in SCENARIOS:
                load(kind, 3, options)
        finally:
            stop(process, 60)
        return
    only = [name for name in options.only.split(",") if name]
    apps = [app for app in apps if not only or app["name"] in only]
    kinds = [kind for kind in options.scenario.split(",") if kind] or SCENARIOS
    cpu = re.search(r"model name\s*: (.*)", Path("/proc/cpuinfo").read_text())
    found = {app["name"]: {"version": app["version"], "start": [], "rest": [], "after": [], "load": {}} for app in apps}
    for number in range(options.rounds):
        # Another order in each round, so that no one is always first.
        for app in apps[number % len(apps):] + apps[:number % len(apps)]:
            process, milliseconds = start(app, options.app_cores)
            try:
                check(app["name"])
                time.sleep(1)
                kept = found[app["name"]]
                kept["start"].append(milliseconds)
                kept["rest"].append(memory(process.pid))
                for kind in kinds:
                    load(kind, options.warmup, options)
                    result = load(kind, options.seconds, options)
                    if result[3]:
                        sys.exit(f"{app['name']}: {result[3]} wrong answers in {kind}")
                    kept["load"].setdefault(kind, []).append(result[:3])
                    print(f"{number + 1} {app['name']:>12} {kind:>6} {result[0]:>10,.0f}/s p99 {result[2]:.2f} ms", flush=True)
                kept["after"].append(memory(process.pid))
            finally:
                stop(process)
    for app in found.values():
        for name in ("start", "rest", "after"):
            app[name] = round(statistics.median(app[name]), 1)
        for kind, rounds in app["load"].items():
            values = [round(statistics.median(column), 3) for column in zip(*rounds)]
            app["load"][kind] = dict(zip(("rate", "p50", "p99"), values)) | {
                "rates": [round(result[0]) for result in rounds]}
    results = {
        "machine": {"cpu": cpu[1] if cpu else platform.processor(), "cores": os.cpu_count(), "system": platform.platform(),
                    "application cores": options.app_cores or "all", "load cores": options.load_cores or "all"},
        "options": {name: getattr(options, name) for name in ("seconds", "warmup", "rounds", "connections", "threads")},
        "applications": found,
    }
    options.output.write_text(json.dumps(results, indent=2) + "\n")
    print(table(results))


if __name__ == "__main__":
    main()
