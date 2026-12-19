#!/usr/bin/env bash
# Build Splice for the iOS Simulator (or device) with Rune's own `scripts/ios-app` bundler.
#
#   scripts/ios.sh                      # debug simulator .app, no install
#   scripts/ios.sh --install            # build, install and launch on the booted simulator
#   scripts/ios.sh --release --install  # release build
#   scripts/ios.sh --target device --sign "Apple Development: …" --ipa
#   SPLICE_EDITION=dev scripts/ios.sh   # internal "Splice Dev" flavour (orange icon)
#
# Needs full Xcode (not just Command Line Tools), the `aarch64-apple-ios-sim` and/or
# `aarch64-apple-ios` rustup targets, and Rune's pinned toolchain (1.99.1 by default; override
# with SPLICE_IOS_TOOLCHAIN). `SPLICE_IOS_BUNDLE_ID` overrides `app.splice.ios` (and
# `app.splice.ios.dev` for the dev flavour). `SPLICE_IOS_TREE` builds another worktree with this
# checkout's packaging code (what `scripts/dev-deploy.sh --ios <worktree>` uses).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TREE="${SPLICE_IOS_TREE:-$ROOT}"
[ -f "$TREE/Cargo.toml" ] || { echo "ios: $TREE is not a Splice worktree" >&2; exit 1; }
TOOLCHAIN="${SPLICE_IOS_TOOLCHAIN:-1.99.1}"

# The dev flavour is the same build-time switch as the Mac app (build.rs turns it into the
# `splice_dev` cfg): own name, bundle id, icon and build stamp, so it can sit beside the
# release app on a phone. Everything else in ios/Info.plist is inherited unchanged.
EDITION="${SPLICE_EDITION:-release}"
case "$EDITION" in
  release)
    APP_NAME="Splice"
    BUNDLE_ID="${SPLICE_IOS_BUNDLE_ID:-app.splice.ios}"
    ICON="$TREE/macos/AppIcon-1024.png"
    INFO_PLIST="$TREE/ios/Info.plist"
    ;;
  dev)
    APP_NAME="Splice Dev"
    BUNDLE_ID="${SPLICE_IOS_BUNDLE_ID:-app.splice.ios.dev}"
    ICON="$TREE/macos/AppIcon-dev-1024.png"
    INFO_PLIST="" # generated from ios/Info.plist below, once the build stamp is known
    ;;
  *)
    echo "ios: SPLICE_EDITION must be release or dev, not '$EDITION'" >&2
    exit 1
    ;;
esac

# This machine's `cargo` is Homebrew's, ahead of rustup's shims: prepend the selected toolchain's
# bin so cargo, rustc and rustdoc all come from the same (Rune-supported) release.
ARCH="$(uname -m)"
[ "$ARCH" = "arm64" ] && ARCH="aarch64"
TBIN="${RUSTUP_HOME:-$HOME/.rustup}/toolchains/${TOOLCHAIN}-${ARCH}-apple-darwin/bin"
if [ -d "$TBIN" ]; then PATH="$TBIN:$PATH"; export PATH; fi
# Rune's bundler checks `rustup target list --installed`; point that at the same toolchain.
export RUSTUP_TOOLCHAIN="$TOOLCHAIN"

if [ -z "${DEVELOPER_DIR:-}" ] && [ -d /Applications/Xcode.app/Contents/Developer ]; then
  export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
fi
# Keep artifacts in this repository, not in the Rune checkout the bundler lives in.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$TREE/target}"

if ! command -v cargo >/dev/null 2>&1; then
  echo "ios: cargo not found (install rustup and toolchain $TOOLCHAIN)" >&2
  exit 1
fi
if command -v rustup >/dev/null 2>&1; then
  rustup target add aarch64-apple-ios-sim --toolchain "$TOOLCHAIN" >/dev/null 2>&1 || true
  rustup target add aarch64-apple-ios --toolchain "$TOOLCHAIN" >/dev/null 2>&1 || true
