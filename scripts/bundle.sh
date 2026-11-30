#!/usr/bin/env bash
# Builds Celer.app: a proper macOS app bundle, so notifications carry Celer's
# name and clicking one opens the chat. Output: target/release/bundle/Celer.app
#
#   scripts/bundle.sh          # build the bundle
#   scripts/bundle.sh --open   # build and launch it
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --release
APP=target/release/bundle/Celer.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/celer "$APP/Contents/MacOS/Celer"

CARGO_VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
SHORT_VERSION="${CELER_VERSION:-$CARGO_VERSION}"
BUNDLE_VERSION="${CELER_BUILD:-$CARGO_VERSION}"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Celer</string>
  <key>CFBundleDisplayName</key><string>Celer</string>
  <key>CFBundleIdentifier</key><string>dev.celer.desktop</string>
  <key>CFBundleExecutable</key><string>Celer</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${SHORT_VERSION}</string>
  <key>CFBundleVersion</key><string>${BUNDLE_VERSION}</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>LSApplicationCategoryType</key><string>public.app-category.social-networking</string>
</dict>
</plist>
PLIST

# App icon from assets/icon.svg, rendered with a transparent background
# (Quick Look thumbnails would paint the corners white).
TMP=$(mktemp -d)
if swift scripts/svg2png.swift assets/icon.svg "$TMP/icon.svg.png" 1024 && [ -f "$TMP/icon.svg.png" ]; then
  SET="$TMP/AppIcon.iconset"; mkdir -p "$SET"
  for s in 16 32 128 256 512; do
    sips -z $s $s "$TMP/icon.svg.png" --out "$SET/icon_${s}x${s}.png" >/dev/null
    sips -z $((s*2)) $((s*2)) "$TMP/icon.svg.png" --out "$SET/icon_${s}x${s}@2x.png" >/dev/null
  done
  iconutil -c icns "$SET" -o "$APP/Contents/Resources/AppIcon.icns" || true
fi
rm -rf "$TMP"

# Ad-hoc signature: enough for notifications on this machine.
codesign --force --deep --sign - "$APP" >/dev/null
echo "Built $APP"

if [ "${1:-}" = "--open" ]; then
  open "$APP"
fi
