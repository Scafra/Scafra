#!/usr/bin/env bash
# The pages of `scafra new --frontend` compile, and the client in the template
# is the one that `scafra openapi client` writes. Needs Node and npm.
set -euo pipefail
repository="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
scafra="${CHECK_CLI:-}"
if [ -z "$scafra" ]; then
    (cd "$repository" && cargo build --quiet -p scafra-cli)
    scafra="$repository/target/debug/scafra"
fi
cd "$work"
for kind in react vue; do
    "$scafra" new "$kind-app" --frontend "$kind" >/dev/null
    (cd "$kind-app/frontend" && npm install --no-audit --no-fund --silent && npm run --silent build)
done
cd react-app
[ -z "${CARGO_LOCK:-}" ] || cp "$CARGO_LOCK" Cargo.lock
"$scafra" openapi client --output new.ts
diff frontend/src/api.ts new.ts || {
    echo "Copy the new client to crates/scafra-cli/templates/frontend/api.ts, with {{NAME}} for the name." >&2
    exit 1
}
echo "both frontends compile, and the client is up to date"
