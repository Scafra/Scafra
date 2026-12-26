#!/usr/bin/env bash
# What a developer sees in an editor: the YAML language server of VS Code with
# the schema of an application, and rust-analyzer on the code of the guide.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

cd "$root/tests/guide"
cargo run --quiet --manifest-path "$root/crates/scafra-cli/Cargo.toml" -- \
  config schema --output "$work/scafra.schema.json"

cd "$work"
npm init -y >/dev/null
npm install --silent yaml-language-server@1 vscode-jsonrpc@8
node "$root/scripts/editor/yaml.cjs" "$work"

# A mistake that only rust-analyzer sees is a red line in every project.
cd "$root/tests/guide"
rust-analyzer diagnostics . 2>/dev/null | tr '\r\b' '\n\n' |
  grep -E 'crate guide,.* Error ' | sort -u >"$work/errors" || true
# `#[derive(Template)]` of Askama, which is not Scafra's to change.
known="$(grep -c 'src/pages.rs.*E0282' "$work/errors" || true)"
if [ "$(wc -l <"$work/errors")" -ne "$known" ]; then
  cat "$work/errors"
  exit 1
fi
echo "rust-analyzer finds no mistakes in the code of the guide"
