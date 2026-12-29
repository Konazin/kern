#!/bin/sh
# Installs the latest Kern in ~/.local/bin, without root:
#   curl -fsSL https://raw.githubusercontent.com/Konazin/kern/main/install.sh | sh
set -eu

# Everything is inside a function, so a download cut in half runs nothing.
main() {
    site=https://github.com/Konazin/kern/releases/latest/download
    folder=${KERN_INSTALL:-$HOME/.local/bin}

    case $(uname -s) in
        Linux) system=linux check=sha256sum ;;
        Darwin) system=macos check='shasum -a 256' ;;
        *) fail "this script is for Linux and macOS. On Windows, use install.ps1." ;;
    esac
    case $(uname -m) in
        x86_64 | amd64) file=kern-$system-x86_64 ;;
        aarch64 | arm64) file=kern-$system-aarch64 ;;
        *) fail "there is no ready version for $(uname -m). Build it from the source." ;;
    esac
    command -v curl >/dev/null || fail "curl is missing."

    mkdir -p "$folder"
    # In the same folder, so the last step is a single rename.
    temporary=$(mktemp -d "$folder/.kern-XXXXXX")
    trap 'rm -rf "$temporary"' EXIT
    echo "Downloading $file..."
    curl -fsSL --proto '=https' -o "$temporary/$file" "$site/$file"
    curl -fsSL --proto '=https' -o "$temporary/SHA256SUMS" "$site/SHA256SUMS"
    (cd "$temporary" && grep " [ *]$file\$" SHA256SUMS | $check -c - >/dev/null 2>&1) ||
        fail "the file is not the expected one. Nothing was installed."
    chmod 755 "$temporary/$file"
    mv "$temporary/$file" "$folder/kern"
    echo "Kern is in $folder/kern"

    profile='~/.profile'
    [ $system = linux ] || profile='~/.zprofile' # what zsh reads there
    case ":$PATH:" in
        *":$folder:"*) echo "Open a project folder and run: kern" ;;
        *) echo "Add it to your PATH: echo 'export PATH=\"$folder:\$PATH\"' >> $profile" ;;
    esac
    command -v llama-server >/dev/null ||
        echo "Kern also needs llama-server: https://github.com/ggml-org/llama.cpp/releases"
    [ $system = macos ] || command -v bwrap >/dev/null ||
        echo "Install the package bubblewrap, so that commands can only change the project."
}

fail() {
    echo "kern: $1" >&2
    exit 1
}

main
