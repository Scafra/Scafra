#!/usr/bin/env bash
# Publishes the workspace crates to crates.io in the order of
# .github/workflows/publish.yml, skipping those already published at the
# version. The workflow runs it with a token from trusted publishing. A crate
# that is not yet on crates.io cannot be created that way: its owner runs this
# script once with their own token (`cargo login`), and the workflow takes over
# from the next version.
#
# crates.io limits how fast crates may be published, new crates most of all. On
# such an answer the script waits for the time crates.io gives and tries again.
set -euo pipefail
cd "$(dirname "$0")/.."

version="${RELEASE_VERSION:-$(cargo metadata --no-deps --format-version 1 --locked |
    python3 -c 'import json, sys; print({p["name"]: p["version"] for p in json.load(sys.stdin)["packages"]}["scafra"])')}"

if (($# > 0)); then
    packages=("$@")
else
    mapfile -t packages < <(python3 - <<'EOF'
import re
workflow = open(".github/workflows/publish.yml").read()
print("\n".join(re.findall(r"packages=\(\s*(.*?)\s*\)", workflow, re.DOTALL)[0].split()))
EOF
    )
fi

# `cargo info` is asked from outside the workspace, so that it asks crates.io.
outside="$(mktemp -d)"
trap 'rm -rf "$outside"' EXIT

published() {
    (cd "$outside" && cargo info --registry crates-io "$1@$version" >/dev/null 2>&1)
}

wait_for_index() {
    local package="$1"
    for attempt in {1..18}; do
        if published "$package"; then
            return 0
        fi
        echo "Waiting for $package $version to appear in the crates.io index ($attempt/18)"
        sleep 10
    done
    echo "$package $version did not appear in the crates.io index in time" >&2
    return 1
}

# The features `cargo publish` verifies a crate with, from
# [package.metadata.scafra] verify-features: some crates do not build without
# a database. The published manifest is not changed by them.
verify_features() {
    cargo metadata --no-deps --format-version 1 --locked | python3 -c '
import json, sys
package = next(p for p in json.load(sys.stdin)["packages"] if p["name"] == sys.argv[1])
print(",".join(((package.get("metadata") or {}).get("scafra") or {}).get("verify-features", [])))
' "$1"
}

publish() {
    local package="$1" features log
    features="$(verify_features "$package")"
    log="$outside/$package.log"
    for attempt in {1..60}; do
        if cargo publish --package "$package" --locked --allow-dirty ${features:+--features "$features"} 2>&1 | tee "$log"; then
            return 0
        fi
        if ! grep -q '429 Too Many Requests' "$log"; then
            return 1
        fi
        # crates.io says when: "Please try again after <date>".
        local after until now
        after="$(grep -o 'try again after [^.]*GMT' "$log" | head -n 1 | sed 's/^try again after //')"
        until="$(LC_ALL=C date -d "$after" +%s 2>/dev/null || echo $(($(date +%s) + 600)))"
        now="$(date +%s)"
        echo "crates.io asks to wait until ${after:-in ten minutes} before $package (attempt $attempt)"
        sleep $((until > now ? until - now + 5 : 60))
    done
    echo "$package was still refused after 60 waits" >&2
    return 1
}

for package in "${packages[@]}"; do
    if published "$package"; then
        echo "$package $version is already published; skipping"
        continue
    fi
    echo "Publishing $package $version"
    publish "$package"
    wait_for_index "$package"
done
