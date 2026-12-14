#!/bin/sh
# Render an app icon SVG into its iconset, .icns and a 1024 px preview, using only macOS
# built-ins (swift with AppKit's SVG support, iconutil).
#
# Usage: scripts/render-icon.sh [variant]
#   scripts/render-icon.sh        macos/AppIcon.svg      -> AppIcon.icns / AppIcon-1024.png
#   scripts/render-icon.sh dev    macos/AppIcon-dev.svg  -> AppIcon-dev.icns / AppIcon-dev-1024.png
# A variant only changes the file names; its SVG carries the colour.
set -eu
cd "$(dirname "$0")/.."

VARIANT=${1:-}
if [ -n "$VARIANT" ]; then
  case "$VARIANT" in
    *[!abcdefghijklmnopqrstuvwxyz0123456789-]*) echo "error: variant must match [a-z0-9-]+: $VARIANT" >&2; exit 1 ;;
  esac
  NAME="AppIcon-$VARIANT"
else
  NAME="AppIcon"
fi
SVG="macos/$NAME.svg"
[ -f "$SVG" ] || { echo "error: $SVG is missing" >&2; exit 1; }

SET="macos/$NAME.iconset"
case "$SET" in
  macos/AppIcon.iconset|macos/AppIcon-[abcdefghijklmnopqrstuvwxyz0123456789-]*.iconset) ;;
  *) echo "error: refusing unsafe iconset path: $SET" >&2; exit 1 ;;
esac
rm -rf -- "$SET"
mkdir -p "$SET"
swift scripts/render-icon.swift "$SVG" "$SET" \
  icon_16x16=16 icon_16x16@2x=32 \
  icon_32x32=32 icon_32x32@2x=64 \
  icon_128x128=128 icon_128x128@2x=256 \
  icon_256x256=256 icon_256x256@2x=512 \
  icon_512x512=512 icon_512x512@2x=1024
iconutil -c icns "$SET" -o "macos/$NAME.icns"
cp "$SET/icon_512x512@2x.png" "macos/$NAME-1024.png"
echo "wrote macos/$NAME.icns and macos/$NAME-1024.png"
