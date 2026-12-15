#!/usr/bin/env bash
# Regenerates the Thuis API client (docs/thuis/api-client.md):
#
#   native-ios/scripts/openapi/generate.sh                    Swift from the checked-in openapi/thuis.json
#   native-ios/scripts/openapi/generate.sh --thuis <binary>   first refresh thuis.json from `<binary> openapi`
#   native-ios/scripts/openapi/generate.sh --spec <raw.json>  first refresh thuis.json from a saved document
#
# 1. (with --thuis or --spec) prepare.mjs writes openapi/thuis.json on this machine (Node), and
#    openapi/thuis.source records what it was made from (the document's SHA-256, and for --thuis
#    the binary's time and the backend commit it was built from, "+ uncommitted" when its
#    checkout had changes), so a stale client is easy to spot;
# 2. scripts/mac.sh shell syncs this checkout to the Mac and runs swift-openapi-generator there
#    (pinned in scripts/openapi/Package.swift), into Packages/InventoryKit/Sources/ThuisAPI/Generated;
# 3. the generated files are copied back here, and outputs.mjs lists their operation outputs for
#    AppCore (`.value { }`). Commit thuis.json, Generated/ and that list together.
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
source_note=""
case "${1:-}" in
  --thuis)
    bin="${2:?--thuis needs the path of the thuis binary}"
    raw="$(mktemp)"
    trap 'rm -f "$raw"' EXIT
    "$bin" openapi >"$raw"
    repo="$(git -C "$(dirname "$bin")" rev-parse --show-toplevel 2>/dev/null || true)"
    commit="unknown"
    if [ -n "$repo" ]; then
      commit="$(git -C "$repo" log -1 --format=%h -- backend)"
      if [ -n "$(git -C "$repo" status --porcelain -- backend 2>/dev/null)" ]; then commit="$commit + uncommitted backend changes"; fi
    else
      # An exported copy (the shared dev server's, dev-loop.md) names its commit in a COMMIT file
      # above its backend/ folder.
      dir="$(cd "$(dirname "$bin")" && pwd)"
      while [ "$dir" != "/" ]; do
        if [ -f "$dir/COMMIT" ]; then commit="$(head -c 40 "$dir/COMMIT" | tr -d '[:space:]') (exported)"; break; fi
        dir="$(dirname "$dir")"
      done
    fi
    source_note="thuis binary $bin, built $(date -r "$bin" '+%Y-%m-%d %H:%M %z'), backend at $commit"
    ;;
  --spec)
    raw="${2:?--spec needs a file}"
    source_note="saved document $(basename "$raw")"
    ;;
  "") ;;
  *) sed -n '2,15p' "${BASH_SOURCE[0]}"; exit 2 ;;
esac
if [ -n "$raw" ]; then
  node "$NATIVE_DIR/scripts/openapi/prepare.mjs" "$raw" --out "$NATIVE_DIR/openapi/thuis.json"
  {
    echo "# What openapi/thuis.json was made from (scripts/openapi/generate.sh writes this file)."
    echo "made: $(date '+%Y-%m-%d %H:%M %z')"
    echo "from: $source_note"
    echo "document sha256: $(sha256sum "$raw" | cut -d' ' -f1)"
  } >"$NATIVE_DIR/openapi/thuis.source"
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
# AppCore's list of the outputs that have `.value { }` (Sources/AppCore/API/OperationOutput.swift).
node "$NATIVE_DIR/scripts/openapi/outputs.mjs"
echo "[openapi] done: commit openapi/thuis.json, $GENERATED and AppCore/API/ThuisOperationOutputs.generated.swift together"
