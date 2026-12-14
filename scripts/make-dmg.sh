#!/bin/sh
# Build the branded Splice installer disk image: a 660x400 Finder window with a dark
# background, Splice.app on the left, an /Applications symlink on the right, an accent arrow
# and an install hint, plus the app icon as the volume icon.
#
# Uses dmgbuild, which writes .DS_Store directly (no Finder GUI/AppleScript), so it works
# headlessly on CI. Background art and layout live in scripts/dmg/ (regenerate the art with
# `swift scripts/dmg/background.swift`).
#
# Usage: scripts/make-dmg.sh <app> <out.dmg> <volname>
# Environment:
#   DMGBUILD   path to a dmgbuild executable (default: dmgbuild on PATH, else python3 -m dmgbuild)
set -eu

if [ "$#" -ne 3 ]; then
  sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//' >&2
  exit 1
fi

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
APP_ARG=${1%/}
OUT_ARG=$2
VOLNAME=$3

[ -d "$APP_ARG" ] || { echo "error: $APP_ARG is not a directory (expected a .app bundle)" >&2; exit 1; }
APP_PATH=$(cd "$(dirname "$APP_ARG")" && pwd)/$(basename "$APP_ARG")
OUT_DIR=$(dirname "$OUT_ARG")
mkdir -p "$OUT_DIR"
OUT_DMG=$(cd "$OUT_DIR" && pwd)/$(basename "$OUT_ARG")

BACKGROUND="$SCRIPT_DIR/dmg/background.tiff"
[ -f "$BACKGROUND" ] || {
  echo "error: $BACKGROUND is missing; run: swift scripts/dmg/background.swift" >&2
  exit 1
}
[ -f "$SCRIPT_DIR/dmg/settings.py" ] || { echo "error: $SCRIPT_DIR/dmg/settings.py is missing" >&2; exit 1; }

# Volume icon: the app's own icon, so release and dev bundles each get their own flavour.
ICON="$APP_PATH/Contents/Resources/AppIcon.icns"
if [ ! -f "$ICON" ]; then
  echo "warning: no AppIcon.icns in $APP_PATH/Contents/Resources; volume icon will be skipped" >&2
  ICON=""
fi

run_dmgbuild() {
  if [ -n "${DMGBUILD:-}" ]; then
    "$DMGBUILD" "$@"
  elif command -v dmgbuild >/dev/null 2>&1; then
    dmgbuild "$@"
  elif python3 -c 'import dmgbuild' 2>/dev/null; then
    python3 -m dmgbuild "$@"
  else
    echo "error: dmgbuild not found; install it (pip install dmgbuild) or set DMGBUILD" >&2
    exit 1
  fi
}

# Keep a stale copy from being mistaken for a fresh build if dmgbuild fails.
rm -f "$OUT_DMG"

SPLICE_DMG_APP="$APP_PATH" \
SPLICE_DMG_OUT="$OUT_DMG" \
SPLICE_DMG_BACKGROUND="$BACKGROUND" \
SPLICE_DMG_ICON="$ICON" \
  run_dmgbuild "$VOLNAME" "$OUT_DMG" -s "$SCRIPT_DIR/dmg/settings.py"

[ -s "$OUT_DMG" ] || { echo "error: dmgbuild did not produce $OUT_DMG" >&2; exit 1; }
echo "built $OUT_DMG"
