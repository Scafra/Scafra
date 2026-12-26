#!/bin/sh
# Installs the command `scafra` on Linux and macOS:
#
#     curl -fsSL https://raw.githubusercontent.com/Scafra/Scafra/main/scripts/install.sh | sh
#
# SCAFRA_VERSION chooses a version, such as v2.0.0, and SCAFRA_HOME a folder
# instead of ~/.scafra/bin. Nothing is installed when the sum does not fit.
set -eu

fail() { echo "scafra: $*" >&2; exit 1; }

# In a function, so that half a download does nothing.
main() {
    case "$(uname -s)" in
        Linux) system=unknown-linux-musl ;;
        Darwin) system=apple-darwin ;;
        *) fail "there is no finished command for $(uname -s); use cargo install scafra-cli" ;;
    esac
    case "$(uname -m)" in
        x86_64 | amd64) machine=x86_64 ;;
        aarch64 | arm64) machine=aarch64 ;;
        *) fail "there is no finished command for $(uname -m); use cargo install scafra-cli" ;;
    esac
    releases=${SCAFRA_RELEASES:-https://github.com/Scafra/Scafra/releases}
    if [ -n "${SCAFRA_VERSION:-}" ]; then
        from=$releases/download/$SCAFRA_VERSION
    else
        from=$releases/latest/download
    fi
    file=scafra-$machine-$system.tar.gz
    to=${SCAFRA_HOME:-$HOME/.scafra/bin}

    folder=$(mktemp -d)
    trap 'rm -rf "$folder"' EXIT
    curl -fsSL -o "$folder/$file" "$from/$file" || fail "could not download $from/$file"
    curl -fsSL -o "$folder/$file.sha256" "$from/$file.sha256" || fail "could not download the sum of $file"
    cd "$folder"
    if command -v sha256sum >/dev/null; then
        sha256sum -c "$file.sha256" >/dev/null 2>&1 || fail "the sum of $file is wrong"
    else
        shasum -a 256 -c "$file.sha256" >/dev/null 2>&1 || fail "the sum of $file is wrong"
    fi
    tar -xzf "$file"
    mkdir -p "$to"
    # A rename also works while the old command runs.
    mv scafra "$to/scafra.new"
    chmod 755 "$to/scafra.new"
    mv "$to/scafra.new" "$to/scafra"
    echo "installed $("$to/scafra" --version) in $to"
    case ":$PATH:" in
        *":$to:"*) ;;
        *) echo "add it to your PATH: export PATH=\"$to:\$PATH\"" ;;
    esac
    command -v cargo >/dev/null || echo "Scafra needs Rust too: https://rustup.rs"
}

main
