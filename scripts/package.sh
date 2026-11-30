#!/usr/bin/env bash
# Packages target/release/bundle/WPUI.app into dist/WPUI.zip and generates
# dist/latest.json for GitHub Releases and the in-app updater.
#
# Required env vars:
#   WPUI_CHANNEL  "dev" or "stable"
#   WPUI_BUILD    integer build number (e.g. GITHUB_RUN_NUMBER)
#   WPUI_COMMIT   git commit SHA (truncated to 7 chars in latest.json)
#   TAG           release tag ("dev" or "vX.Y.Z")
# Optional env vars:
#   WPUI_VERSION  display version (defaults to Cargo.toml version, or
#                 "<version>-dev.<build>" for the dev channel)
set -euo pipefail
cd "$(dirname "$0")/.."

: "${WPUI_CHANNEL:?WPUI_CHANNEL must be set (dev or stable)}"
: "${WPUI_BUILD:?WPUI_BUILD must be set (integer build number)}"
: "${WPUI_COMMIT:?WPUI_COMMIT must be set (git commit SHA)}"
: "${TAG:?TAG must be set (e.g. dev or v0.2.0)}"

case "$WPUI_CHANNEL" in
  dev|stable) ;;
  *)
    echo "error: WPUI_CHANNEL must be 'dev' or 'stable', got '$WPUI_CHANNEL'" >&2
    exit 1
    ;;
esac

if ! [[ "$WPUI_BUILD" =~ ^[0-9]+$ ]]; then
  echo "error: WPUI_BUILD must be a non-negative integer, got '$WPUI_BUILD'" >&2
  exit 1
fi

if [ -z "${WPUI_VERSION:-}" ]; then
  CARGO_VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
  if [ "$WPUI_CHANNEL" = "dev" ]; then
    WPUI_VERSION="${CARGO_VERSION}-dev.${WPUI_BUILD}"
  else
    WPUI_VERSION="${CARGO_VERSION}"
  fi
fi

APP="target/release/bundle/WPUI.app"
if [ ! -d "$APP" ]; then
  echo "error: app bundle not found at $APP (run scripts/bundle.sh first)" >&2
  exit 1
fi

mkdir -p dist
rm -f dist/WPUI.zip dist/latest.json

ditto -c -k --keepParent "$APP" dist/WPUI.zip

SHA256=$(shasum -a 256 dist/WPUI.zip | awk '{print $1}' | tr '[:upper:]' '[:lower:]')
COMMIT_SHORT="${WPUI_COMMIT:0:7}"
URL="https://github.com/wkkny/wpui/releases/download/${TAG}/WPUI.zip"

python3 -c '
import json, sys

manifest = {
    "channel": sys.argv[1],
    "version": sys.argv[2],
    "build": int(sys.argv[3]),
    "commit": sys.argv[4],
    "url": sys.argv[5],
    "sha256": sys.argv[6],
}
print(json.dumps(manifest, indent=2))
' "$WPUI_CHANNEL" "$WPUI_VERSION" "$WPUI_BUILD" "$COMMIT_SHORT" "$URL" "$SHA256" > dist/latest.json

echo "Packaged dist/WPUI.zip and dist/latest.json"
