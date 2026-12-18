#!/bin/sh
# Build and package Splice.app in target/bundle/. Ad-hoc signed by default; CODESIGN_IDENTITY=
# "Developer ID Application: …" signs with hardened runtime for notarization.
#
# The dev edition is a build-time flavour: SPLICE_EDITION=dev builds "Splice Dev.app" with its
# own bundle id, icon and data directory, and no updater settings. Without it (or with
# SPLICE_EDITION=release) the script produces exactly the release bundle as before.
#
# Usage: scripts/bundle-macos.sh              (needs rustup's cargo first on PATH)
#        SPLICE_EDITION=dev scripts/bundle-macos.sh
# Environment:
#   SPLICE_EDITION   release (default) or dev
#   PROFILE          cargo profile to bundle (default release)
#   NO_BUILD=1       use the binary already built in target/<profile>/
#   VERSION, BUILD   override the bundle's short version / build stamp
set -eu
cd "$(dirname "$0")/.."

# Remember whether the checkout was clean before this build writes generated recipes/notices.
SOURCE_DIRTY=0
if [ -n "$(git status --porcelain)" ]; then SOURCE_DIRTY=1; fi

EDITION=${SPLICE_EDITION:-release}
case "$EDITION" in
  release)
    APP_NAME="Splice"
    BUNDLE_ID="app.splice.desktop"
    ICON="macos/AppIcon.icns"
    ;;
  dev)
    APP_NAME="Splice Dev"
    BUNDLE_ID="app.splice.desktop.dev"
    ICON="macos/AppIcon-dev.icns"
    ;;
  *)
    echo "error: SPLICE_EDITION must be release or dev, not '$EDITION'" >&2
    exit 1
    ;;
esac
export SPLICE_EDITION="$EDITION"

PROFILE=${PROFILE:-release}
if [ "$PROFILE" = release ]; then BIN="target/release/splice"; else BIN="target/$PROFILE/splice"; fi
# Refresh the native-library details in the desktop notices from the Homebrew formulae installed
# on this build host before compiling, so the notice document embedded in the binary describes
# the exact dylibs this build links (Homebrew runner snapshots can differ in package versions).
python3 scripts/notices.py --brew-notices
if [ "${NO_BUILD:-0}" != 1 ]; then
  if [ "$PROFILE" = release ]; then cargo build --release; else cargo build --profile "$PROFILE"; fi
fi
[ -x "$BIN" ] || { echo "error: $BIN is missing (build it first)" >&2; exit 1; }

