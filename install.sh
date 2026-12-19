#!/bin/sh
# Installs the latest ghh release into ~/.local/bin, without root.
#
#   curl -fsSL https://raw.githubusercontent.com/ariva/tools-ghh/main/install.sh | sh
#
#   GHH_INSTALL_DIR    the folder the binary goes into (default ~/.local/bin)
#   GHH_INSTALL_BASE   where the release files are read from (the test of this
#                      script points it at a folder: file:///…)
set -eu

# All of it in a function, called on the last line: a download that broke
# off half way runs nothing.
main() {
    base=${GHH_INSTALL_BASE:-https://github.com/ariva/tools-ghh/releases/latest/download}
    dir=${GHH_INSTALL_DIR:-$HOME/.local/bin}
    os=$(uname -s)
    arch=$(uname -m)
    case "$os-$arch" in
    Linux-x86_64) target=x86_64-unknown-linux-musl ;;
    Linux-aarch64 | Linux-arm64) target=aarch64-unknown-linux-musl ;;
    Darwin-arm64) target=aarch64-apple-darwin ;;
    Darwin-x86_64) target=x86_64-apple-darwin ;;
    *)
        echo "ghh: no ready binary for $arch $os." >&2
        echo "With Rust installed:  cargo install --git https://github.com/ariva/tools-ghh tool-ghh --locked" >&2
        exit 1
        ;;
    esac

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    cd "$tmp"

    # The list of checksums names the files of the release, so it also
    # tells the version: no call to the GitHub API, which limits callers.
    curl -fsSL -o SHA256SUMS "$base/SHA256SUMS"
    line=$(grep "  ghh-.*-$target\.tar\.gz\$" SHA256SUMS) || {
        echo "ghh: the latest release has no binary for $arch $os." >&2
        exit 1
    }
    file=${line##* }
    name=${file%.tar.gz}
    version=${name#ghh-}
    version=${version%"-$target"}
    echo "ghh $version for $arch $os"

    echo "  downloading  $file"
    curl -fsSL -o "$file" "$base/$file"
    if command -v sha256sum >/dev/null; then
        echo "$line" | sha256sum -c - >/dev/null
    else
        echo "$line" | shasum -a 256 -c - >/dev/null
    fi || {
        echo "ghh: the checksum of $file is wrong; nothing was installed." >&2
        exit 1
    }
    echo "  checksum     ok"

    tar -xzf "$file"
    mkdir -p "$dir"
    # Moved into place under its final name: a ghh that is running keeps
    # its old file, and no half-written binary is ever on the PATH.
    cp "$name/ghh" "$dir/.ghh.new"
    chmod 755 "$dir/.ghh.new"
    mv -f "$dir/.ghh.new" "$dir/ghh"
    echo "  installed    $dir/ghh"

    case ":$PATH:" in
    *":$dir:"*) ;;
    *)
        echo
        echo "$dir is not on your PATH. Add this line to your shell's start file (~/.bashrc, ~/.zshrc):"
        echo "  export PATH=\"$dir:\$PATH\""
        ;;
    esac
    command -v git >/dev/null || {
        echo
        echo "ghh needs git, and none is on your PATH."
    }
    echo
    echo "Start it in a repository:  ghh"
}

main