fi
if ! xcrun --sdk iphonesimulator --show-sdk-path >/dev/null 2>&1; then
  echo "ios: the iOS SDK is missing. Select full Xcode with 'sudo xcode-select -s /Applications/Xcode.app'" >&2
  exit 1
fi

# The dev bundle's Info.plist is the release one with only the edition-specific values changed,
# so new keys (background audio, ATS exceptions, purpose strings) are inherited automatically.
if [ "$EDITION" = dev ]; then
  [ -f "$ICON" ] || { echo "ios: $ICON is missing; run scripts/render-icon.sh dev" >&2; exit 1; }
  VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$TREE/Cargo.toml" | head -1)"
  COMMIT="$(git -C "$TREE" rev-parse --short HEAD)"
  if [ -n "$(git -C "$TREE" status --porcelain)" ]; then COMMIT="$COMMIT-dirty"; fi
  BRANCH="$(git -C "$TREE" rev-parse --abbrev-ref HEAD)"
  [ "$BRANCH" = HEAD ] && BRANCH=detached
  DEV_BUILD="$BRANCH@$COMMIT"
  # CFBundleVersion stays numeric (iOS rejects other shapes when installing); the branch and
  # commit live beside it in SpliceDevBuild/CFBundleGetInfoString and in the app's About line.
  BUILD="${SPLICE_IOS_BUILD:-$(date -u +%Y%m%d%H%M%S)}"
  INFO_DIR="$TREE/target/ios/dev"
  mkdir -p "$INFO_DIR"
  INFO_PLIST="$INFO_DIR/Info.plist"
  cp "$TREE/ios/Info.plist" "$INFO_PLIST"
  plist_set() {
    plutil -replace "$1" -string "$2" "$INFO_PLIST" 2>/dev/null \
      || plutil -insert "$1" -string "$2" "$INFO_PLIST"
  }
  plist_set CFBundleDisplayName "Splice Dev"
  plist_set CFBundleName "Splice Dev"
  plist_set CFBundleIdentifier "$BUNDLE_ID"
  plist_set CFBundleShortVersionString "$VERSION"
  plist_set CFBundleVersion "$BUILD"
  plist_set CFBundleGetInfoString "Splice Dev — $DEV_BUILD"
  plist_set SpliceDevBuild "$DEV_BUILD"
  plutil -lint "$INFO_PLIST" >/dev/null
fi

# Rune's bundler lives next to the pinned dependency, not in this repository. Find the git
# checkout through Cargo's metadata for an unpatched Rune crate (`rune-kit-core` is a direct
# dependency and still resolves to the pinned git rev; `rune-host`, `rune-devtools`,
# `rune-media-surface` and `rune-render-core` are local path patches under third_party/rune/ and
# have no scripts/ios-app).
RUNE_MANIFEST="$(
  cargo metadata --format-version 1 --manifest-path "$TREE/Cargo.toml" 2>/dev/null |
    /usr/bin/python3 -c 'import json,sys; m=json.load(sys.stdin); print(next(p["manifest_path"] for p in m["packages"] if p["name"] == "rune-kit-core"))'
)"
RUNE_ROOT="$(cd "$(dirname "$RUNE_MANIFEST")/../.." && pwd)"
IOS_APP="$RUNE_ROOT/scripts/ios-app"
if [ ! -x "$IOS_APP" ]; then
  echo "ios: Rune's scripts/ios-app not found at $IOS_APP" >&2
  exit 1
fi

# Default to the simulator when no target was given.
# (macOS's bash 3.2 treats an empty "${ARGS[@]}" as unbound under `set -u`; hence the `+`.)
ARGS=(${1+"$@"})
case " $* " in
  *" --target "*) ;;
  *) ARGS=(--target sim ${1+"$@"}) ;;
esac

exec "$IOS_APP" "$TREE" \
  --manifest-path "$TREE/Cargo.toml" \
  --bin splice \
  --name "$APP_NAME" \
  --display-name "$APP_NAME" \
  --bundle-id "$BUNDLE_ID" \
  --icon "$ICON" \
  --info-plist "$INFO_PLIST" \
  "${ARGS[@]}"
