#!/usr/bin/env bash
# Packages target/release/bundle/Celer.app into dist/Celer.zip and generates
# dist/latest.json for GitHub Releases and the in-app updater.
#
# Required env vars:
#   CELER_CHANNEL  "dev" or "stable"
#   CELER_BUILD    integer build number (e.g. GITHUB_RUN_NUMBER)
#   CELER_COMMIT   git commit SHA (truncated to 7 chars in latest.json)
#   TAG           release tag ("dev" or "vX.Y.Z")
# Optional env vars:
#   CELER_VERSION  display version (defaults to Cargo.toml version, or
#                 "<version>-dev.<build>" for the dev channel)
set -euo pipefail
cd "$(dirname "$0")/.."

: "${CELER_CHANNEL:?CELER_CHANNEL must be set (dev or stable)}"
: "${CELER_BUILD:?CELER_BUILD must be set (integer build number)}"
: "${CELER_COMMIT:?CELER_COMMIT must be set (git commit SHA)}"
: "${TAG:?TAG must be set (e.g. dev or v0.2.0)}"

case "$CELER_CHANNEL" in
  dev|stable) ;;
  *)
    echo "error: CELER_CHANNEL must be 'dev' or 'stable', got '$CELER_CHANNEL'" >&2
    exit 1
    ;;
esac

if ! [[ "$CELER_BUILD" =~ ^[0-9]+$ ]]; then
  echo "error: CELER_BUILD must be a non-negative integer, got '$CELER_BUILD'" >&2
  exit 1
fi

if [ -z "${CELER_VERSION:-}" ]; then
  CARGO_VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
  if [ "$CELER_CHANNEL" = "dev" ]; then
    CELER_VERSION="${CARGO_VERSION}-dev.${CELER_BUILD}"
  else
    CELER_VERSION="${CARGO_VERSION}"
  fi
fi

APP="target/release/bundle/Celer.app"
if [ ! -d "$APP" ]; then
  echo "error: app bundle not found at $APP (run scripts/bundle.sh first)" >&2
  exit 1
fi

mkdir -p dist
rm -f dist/Celer.zip dist/latest.json

ditto -c -k --keepParent "$APP" dist/Celer.zip

SHA256=$(shasum -a 256 dist/Celer.zip | awk '{print $1}' | tr '[:upper:]' '[:lower:]')
COMMIT_SHORT="${CELER_COMMIT:0:7}"
URL="https://github.com/wkkny/celer/releases/download/${TAG}/Celer.zip"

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
' "$CELER_CHANNEL" "$CELER_VERSION" "$CELER_BUILD" "$COMMIT_SHORT" "$URL" "$SHA256" > dist/latest.json

echo "Packaged dist/Celer.zip and dist/latest.json"
