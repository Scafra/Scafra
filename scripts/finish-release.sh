#!/usr/bin/env bash
# Starts the publish run of the newest release tag again when some of its
# crates are not on crates.io and the run has stopped. Run hourly by
# .github/workflows/finish-release.yml; DRY_RUN=1 only says what it would do.
set -euo pipefail
cd "$(dirname "$0")/.."

tag="$(git tag --list 'v*' --sort=-v:refname | head -n 1)"
if [[ -z "$tag" ]]; then
    echo "No release tag"
    exit 0
fi
version="${tag#v}"
commit="$(git rev-list -n 1 "$tag")"

# The crates of that release, in the list of its own publish workflow.
mapfile -t packages < <(git show "$tag:.github/workflows/publish.yml" | python3 -c '
import re, sys
print("\n".join(re.findall(r"packages=\(\s*(.*?)\s*\)", sys.stdin.read(), re.DOTALL)[0].split()))
')

missing=()
for package in "${packages[@]}"; do
    status="$(curl --silent --output /dev/null --write-out '%{http_code}' \
        --user-agent 'scafra-release-check' "https://crates.io/api/v1/crates/$package/$version")"
    if [[ "$status" != 200 ]]; then
        missing+=("$package")
    fi
    # crates.io asks automated clients for at most one request a second.
    sleep 1
done
if ((${#missing[@]} == 0)); then
    echo "All ${#packages[@]} crates of $tag are on crates.io"
    exit 0
fi
echo "${#missing[@]} of ${#packages[@]} crates of $tag are not on crates.io: ${missing[*]}"

# The newest publish run for this very commit: the tag may have been moved.
run="$(gh run list --workflow publish.yml --branch "$tag" --limit 20 \
    --json databaseId,headSha,status,conclusion \
    --jq "[.[] | select(.headSha == \"$commit\")][0] // empty")"
if [[ -z "$run" ]]; then
    echo "There is no publish run for $tag at $commit; push the tag again to start one"
    exit 0
fi
id="$(jq -r .databaseId <<<"$run")"
status="$(jq -r .status <<<"$run")"
conclusion="$(jq -r .conclusion <<<"$run")"
if [[ "$status" != completed ]]; then
    echo "Publish run $id is still going ($status)"
    exit 0
fi
if [[ "$conclusion" == success ]]; then
    echo "Publish run $id passed; crates.io may not show everything yet"
    exit 0
fi
echo "Publish run $id stopped ($conclusion); starting it again"
if [[ "${DRY_RUN:-}" == 1 ]]; then
    echo "DRY_RUN: gh run rerun $id --failed"
else
    gh run rerun "$id" --failed
fi
