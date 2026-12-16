#!/bin/bash
# Build the shared Rust core for Apple platforms and generate the Swift package:
#
#   scripts/build-apple-core.sh              build iOS device/sim + tvOS when available (release)
#   PROFILE=dev scripts/build-apple-core.sh  faster debug staticlibs
#   NO_TVOS=1 scripts/build-apple-core.sh    iOS slices only
#
# Outputs:
#   apple/SpliceCore/Sources/SpliceCore/SpliceCore.swift   generated UniFFI bindings
#   apple/SpliceCore/SpliceCoreFFI.xcframework             staticlib slices + C header/modulemap
#   target/apple-core/bindings/                            raw generated files (header, modulemap)
#
# The Swift package `apple/SpliceCore` can be added to an Xcode project directly. Re-run this
# script whenever the Rust FFI surface changes.
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

TOOLCHAIN=${SPLICE_RUST_TOOLCHAIN:-$HOME/.rustup/toolchains/1.99.1-aarch64-apple-darwin/bin}
if [ -x "$TOOLCHAIN/cargo" ]; then
  CARGO="$TOOLCHAIN/cargo"
  RUSTC="$TOOLCHAIN/rustc"
  export PATH="$TOOLCHAIN:$PATH"
else
  CARGO=$(command -v cargo)
  RUSTC=$(command -v rustc)
fi

if [ -z "${DEVELOPER_DIR:-}" ] && [ -d /Applications/Xcode.app/Contents/Developer ]; then
  export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
fi
if [ -z "${DEVELOPER_DIR:-}" ] || ! xcrun --sdk iphoneos --show-sdk-path >/dev/null 2>&1; then
  echo "build-apple-core: error: Xcode with the iOS SDK is required (set DEVELOPER_DIR)." >&2
  exit 1
fi

PROFILE=${PROFILE:-release}
case "$PROFILE" in
  release) PROFILE_DIR=release ;;
  dev|debug) PROFILE=dev; PROFILE_DIR=debug ;;
  *) PROFILE_DIR=$PROFILE ;;
esac

TARGET_DIR=${CARGO_TARGET_DIR:-$ROOT/target/apple-core}
export CARGO_TARGET_DIR="$TARGET_DIR"
JOBS=${SPLICE_APPLE_JOBS:-8}
export CARGO_BUILD_JOBS="$JOBS"

SWIFT_DIR="$ROOT/apple/SpliceCore/Sources/SpliceCore"
XCFRAMEWORK="$ROOT/apple/SpliceCore/SpliceCoreFFI.xcframework"
BINDINGS_DIR="$TARGET_DIR/apple-bindings"
HEADERS_DIR="$BINDINGS_DIR/headers"
mkdir -p "$SWIFT_DIR" "$HEADERS_DIR"

has_target() {
  local target=$1
  local sysroot
  sysroot=$("$RUSTC" --print sysroot 2>/dev/null || true)
  [ -n "$sysroot" ] && [ -d "$sysroot/lib/rustlib/$target" ]
}

TARGETS=(aarch64-apple-ios aarch64-apple-ios-sim)
if [ "${NO_TVOS:-0}" != 1 ] && [ -z "${ONLY_IOS:-}" ]; then
  if has_target aarch64-apple-tvos && has_target aarch64-apple-tvos-sim \
     && xcrun --sdk appletvos --show-sdk-path >/dev/null 2>&1 \
     && xcrun --sdk appletvsimulator --show-sdk-path >/dev/null 2>&1; then
    TARGETS+=(aarch64-apple-tvos aarch64-apple-tvos-sim)
  else
    echo "build-apple-core: tvOS targets/SDK unavailable; building iOS slices only." >&2
  fi
fi

for target in "${TARGETS[@]}"; do
  echo "build-apple-core: building splice-ffi ($PROFILE) for $target"
  "$CARGO" build -p splice-ffi --lib --profile "$PROFILE" --target "$target"
done

echo "build-apple-core: building Swift bindgen (host)"
"$CARGO" build -p splice-ffi --features cli --bin uniffi-bindgen-swift
BINDGEN="$TARGET_DIR/debug/uniffi-bindgen-swift"
[ -x "$BINDGEN" ] || { echo "build-apple-core: binder missing at $BINDGEN" >&2; exit 1; }

rm -rf "$BINDINGS_DIR"
mkdir -p "$BINDINGS_DIR" "$HEADERS_DIR"
DEVICE_LIB="$TARGET_DIR/aarch64-apple-ios/$PROFILE_DIR/libsplice_ffi.a"
[ -f "$DEVICE_LIB" ] || { echo "build-apple-core: staticlib missing: $DEVICE_LIB" >&2; exit 1; }
"$BINDGEN" \
  --swift-sources --headers --modulemap \
  --module-name SpliceCoreFFI --modulemap-filename module.modulemap \
  "$DEVICE_LIB" "$BINDINGS_DIR"
cp "$BINDINGS_DIR/SpliceCore.swift" "$SWIFT_DIR/SpliceCore.swift"
cp "$BINDINGS_DIR/SpliceCoreFFI.h" "$HEADERS_DIR/SpliceCoreFFI.h"
cp "$BINDINGS_DIR/module.modulemap" "$HEADERS_DIR/module.modulemap"

echo "build-apple-core: creating SpliceCoreFFI.xcframework"
rm -rf "$XCFRAMEWORK"
ARGS=()
for target in "${TARGETS[@]}"; do
  LIB="$TARGET_DIR/$target/$PROFILE_DIR/libsplice_ffi.a"
  [ -f "$LIB" ] || { echo "build-apple-core: staticlib missing: $LIB" >&2; exit 1; }
  ARGS+=(-library "$LIB" -headers "$HEADERS_DIR")
done
xcodebuild -create-xcframework "${ARGS[@]}" -output "$XCFRAMEWORK" >/dev/null

# Typecheck the generated Swift against the generated C module (Swift 5 mode).
if xcrun --sdk iphonesimulator --show-sdk-path >/dev/null 2>&1; then
  SDK=$(xcrun --sdk iphonesimulator --show-sdk-path)
  if xcrun --sdk iphonesimulator swiftc -typecheck -swift-version 5 \
    -sdk "$SDK" -target arm64-apple-ios17.0-simulator \
    -Xcc -fmodule-map-file="$HEADERS_DIR/module.modulemap" -Xcc -I -Xcc "$HEADERS_DIR" \
    "$SWIFT_DIR/SpliceCore.swift"; then
    echo "build-apple-core: Swift bindings typecheck OK"
  else
    echo "build-apple-core: error: generated Swift bindings failed typecheck" >&2
    exit 1
  fi
fi

echo "build-apple-core: done"
echo "  Swift package:  $ROOT/apple/SpliceCore"
echo "  XCFramework:    $XCFRAMEWORK"
echo "  Swift bindings: $SWIFT_DIR/SpliceCore.swift"
