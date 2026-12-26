#!/usr/bin/env bash
# Fails when the tests run less than 85 % of the lines of the core, the data
# layer or the security.
#
#     scripts/coverage.sh [least]
#
# Needs cargo-llvm-cov, and for the databases SCAFRA_TEST_DATABASE_URL and
# SCAFRA_TEST_MYSQL_URL, and Docker for Keycloak. The applications in `tests/` count too: what a real
# application does is a better test than a call of one function.
set -euo pipefail
cd "$(dirname "$0")/.."
least=${1:-85}
export CARGO_INCREMENTAL=0

apps=(shop portal toolbox office company guide extensions partners operations keycloak)
export CARGO_TARGET_DIR=$PWD/target/coverage
source <(cargo llvm-cov show-env --sh)
# They are workspaces of their own, which cargo-llvm-cov does not know.
export __CARGO_LLVM_COV_RUSTC_WRAPPER_CRATE_NAMES+=$(printf ',%s' "${apps[@]}")
rm -f "$CARGO_TARGET_DIR"/*.profraw

cargo test --locked --all-features --tests -p scafra-core -p scafra-build -p scafra-macros \
    -p scafra-security -p scafra-session -p scafra-keys -p scafra-security-oidc -p scafra-data -p scafra-web -p scafra
cargo test --locked -p scafra --features postgres,mysql,sqlite,chrono,jobs --test databases --test tenants -- --include-ignored
for app in "${apps[@]}"; do
    cargo test --manifest-path "tests/$app/Cargo.toml" --locked
done

tools=$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin
"$tools/llvm-profdata" merge -sparse "$CARGO_TARGET_DIR"/*.profraw -o "$CARGO_TARGET_DIR/all.profdata"
# Cargo 1.101 keeps the programs in build/<package>/<hash>/out, and older ones in deps.
mapfile -t objects < <(find "$CARGO_TARGET_DIR/debug" -type f -executable \( -path '*/deps/*' -o -path '*/out/*' \) \
    ! -name '*.so' ! -name 'build[-_]script*' -printf '-object\n%p\n')
"$tools/llvm-cov" export -summary-only -instr-profile "$CARGO_TARGET_DIR/all.profdata" \
    -ignore-filename-regex '(registry|rustc|/tests/)' "${objects[@]}" > "$CARGO_TARGET_DIR/coverage.json"
LEAST=$least python3 - "$CARGO_TARGET_DIR/coverage.json" <<'PYTHON'
import json
import os
import sys

least, wrong = float(os.environ["LEAST"]), False
files = json.load(open(sys.argv[1]))["data"][0]["files"]
for name in ("core", "data", "security", "session", "keys", "security-oidc"):
    found = [(file["filename"].rsplit("/src/", 1)[1], file["summary"]["lines"])
             for file in files if f"/scafra-{name}/src/" in file["filename"]]
    share = 100 * sum(lines["covered"] for _, lines in found) / max(1, sum(lines["count"] for _, lines in found))
    print(f"scafra-{name:14} {share:5.1f} %")
    for file, lines in sorted(found, key=lambda one: one[1]["covered"] - one[1]["count"])[:4]:
        print(f"    {file:24} {lines['percent']:5.1f} %, {lines['count'] - lines['covered']} lines left")
    wrong |= share < least
if wrong:
    sys.exit(f"less than {least:.0f} % is tested")
PYTHON
