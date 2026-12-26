#!/usr/bin/env bash
# Fails when a set of features brings more packages into an application than it
# may. Each of them is something that can have a weakness and takes time to
# build, so raise a number only with a reason in the same change.
set -euo pipefail
cd "$(dirname "$0")/.."

wrong=0
while read -r features most; do
    # CI colours `(*)` with CARGO_TERM_COLOR=always, and sed would no longer find it.
    count=$(cargo tree --color never --locked -p scafra --no-default-features --features "$features" -e normal,build \
        --target x86_64-unknown-linux-gnu --prefix none | sed 's/ (\*)$//; s/ (proc-macro)$//' | sort -u | wc -l)
    printf '%-22s %4d of at most %d\n' "$features" "$count" "$most"
    [ "$count" -le "$most" ] || wrong=1
done <<'LIMITS'
worker 70
web 142
web,sqlite 212
web,security 143
standard 191
starter-api 243
LIMITS
[ "$wrong" = 0 ] || { echo "more packages than an application may have" >&2; exit 1; }
