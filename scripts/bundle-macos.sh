#!/bin/sh
# Build a release and package it as an ad-hoc-signed PlayaRune.app in target/bundle/.
# Usage: scripts/bundle-macos.sh   (needs rustup's cargo first on PATH)
set -eu
cd "$(dirname "$0")/.."

cargo build --release

APP=target/bundle/PlayaRune.app
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp target/release/playa-rune "$APP/Contents/MacOS/playa-rune"
strip -x "$APP/Contents/MacOS/playa-rune"

# libmpv and everything it links from Homebrew go into Contents/Frameworks, with install names
# rewritten to @executable_path/../Frameworks so the app runs without Homebrew.
mkdir -p "$APP/Contents/Frameworks"
dylibbundler -of -b -cd -ns -x "$APP/Contents/MacOS/playa-rune" \
  -d "$APP/Contents/Frameworks" -p @executable_path/../Frameworks/ >/dev/null
if otool -L "$APP/Contents/MacOS/playa-rune" "$APP"/Contents/Frameworks/*.dylib | grep -E '/(opt/homebrew|usr/local)/'; then
  echo "error: a Homebrew path is still linked" >&2
  exit 1
fi
# dylibbundler adds its rpath even where the library already had one; dyld refuses duplicates.
for f in "$APP/Contents/MacOS/playa-rune" "$APP"/Contents/Frameworks/*.dylib; do
  otool -l "$f" | awk '/cmd LC_RPATH/{getline; getline; print $2}' | sort | uniq -d | while read -r rp; do
    while [ "$(otool -l "$f" | awk '/cmd LC_RPATH/{getline; getline; print $2}' | grep -cx "$rp")" -gt 1 ]; do
      install_name_tool -delete_rpath "$rp" "$f" 2>/dev/null
    done
  done
done
for lib in "$APP"/Contents/Frameworks/*.dylib; do
  codesign --force -s - "$lib"
done
mkdir -p "$APP/Contents/Resources"
cp macos/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"  # regenerate with scripts/render-icon.sh
sed "s/@VERSION@/$VERSION/g" macos/Info.plist > "$APP/Contents/Info.plist"
# CFBundleVersion names the exact build: the short commit, "-dirty" with uncommitted changes.
COMMIT=$(git rev-parse --short HEAD)
if [ -n "$(git status --porcelain)" ]; then COMMIT="$COMMIT-dirty"; fi
plutil -replace CFBundleVersion -string "$COMMIT" "$APP/Contents/Info.plist"
plutil -lint "$APP/Contents/Info.plist"

codesign --force --deep -s - "$APP"
codesign --verify --deep --strict --verbose=2 "$APP"
du -sh "$APP"
