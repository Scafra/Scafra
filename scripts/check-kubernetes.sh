#!/usr/bin/env bash
# What `scafra kubernetes` writes for a new project follows the schemas of
# Kubernetes. Needs `kubeconform`, whose place can be in KUBECONFORM.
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
for kind in web crud fullstack worker; do
    "$scafra" new "$kind-app" --kind "$kind" >/dev/null
    (cd "$kind-app" && "$scafra" kubernetes --image "example.com/$kind:1" --replicas 2 --namespace shop >/dev/null)
    "${KUBECONFORM:-kubeconform}" -strict -summary "$kind-app/kubernetes.yaml"
done
