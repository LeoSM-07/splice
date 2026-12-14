#!/usr/bin/env bash
# Build Splice for the iOS Simulator (or device) with Rune's own `scripts/ios-app` bundler.
#
#   scripts/ios.sh                      # debug simulator .app, no install
#   scripts/ios.sh --install            # build, install and launch on the booted simulator
#   scripts/ios.sh --release --install  # release build
#   scripts/ios.sh --target device --sign "Apple Development: …" --ipa
#
# Needs full Xcode (not just Command Line Tools), the `aarch64-apple-ios-sim` and/or
# `aarch64-apple-ios` rustup targets, and Rune's pinned toolchain (1.99.1 by default; override
# with SPLICE_IOS_TOOLCHAIN). `SPLICE_IOS_BUNDLE_ID` overrides `dev.splice.ios`.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TOOLCHAIN="${SPLICE_IOS_TOOLCHAIN:-1.99.1}"
BUNDLE_ID="${SPLICE_IOS_BUNDLE_ID:-dev.splice.ios}"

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
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"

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

# Rune's bundler lives next to the pinned dependency, not in this repository. Find the checkout
# through Cargo's metadata so the path follows Cargo's cache and the pinned rev.
RUNE_MANIFEST="$(
  cargo metadata --format-version 1 --manifest-path "$ROOT/Cargo.toml" 2>/dev/null |
    /usr/bin/python3 -c 'import json,sys; m=json.load(sys.stdin); print(next(p["manifest_path"] for p in m["packages"] if p["name"] == "rune"))'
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

exec "$IOS_APP" "$ROOT" \
  --manifest-path "$ROOT/Cargo.toml" \
  --bin splice \
  --name Splice \
  --display-name Splice \
  --bundle-id "$BUNDLE_ID" \
  --icon "$ROOT/macos/AppIcon-1024.png" \
  --info-plist "$ROOT/ios/Info.plist" \
  "${ARGS[@]}"
