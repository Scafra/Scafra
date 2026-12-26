#!/usr/bin/env bash
# Finds changes in the public API that would break an application, compared with
# the last release or with the folder of another version.
#
#     cargo install cargo-semver-checks
#     scripts/check-semver.sh [folder of the older version]
#
# It asks for a minor version, because Scafra breaks nothing in 2.x.
set -euo pipefail
cd "$(dirname "$0")/.."

if [ $# -gt 0 ]; then
    older=(--baseline-root "$1")
elif tag=$(git describe --tags --abbrev=0 --match 'v2.*' 2>/dev/null); then
    older=(--baseline-rev "$tag")
else
    echo "nothing to compare with before the first release of 2.x"
    exit 0
fi
# The command has no API, and what a macro accepts cannot be compared. The
# examples and the projects in `tests` show whether macros still accept it.
cargo semver-checks "${older[@]}" --release-type minor --workspace \
    --exclude scafra-cli --exclude scafra-macros
