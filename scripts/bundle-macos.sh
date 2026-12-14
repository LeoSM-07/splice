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
FEED=${SPLICE_UPDATE_FEED:-}
PUBKEY=${SPLICE_UPDATE_PUBKEY:-}
CHANNEL=${SPLICE_UPDATE_CHANNEL:-}
if [ -n "$FEED" ]; then set_plist SpliceUpdateFeed "$FEED"; fi
if [ -n "$PUBKEY" ]; then set_plist SpliceUpdatePublicKey "$PUBKEY"; fi
if [ -n "$CHANNEL" ]; then set_plist SpliceUpdateChannel "$CHANNEL"; fi
plutil -lint "$APP/Contents/Info.plist"

# Sign with a Developer ID when one is named; ad-hoc otherwise, for local runs.
#
# Signing is inside-out: every Mach-O file in the bundle (the executable and each dylib
# dylibbundler copied, including LuaJIT) gets the identity, a secure timestamp and the hardened
# runtime, then the bundle itself. `--deep` is never used to sign, only to verify afterwards.
# LuaJIT needs the JIT entitlements in macos/Splice.entitlements; no library-validation
# exception is needed because every bundled Mach-O is signed by the same team.
IDENTITY=${CODESIGN_IDENTITY:--}
ENTITLEMENTS=${ENTITLEMENTS:-macos/Splice.entitlements}
EXE=$(plutil -extract CFBundleExecutable raw "$APP/Contents/Info.plist")
if [ "$IDENTITY" != "-" ] && [ ! -f "$ENTITLEMENTS" ]; then
  echo "error: entitlements file $ENTITLEMENTS is missing" >&2
  exit 1
fi

sign_one() {
  if [ "$IDENTITY" = "-" ]; then
    codesign --force -s - "$1"
  elif [ "$1" = "$APP/Contents/MacOS/$EXE" ]; then
    codesign --force --options runtime --timestamp --entitlements "$ENTITLEMENTS" -s "$IDENTITY" "$1"
  else
    codesign --force --options runtime --timestamp -s "$IDENTITY" "$1"
  fi
}

# Deepest paths first, so nested code is sealed before the bundle that contains it.
find "$APP/Contents" -type f | while IFS= read -r f; do
  case "$(file -b "$f")" in
    Mach-O*) printf '%s\t%s\n' "$(printf '%s' "$f" | awk -F/ '{print NF}')" "$f" ;;
  esac
done | sort -rn | cut -f2- | while IFS= read -r f; do
  sign_one "$f" || exit 1
done

if [ "$IDENTITY" = "-" ]; then
  codesign --force -s - "$APP"
else
  codesign --force --options runtime --timestamp --entitlements "$ENTITLEMENTS" -s "$IDENTITY" "$APP"
fi
codesign --verify --deep --strict --verbose=2 "$APP"
du -sh "$APP"
