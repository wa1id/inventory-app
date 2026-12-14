#!/usr/bin/env bash
# Regenerates the Thuis API client (docs/thuis/api-client.md):
#
#   native-ios/scripts/openapi/generate.sh                    Swift from the checked-in openapi/thuis.json
#   native-ios/scripts/openapi/generate.sh --thuis <binary>   first refresh thuis.json from `<binary> openapi`
#   native-ios/scripts/openapi/generate.sh --spec <raw.json>  first refresh thuis.json from a saved document
#
# 1. (with --thuis or --spec) prepare.mjs writes openapi/thuis.json on this machine (Node);
# 2. scripts/mac.sh shell syncs this checkout to the Mac and runs swift-openapi-generator there
#    (pinned in scripts/openapi/Package.swift), into Packages/InventoryKit/Sources/ThuisAPI/Generated;
# 3. the generated files are copied back here. Commit thuis.json and Generated/ together.
#
# Reads the server's document only; never starts or changes the server. A worktree may use the
# main checkout's binary read-only: --thuis /home/walid/inventory-app/backend/target/debug/thuis.
set -euo pipefail

NATIVE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
MAC_HOST="${MAC_HOST:-macbook-pro-2}"
KEY="$(printf '%s' "$NATIVE_DIR" | sha1sum | cut -c1-10)"
REMOTE_NATIVE="inventory-native/$KEY/native-ios"
GENERATED="Packages/InventoryKit/Sources/ThuisAPI/Generated"

raw=""
case "${1:-}" in
  --thuis)
    bin="${2:?--thuis needs the path of the thuis binary}"
    raw="$(mktemp)"
    trap 'rm -f "$raw"' EXIT
    "$bin" openapi >"$raw"
    ;;
  --spec)
    raw="${2:?--spec needs a file}"
    ;;
  "") ;;
  *) sed -n '2,15p' "${BASH_SOURCE[0]}"; exit 2 ;;
esac
if [ -n "$raw" ]; then
  node "$NATIVE_DIR/scripts/openapi/prepare.mjs" "$raw" --out "$NATIVE_DIR/openapi/thuis.json"
fi

echo "[openapi] generating on $MAC_HOST"
"$NATIVE_DIR/scripts/mac.sh" shell "rm -rf $GENERATED && mkdir -p $GENERATED && \
  swift run --package-path scripts/openapi --scratch-path ~/inventory-native/$KEY/openapi-build \
    swift-openapi-generator generate openapi/thuis.json \
    --config openapi/openapi-generator-config.yaml \
    --output-directory $GENERATED 2>&1 | { grep -vE '^(\[[0-9]+ ?/ ?[0-9]+\]|Building|Compiling|Fetching|Computing|Computed|Fetched|Creating|Working copy|Build of product|Build complete)' || true; } | tail -40"

mkdir -p "$NATIVE_DIR/$GENERATED"
rm -f "$NATIVE_DIR/$GENERATED"/*.swift
scp -q "$MAC_HOST:$REMOTE_NATIVE/$GENERATED/*.swift" \
  "$NATIVE_DIR/$GENERATED/"
wc -l "$NATIVE_DIR/$GENERATED"/*.swift
echo "[openapi] done: commit openapi/thuis.json and $GENERATED together"
