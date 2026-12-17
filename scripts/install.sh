#!/bin/sh
# Keep all changes scoped to the installer, including when piped to sh.
install_qpilot() (
    set -eu
    case "$(uname -s)-$(uname -m)" in
        Linux-x86_64) target=x86_64-unknown-linux-gnu ;;
        Darwin-arm64) target=aarch64-apple-darwin ;;
        Darwin-x86_64) target=x86_64-apple-darwin ;;
        *) echo 'Unsupported platform. Use cargo install instead.' >&2; exit 1 ;;
    esac
    archive="qpilot-$target.tar.gz"
    # Resolve Latest once, so a release rollover cannot mix checksums and archives.
    releases=https://github.com/TaiAiAc/quiteer-pilot/releases
    tag=${QPILOT_RELEASE_TAG:-}
    if [ -z "${QPILOT_RELEASE_DIR:-}" ]; then
        if [ -z "$tag" ]; then
            url=$(curl -fsS --proto '=https' -o /dev/null -w '%{redirect_url}' "$releases/latest/download/SHA256SUMS.txt")
            tag=${url%/SHA256SUMS.txt}
            tag=${tag##*/}
        fi
        if ! printf '%s\n' "$tag" | grep -Eq '^v?[0-9]+\.[0-9]+\.[0-9]+$'; then
            echo 'Invalid release tag' >&2
            exit 1
        fi
        base="$releases/download/$tag"
    fi
    dest=${QPILOT_INSTALL_DIR:-"$HOME/.local/bin"}
    tmp=$(mktemp -d "${TMPDIR:-/tmp}/qpilot.XXXXXXXX")
    staged=
    trap 'rm -rf "$tmp"; if [ -n "$staged" ]; then rm -f "$staged"; fi' EXIT
    for file in SHA256SUMS.txt "$archive"; do
        if [ -n "${QPILOT_RELEASE_DIR:-}" ]; then
            cp "$QPILOT_RELEASE_DIR/$file" "$tmp/$file"
        else
            curl -fsSL --proto '=https' --proto-redir '=https' "$base/$file" -o "$tmp/$file"
        fi
    done
    expected=$(awk -v name="$archive" '$2 == name {print $1}' "$tmp/SHA256SUMS.txt")
    if command -v sha256sum >/dev/null; then
        digest=$(sha256sum "$tmp/$archive")
    else
        digest=$(shasum -a 256 "$tmp/$archive")
    fi
    if [ -z "$expected" ] || [ "${digest%% *}" != "$expected" ]; then
        echo 'qpilot SHA-256 verification failed' >&2
        exit 1
    fi
    mkdir -p "$dest"
    staged=$(mktemp "$dest/.qpilot.XXXXXXXX")
    tar -xOzf "$tmp/$archive" qpilot > "$staged"
    test -s "$staged"
    chmod 755 "$staged"
    if [ -n "$tag" ] && [ "$("$staged" --version)" != "quiteer-pilot ${tag#v}" ]; then
        echo "qpilot version does not match $tag" >&2
        exit 1
    fi
    mv -f "$staged" "$dest/qpilot"
    staged=
    printf 'Installed %s/qpilot\n' "$dest"
    case ":$PATH:" in
        *":$dest:"*) ;;
        *) printf 'Add this to your shell profile: export PATH="%s:$PATH"\n' "$dest" ;;
    esac
)
install_qpilot
