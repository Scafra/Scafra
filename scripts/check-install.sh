#!/usr/bin/env bash
# Builds the command as a release does, and installs it from a local copy of the
# release. A file that was changed on the way must not be installed.
#
#     rustup target add x86_64-unknown-linux-musl
#     scripts/check-install.sh
set -euo pipefail
cd "$(dirname "$0")/.."

target=$(uname -m)-unknown-linux-musl
cargo build --release --locked -p scafra-cli --target "$target"
built=${CARGO_TARGET_DIR:-target}/$target/release
folder=$(mktemp -d)
trap 'rm -rf "$folder"' EXIT
release=$folder/release/latest/download
mkdir -p "$release"
file=scafra-$target.tar.gz
tar -czf "$release/$file" -C "$built" scafra
(cd "$release" && sha256sum "$file" > "$file.sha256")

export SCAFRA_RELEASES=file://$folder/release SCAFRA_HOME=$folder/bin
sh scripts/install.sh
sh scripts/install.sh > /dev/null # again, over the old one
"$folder/bin/scafra" --version
if ldd "$folder/bin/scafra" 2>/dev/null | grep -q '=>'; then
    echo "the command needs libraries of the system" >&2
    exit 1
fi

rm -r "${folder:?}/bin"
echo x >> "$release/$file"
if sh scripts/install.sh 2> "$folder/said"; then
    echo "a changed file was installed" >&2
    exit 1
fi
grep -q "the sum of $file is wrong" "$folder/said"
[ ! -e "$folder/bin" ]
echo "the command can be installed, and a changed file cannot"
