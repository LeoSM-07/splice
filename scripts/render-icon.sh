#!/bin/sh
# Render macos/AppIcon.svg into macos/AppIcon.iconset/, macos/AppIcon.icns and a 1024 px preview,
# using only macOS built-ins (swift with AppKit's SVG support, iconutil).
# Usage: scripts/render-icon.sh
set -eu
cd "$(dirname "$0")/.."

SET=macos/AppIcon.iconset
rm -rf "$SET"
mkdir -p "$SET"
swift scripts/render-icon.swift macos/AppIcon.svg "$SET" \
  icon_16x16=16 icon_16x16@2x=32 \
  icon_32x32=32 icon_32x32@2x=64 \
  icon_128x128=128 icon_128x128@2x=256 \
  icon_256x256=256 icon_256x256@2x=512 \
  icon_512x512=512 icon_512x512@2x=1024
iconutil -c icns "$SET" -o macos/AppIcon.icns
cp "$SET/icon_512x512@2x.png" macos/AppIcon-1024.png
echo "wrote macos/AppIcon.icns and macos/AppIcon-1024.png"
