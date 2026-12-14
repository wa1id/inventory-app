#!/usr/bin/env bash
# Downloads the pinned pdfium build the label renderer (crates/render) loads,
# checks its SHA-256 and prints the path of libpdfium.so:
#
#   scripts/fetch-pdfium.sh            download once, print the library path
#   scripts/fetch-pdfium.sh --path     print the path only (no download; exit 1 if missing)
#
# The library goes to ~/.cache/thuis/pdfium/<version>/lib/libpdfium.so
# (THUIS_PDFIUM_CACHE overrides ~/.cache/thuis/pdfium). The render tests find
# it there, or through THUIS_TEST_PDFIUM_LIBRARY:
#
#   export THUIS_TEST_PDFIUM_LIBRARY="$(scripts/fetch-pdfium.sh)"
#
# Source: https://github.com/bblanchon/pdfium-binaries, the glibc build for
# linux-x64 (the runtime image is distroless cc-debian13: glibc). The same
# version and checksum are pinned in deploy/docker/Dockerfile (ARG
# PDFIUM_VERSION, PDFIUM_SHA256); change both together, and the
# pdfium-render feature (`pdfium_<version>`) in crates/render/Cargo.toml when
# the API version moves. The checksum is the release asset's SHA-256 as
# GitHub lists it (`gh release view chromium/<version> -R
# bblanchon/pdfium-binaries --json assets`), checked again after download.
set -euo pipefail

PDFIUM_VERSION=8179
PDFIUM_SHA256=b4766a6bf2856efbcc6c3cc7d6ae9022bdc6bb36ddc1acdd92d1f1873f773f4b
PDFIUM_URL="https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F${PDFIUM_VERSION}/pdfium-linux-x64.tgz"

cache="${THUIS_PDFIUM_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/thuis/pdfium}"
dest="$cache/$PDFIUM_VERSION"
lib="$dest/lib/libpdfium.so"

if [[ "${1:-}" == "--path" ]]; then
    echo "$lib"
    [[ -f "$lib" ]]
    exit
fi

if [[ -f "$lib" ]]; then
    echo "$lib"
    exit 0
fi

case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) ;;
    *)
        echo "fetch-pdfium.sh: only linux-x64 is pinned; set THUIS_TEST_PDFIUM_LIBRARY to a libpdfium yourself" >&2
        exit 1
        ;;
esac

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
echo "fetch-pdfium.sh: downloading pdfium chromium/$PDFIUM_VERSION" >&2
curl --fail --silent --show-error --location --retry 3 --max-time 300 \
    --output "$tmp/pdfium.tgz" "$PDFIUM_URL"
echo "$PDFIUM_SHA256  $tmp/pdfium.tgz" | sha256sum --check --quiet --strict -

mkdir "$tmp/unpacked"
tar -xzf "$tmp/pdfium.tgz" -C "$tmp/unpacked" --no-same-owner --no-same-permissions \
    lib/libpdfium.so LICENSE VERSION
mkdir -p "$dest/lib"
install -m 0644 "$tmp/unpacked/LICENSE" "$dest/LICENSE"
install -m 0644 "$tmp/unpacked/VERSION" "$dest/VERSION"
# Last, so an interrupted download never leaves a library behind.
install -m 0644 "$tmp/unpacked/lib/libpdfium.so" "$lib.part"
mv "$lib.part" "$lib"
echo "$lib"
