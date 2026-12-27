#!/usr/bin/env python3
"""Lists the parts of Scafra, or of an application, as CycloneDX 1.6.

    python3 scripts/sbom.py [--manifest-path app/Cargo.toml] > app.cdx.json

The versions and checksums are those of Cargo.lock. What is only used by tests
is left out. The same source always gives the same list.
"""
import argparse
import json
import subprocess
import sys
import tomllib
import uuid
from pathlib import Path


def cargo(manifest, features):
    command = ["cargo", "metadata", "--format-version", "1", "--locked", "--manifest-path", str(manifest)]
    return json.loads(subprocess.run(command + features, check=True, stdout=subprocess.PIPE).stdout)


def reference(package):
    place = "" if (package["source"] or "").startswith("registry+") or not package["source"] else "?vcs_url=" + package["source"]
    return f"pkg:cargo/{package['name']}@{package['version']}{place}"


def component(package, sums):
    found = {"type": "library", "bom-ref": reference(package), "name": package["name"],
             "version": package["version"], "purl": reference(package)}
    if package["license"]:
        found["licenses"] = [{"expression": package["license"].replace("/", " OR ")}]
    if checksum := sums.get((package["name"], package["version"])):
        found["hashes"] = [{"alg": "SHA-256", "content": checksum}]
    if package["repository"]:
        found["externalReferences"] = [{"type": "vcs", "url": package["repository"]}]
    return found


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--manifest-path", type=Path, default=Path(__file__).resolve().parent.parent / "Cargo.toml")
    parser.add_argument("--features", help="of an application; otherwise all of them")
    options = parser.parse_args()
    features = ["--features", options.features] if options.features else ["--all-features"]
    data = cargo(options.manifest_path, features)
    lock = tomllib.loads((Path(data["workspace_root"]) / "Cargo.lock").read_text())
    sums = {(entry["name"], entry["version"]): entry["checksum"] for entry in lock["package"] if "checksum" in entry}
    packages = {package["id"]: package for package in data["packages"]}
    needs = {node["id"]: sorted({link["pkg"] for link in node["deps"]
                                 if any(kind["kind"] != "dev" for kind in link["dep_kinds"])})
             for node in data["resolve"]["nodes"]}
    # An example or a test of the workspace is no part of what is delivered.
    own = [identity for identity in data["workspace_members"] if packages[identity]["publish"] != []]
    own = own or data["workspace_members"]
    used, waiting = set(), list(own)
    while waiting:
        identity = waiting.pop()
        if identity not in used:
            used.add(identity)
            waiting.extend(needs[identity])
    parts = sorted((packages[identity] for identity in used), key=lambda package: (package["name"], package["version"]))
    first = packages[own[0]]
    name = "scafra" if len(own) > 1 else first["name"]
    whole = {"type": "framework" if len(own) > 1 else "application", "bom-ref": f"{name}-{first['version']}",
             "name": name, "version": first["version"]}
    content = {
        "components": [component(package, sums) for package in parts],
        "dependencies": [{"ref": whole["bom-ref"], "dependsOn": sorted(reference(packages[identity]) for identity in own)}]
        + [{"ref": reference(package), "dependsOn": sorted(reference(packages[identity]) for identity in needs[package["id"]])}
           for package in parts],
    }
    serial = uuid.uuid5(uuid.NAMESPACE_URL, json.dumps(content, sort_keys=True))
    json.dump({"bomFormat": "CycloneDX", "specVersion": "1.6", "serialNumber": f"urn:uuid:{serial}", "version": 1,
               "metadata": {"component": whole}, **content}, sys.stdout, indent=1)
    print()


main()