APP="target/bundle/$APP_NAME.app"
# VERSION comes from the Cargo manifest by default; a release tag overrides it (v0.2.0 -> 0.2.0).
VERSION=${VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp "$BIN" "$APP/Contents/MacOS/splice"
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
# Both editions ship their icon as AppIcon.icns so CFBundleIconFile stays the same; the dev
# bundle simply carries the orange master. Regenerate with scripts/render-icon.sh [dev].
if [ ! -f "$ICON" ]; then
  if [ "$EDITION" = dev ]; then echo "error: $ICON is missing; run scripts/render-icon.sh dev" >&2
  else echo "error: $ICON is missing; run scripts/render-icon.sh" >&2; fi
  exit 1
fi
cp "$ICON" "$APP/Contents/Resources/AppIcon.icns"
PLIST="$APP/Contents/Info.plist"
sed "s/@VERSION@/$VERSION/g" macos/Info.plist > "$PLIST"
# CFBundleVersion names the exact build: BUILD (a release's numeric run) when given, else the
# short commit, "-dirty" with uncommitted changes. The commit always lands in SpliceGitCommit.
COMMIT=$(git rev-parse --short HEAD)
if [ "$SOURCE_DIRTY" = 1 ]; then COMMIT="$COMMIT-dirty"; fi
BRANCH=$(git rev-parse --abbrev-ref HEAD)
if [ "$BRANCH" = HEAD ]; then BRANCH="detached"; fi
# The About panel shows the short version and, when it differs, the build. In dev the build is
# the branch and commit, so About says exactly which worktree this copy came from.
if [ "$EDITION" = dev ]; then DEFAULT_BUILD="$BRANCH@$COMMIT"; else DEFAULT_BUILD="$COMMIT"; fi
BUILD=${BUILD:-$DEFAULT_BUILD}
plutil -replace CFBundleShortVersionString -string "$VERSION" "$PLIST"
plutil -replace CFBundleVersion -string "$BUILD" "$PLIST"
plutil -replace CFBundleName -string "$APP_NAME" "$PLIST"
plutil -replace CFBundleDisplayName -string "$APP_NAME" "$PLIST"
plutil -replace CFBundleIdentifier -string "$BUNDLE_ID" "$PLIST"
plutil -replace CFBundleIconFile -string "AppIcon" "$PLIST"
set_plist() {
  plutil -replace "$1" -string "$2" "$PLIST" 2>/dev/null \
    || plutil -insert "$1" -string "$2" "$PLIST"
}
set_plist SpliceGitCommit "$COMMIT"
set_plist SpliceGitBranch "$BRANCH"
set_plist SpliceEdition "$EDITION"
# The updater's feed and its Ed25519 public key are part of the bundle, not the binary, so a
# release can rotate them without rebuilding every commit. Unset locally: updates stay off.
FEED=${SPLICE_UPDATE_FEED:-}
PUBKEY=${SPLICE_UPDATE_PUBKEY:-}
CHANNEL=${SPLICE_UPDATE_CHANNEL:-}
if [ "$EDITION" = dev ]; then
  # Splice Dev must never replace itself with a release: no feed, key or channel in the bundle,
  # and the binary's own `edition::DEV` check refuses a check even if the environment sets one.
  for key in SpliceUpdateFeed SpliceUpdatePublicKey SpliceUpdateChannel; do
    plutil -remove "$key" "$PLIST" 2>/dev/null || true
  done
  set_plist SpliceDevBuild "$BRANCH@$COMMIT"
  set_plist CFBundleGetInfoString "Splice Dev — $BRANCH@$COMMIT"
  plutil -replace CFBundleShortVersionString -string "$VERSION-dev" "$PLIST"
  plutil -replace CFBundleVersion -string "$BUILD" "$PLIST"
else
  if [ -n "$FEED" ]; then set_plist SpliceUpdateFeed "$FEED"; fi
  if [ -n "$PUBKEY" ]; then set_plist SpliceUpdatePublicKey "$PUBKEY"; fi
  if [ -n "$CHANNEL" ]; then set_plist SpliceUpdateChannel "$CHANNEL"; fi
fi
plutil -lint "$PLIST"

# Compliance: finalise the desktop notices against the exact bundled frameworks, verify every
# bundled dylib matches an inventory stem (with a licence), then ship the notices and Splice's own
# licence inside the bundle.
python3 scripts/notices.py --bundle "$APP"
cp THIRD-PARTY-NOTICES.txt "$APP/Contents/Resources/THIRD-PARTY-NOTICES.txt"
cp LICENSE "$APP/Contents/Resources/LICENSE"

# Sign with a Developer ID when one is named; ad-hoc otherwise, for local runs.
#
# Signing is inside-out: every Mach-O file in the bundle (the executable and each dylib
# dylibbundler copied, including LuaJIT) gets the identity, a secure timestamp and the hardened
# runtime, then the bundle itself. `--deep` is never used to sign, only to verify afterwards.
# LuaJIT needs the JIT entitlements in macos/Splice.entitlements; no library-validation
# exception is needed because every bundled Mach-O is signed by the same team.
IDENTITY=${CODESIGN_IDENTITY:--}
ENTITLEMENTS=${ENTITLEMENTS:-macos/Splice.entitlements}
EXE=$(plutil -extract CFBundleExecutable raw "$PLIST")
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
