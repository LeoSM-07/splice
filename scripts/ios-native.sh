#!/bin/bash
# Build the native UIKit Splice iOS app (apple/SpliceApp) and its Rust core package.
#
#   scripts/ios-native.sh                 build core (debug) + app for the iOS Simulator
#   scripts/ios-native.sh device          build core (release) + signed app for a device
#   PROFILE=release scripts/ios-native.sh  override the Rust core profile
#   NO_TVOS=1 scripts/ios-native.sh        build only the iOS slices of the XCFramework
#
# Device builds use automatic development signing and print the .app path; see
# docs/ios-native.md for the devicectl install/launch commands. Simulator builds need no signing.
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

MODE=${1:-simulator}
if [ -z "${DEVELOPER_DIR:-}" ] && [ -d /Applications/Xcode.app/Contents/Developer ]; then
  export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
fi

TEAM_ID=${SPLICE_TEAM_ID:-YMN3MW57X2}
if [ "$MODE" = "device" ]; then
  PROFILE=${PROFILE:-release}
  NO_TVOS=${NO_TVOS:-1}
else
  PROFILE=${PROFILE:-dev}
  NO_TVOS=${NO_TVOS:-0}
fi
export PROFILE NO_TVOS
scripts/build-apple-core.sh

DERIVED=${SPLICE_IOS_DERIVED_DATA:-$ROOT/apple/SpliceApp/build}
PROJECT="$ROOT/apple/SpliceApp/SpliceApp.xcodeproj"

if [ "$MODE" = "device" ]; then
  DESTINATION=${SPLICE_IOS_DESTINATION:-generic/platform=iOS}
  xcodebuild \
    -project "$PROJECT" -scheme SpliceApp -configuration Release \
    -destination "$DESTINATION" -derivedDataPath "$DERIVED" \
    -allowProvisioningUpdates -allowProvisioningDeviceRegistration \
    DEVELOPMENT_TEAM="$TEAM_ID" CODE_SIGN_STYLE=Automatic \
    build
  APP="$DERIVED/Build/Products/Release-iphoneos/SpliceApp.app"
  echo "Built: $APP"
  echo "Install: xcrun devicectl device install app --device <UDID> \"$APP\""
  echo "Launch:  xcrun devicectl device process launch --device <UDID> app.splice.native"
else
  xcodebuild \
    -project "$PROJECT" -scheme SpliceApp -configuration Debug \
    -destination 'generic/platform=iOS Simulator' -derivedDataPath "$DERIVED" \
    build
  APP="$DERIVED/Build/Products/Debug-iphonesimulator/SpliceApp.app"
  echo "Built: $APP"
  echo "Run: xcrun simctl boot 'iPhone 17'; open -a Simulator"
  echo "     xcrun simctl install booted \"$APP\" && xcrun simctl launch booted app.splice.native"
fi
