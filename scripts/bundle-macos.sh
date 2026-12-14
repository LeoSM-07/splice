#!/bin/sh
# Build a release and package it as Splice.app in target/bundle/. Ad-hoc signed by default;
# CODESIGN_IDENTITY="Developer ID Application: …" signs with hardened runtime for notarization.
# Usage: scripts/bundle-macos.sh   (needs rustup's cargo first on PATH)
set -eu
cd "$(dirname "$0")/.."

cargo build --release

APP=target/bundle/Splice.app
# VERSION comes from the Cargo manifest by default; a release tag overrides it (v0.2.0 -> 0.2.0).
VERSION=${VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp target/release/splice "$APP/Contents/MacOS/splice"
strip -x "$APP/Contents/MacOS/splice"

# libmpv and everything it links from Homebrew go into Contents/Frameworks, with install names
# rewritten to @executable_path/../Frameworks so the app runs without Homebrew.
mkdir -p "$APP/Contents/Frameworks"
dylibbundler -of -b -cd -ns -x "$APP/Contents/MacOS/splice" \
  -d "$APP/Contents/Frameworks" -p @executable_path/../Frameworks/ >/dev/null
if otool -L "$APP/Contents/MacOS/splice" "$APP"/Contents/Frameworks/*.dylib | grep -E '/(opt/homebrew|usr/local)/'; then
  echo "error: a Homebrew path is still linked" >&2
  exit 1
fi
# dylibbundler adds its rpath even where the library already had one; dyld refuses duplicates.
for f in "$APP/Contents/MacOS/splice" "$APP"/Contents/Frameworks/*.dylib; do
  otool -l "$f" | awk '/cmd LC_RPATH/{getline; getline; print $2}' | sort | uniq -d | while read -r rp; do
    while [ "$(otool -l "$f" | awk '/cmd LC_RPATH/{getline; getline; print $2}' | grep -cx "$rp")" -gt 1 ]; do
      install_name_tool -delete_rpath "$rp" "$f" 2>/dev/null
    done
  done
done
# Sign with a Developer ID when one is named; ad-hoc otherwise, for local runs.
IDENTITY=${CODESIGN_IDENTITY:--}
sign_lib() {
  if [ "$IDENTITY" = "-" ]; then codesign --force -s - "$@"
  else codesign --force --timestamp -s "$IDENTITY" "$@"; fi
}
sign_app() {
  if [ "$IDENTITY" = "-" ]; then codesign --force -s - "$@"
  else codesign --force --options runtime --timestamp -s "$IDENTITY" "$@"; fi
}
for lib in "$APP"/Contents/Frameworks/*.dylib; do
  sign_lib "$lib"
done
mkdir -p "$APP/Contents/Resources"
cp macos/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"  # regenerate with scripts/render-icon.sh
sed "s/@VERSION@/$VERSION/g" macos/Info.plist > "$APP/Contents/Info.plist"
# CFBundleVersion names the exact build: BUILD (a release's numeric run) when given, else the
# short commit, "-dirty" with uncommitted changes. The commit always lands in SpliceGitCommit.
COMMIT=$(git rev-parse --short HEAD)
if [ -n "$(git status --porcelain)" ]; then COMMIT="$COMMIT-dirty"; fi
BUILD=${BUILD:-$COMMIT}
plutil -replace CFBundleShortVersionString -string "$VERSION" "$APP/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$BUILD" "$APP/Contents/Info.plist"
set_plist() {
  plutil -replace "$1" -string "$2" "$APP/Contents/Info.plist" 2>/dev/null \
    || plutil -insert "$1" -string "$2" "$APP/Contents/Info.plist"
}
set_plist SpliceGitCommit "$COMMIT"
# The updater's feed and its Ed25519 public key are part of the bundle, not the binary, so a
# release can rotate them without rebuilding every commit. Unset locally: updates stay off.
FEED=${SPLICE_UPDATE_FEED:-${PLAYA_UPDATE_FEED:-}}
PUBKEY=${SPLICE_UPDATE_PUBKEY:-${PLAYA_UPDATE_PUBKEY:-}}
CHANNEL=${SPLICE_UPDATE_CHANNEL:-${PLAYA_UPDATE_CHANNEL:-}}
if [ -n "$FEED" ]; then set_plist SpliceUpdateFeed "$FEED"; fi
if [ -n "$PUBKEY" ]; then set_plist SpliceUpdatePublicKey "$PUBKEY"; fi
if [ -n "$CHANNEL" ]; then set_plist SpliceUpdateChannel "$CHANNEL"; fi
plutil -lint "$APP/Contents/Info.plist"

# Inside-out: the executable, then the bundle. --deep is only for verification.
sign_app "$APP/Contents/MacOS/splice"
sign_app "$APP"
codesign --verify --deep --strict --verbose=2 "$APP"
du -sh "$APP"
