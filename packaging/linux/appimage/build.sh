#!/bin/sh
# AppImage packaging skeleton for Splice. Not used by CI and not tested on a release host.
#
# Usage (from the repo root, after `cargo build --release`):
#   packaging/linux/appimage/build.sh
#
# Requires `appimagetool` on PATH and a compatible libmpv.so + FFmpeg stack on the build host
# (for example /usr/lib/x86_64-linux-gnu/libmpv.so.2 and its dependencies). If you redistribute
# bundled libraries you must satisfy their LGPL/GPL obligations (see docs/licensing.md and
# docs/SOURCE-OFFER.md) and include an accurate third-party notice.
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
OUT=${OUT:-"$ROOT/dist-linux"}
APPDIR="$OUT/Splice.AppDir"
BIN="$ROOT/target/release/splice"

[ -x "$BIN" ] || { echo "build first: cargo build --release" >&2; exit 1; }
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/lib" \
  "$APPDIR/usr/share/applications" "$APPDIR/usr/share/metainfo" \
  "$APPDIR/usr/share/icons/hicolor/1024x1024/apps" \
  "$APPDIR/usr/share/licenses/app.splice.desktop" \
  "$APPDIR/usr/share/doc/app.splice.desktop"

install -m755 "$BIN" "$APPDIR/usr/bin/splice"
install -m644 "$ROOT/packaging/linux/app.splice.desktop.desktop" "$APPDIR/usr/share/applications/"
install -m644 "$ROOT/packaging/linux/app.splice.desktop.metainfo.xml" "$APPDIR/usr/share/metainfo/"
install -m644 "$ROOT/macos/AppIcon-1024.png" "$APPDIR/usr/share/icons/hicolor/1024x1024/apps/app.splice.desktop.png"
install -m644 "$ROOT/LICENSE" "$APPDIR/usr/share/licenses/app.splice.desktop/LICENSE"
install -m644 "$ROOT/THIRD-PARTY-NOTICES.txt" "$APPDIR/usr/share/doc/app.splice.desktop/THIRD-PARTY-NOTICES.txt"
ln -sf usr/share/applications/app.splice.desktop.desktop "$APPDIR/app.splice.desktop.desktop"
ln -sf usr/share/icons/hicolor/1024x1024/apps/app.splice.desktop.png "$APPDIR/app.splice.desktop.png"

# TODO: copy or bundle libmpv.so.2 and its codec dependencies into $APPDIR/usr/lib and set
# LD_LIBRARY_PATH / rpath (or an AppRun hook) to find them. A system-linked AppImage is only
# usable on machines that already have a compatible libmpv installed.
if command -v appimagetool >/dev/null 2>&1; then
  ARCH=${ARCH:-$(uname -m)} appimagetool "$APPDIR" "$OUT/Splice-$ARCH.AppImage"
else
  echo "appimagetool not found; staged AppDir at $APPDIR" >&2
fi
