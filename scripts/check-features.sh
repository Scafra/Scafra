#!/usr/bin/env bash
# Builds every crate with each of its features alone, with none and with all.
#
#     scripts/check-features.sh [crate ...]
#
# Needs cargo-hack, which changes the manifests while it runs: do not build
# anything else in this folder meanwhile. Each project that `scafra add` changes has another set of
# features, so none may need another one without saying so.
set -euo pipefail
cd "$(dirname "$0")/.."

packages=("$@")
if [ ${#packages[@]} -eq 0 ]; then
    mapfile -t packages < <(cargo metadata --no-deps --format-version 1 --locked |
        python3 -c 'import json, sys
for package in json.load(sys.stdin)["packages"]:
    if package["publish"] != [] and package["features"]: print(package["name"])')
fi

for package in "${packages[@]}"; do
    # Whoever uses a database has to choose one, and the build says so.
    case "$package" in
        scafra-data | scafra-data-seaorm) choose=(--features sqlite) ;;
        scafra-admin | scafra-batch | scafra-keys | scafra-messaging | scafra-notifications | scafra-session) choose=(--features scafra/sqlite) ;;
        scafra-ai | scafra-flags) choose=(--features docs) ;;
        scafra | scafra-jobs) choose=(--exclude-features data) ;;
        *) choose=() ;;
    esac
    echo "== $package"
    cargo hack check --quiet --package "$package" --each-feature --no-dev-deps "${choose[@]}"
done
