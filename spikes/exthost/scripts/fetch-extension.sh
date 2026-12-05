#!/usr/bin/env bash
# Usage: fetch-extension.sh <namespace> <name> <dest>
# Downloads the latest .vsix from Open VSX into .cache/ and unpacks its extension/ folder to <dest>.
set -euo pipefail
cd "$(dirname "$0")/../../.."
NS=$1; NAME=$2; DEST=$3
mkdir -p .cache/vsix
META=$(curl -fsSL "https://open-vsx.org/api/$NS/$NAME/latest")
URL=$(printf '%s' "$META" | node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>console.log(JSON.parse(s).files.download))')
VSIX=".cache/vsix/$NS.$NAME.vsix"
curl -fsSL -o "$VSIX" "$URL"
TMP=$(mktemp -d -p .cache)
unzip -q "$VSIX" 'extension/*' -d "$TMP"
rm -rf "$DEST"
mkdir -p "$(dirname "$DEST")"
mv "$TMP/extension" "$DEST"
rm -rf "$TMP"
test -f "$DEST/package.json"
echo "ok $DEST"
