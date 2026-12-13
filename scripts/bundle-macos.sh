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
sed "s/@VERSION@/$VERSION/g" macos/Info.plist > "$APP/Contents/Info.plist"
plutil -lint "$APP/Contents/Info.plist"

codesign --force --deep -s - "$APP"
codesign --verify --deep --strict --verbose=2 "$APP"
du -sh "$APP"
