#!/bin/sh
# Build the internal "Splice Dev" iOS app from a worktree and install it on the paired iPhone.
#
#   scripts/dev-deploy.sh --ios [--skip-build] [--build-only] [--dry-run] [--device <udid>] [path]
#
# The build happens on this Mac (rustup 1.99.1, aarch64-apple-ios, release, three jobs) through
# this checkout's scripts/ios.sh with SPLICE_EDITION=dev (it packages the named worktree via
# SPLICE_IOS_TREE, so that worktree needs no merge): bundle id app.splice.ios.dev,
# display name "Splice Dev", the orange dev icon, and branch@commit in Profile > About. The app
# is ad-hoc signed here and zipped into target/dev-deploy/ios/.
#
# Signing happens on the laptop, the only machine with an Apple account and an Apple Development
# certificate. The archive and scripts/ios-dev-install.sh are copied over the mesh; there the
# installer finds the paired iPhone, creates or refreshes a development profile for the bundle
# id with Xcode's automatic signing, embeds it, signs once (at most one keychain prompt: choose
# "Always Allow"), installs with devicectl and launches the app.
#
# Flags:
#   --build-only   build and archive here, do not touch the laptop
#   --skip-build   install the archive already built for this commit
#   --dry-run      build and archive, then print the laptop-side commands without running them
#   --device <id>  install on this iPhone (UDID or name) instead of the connected one
#
# Set SPLICE_DEV_REMOTE to target another mesh device and SPLICE_TEAM_ID for another Apple team.
# As with the Mac deploy, an offline laptop is detected before a build starts, and the archive
# is kept so a later --skip-build installs it without rebuilding.
set -eu

usage() {
  sed -n '2,26p' "$0" | sed 's/^# \{0,1\}//'
}

REPO=$(cd "$(dirname "$0")/.." && pwd)
TREE=$REPO
SKIP_BUILD=0
BUILD_ONLY=0
DRY_RUN=0
DEVICE=""
while [ $# -gt 0 ]; do
  case "$1" in
    --skip-build) SKIP_BUILD=1 ;;
    --build-only) BUILD_ONLY=1 ;;
    --dry-run) DRY_RUN=1 ;;
    --ios) ;; # scripts/dev-deploy.sh hands the whole command line over with it still attached
    --device)
      shift
      [ $# -gt 0 ] || { echo "error: --device needs a UDID or device name" >&2; exit 1; }
      DEVICE=$1
      ;;
    --device=*) DEVICE=${1#--device=} ;;
    -h|--help) usage; exit 0 ;;
    -*) echo "error: unknown option $1 (try --help)" >&2; exit 1 ;;
    *) TREE=$1 ;;
  esac
  shift
done
case "$TREE" in
  /*) ;;
  *) TREE=$(cd "$TREE" && pwd) ;;
esac
[ -f "$TREE/Cargo.toml" ] || { echo "error: $TREE is not a Splice worktree" >&2; exit 1; }
[ -f "$TREE/ios/Info.plist" ] && [ -f "$TREE/macos/AppIcon-dev-1024.png" ] \
  || { echo "error: $TREE has no iOS app to package (need ios/Info.plist and macos/AppIcon-dev-1024.png)" >&2; exit 1; }

REMOTE=${SPLICE_DEV_REMOTE:-leo-macbook-pro}
MESH=${MESH:-/Users/mini/.local/bin/mesh}
# The installer is taken from the checkout running this script, so an older target worktree still
# gets the current sign-and-install logic.
INSTALLER="$REPO/scripts/ios-dev-install.sh"
TEAM_ID=${SPLICE_TEAM_ID:-YMN3MW57X2}
TOOLCHAIN=${SPLICE_RUST_TOOLCHAIN:-$HOME/.rustup/toolchains/1.99.1-aarch64-apple-darwin/bin}
BUNDLE_ID=app.splice.ios.dev
APP_NAME="Splice Dev"
if [ -z "${DEVELOPER_DIR:-}" ] && [ -d /Applications/Xcode.app/Contents/Developer ]; then
  DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
fi
export DEVELOPER_DIR

now() { perl -MTime::HiRes=time -e 'printf "%.0f\n", time*1000'; }
fmt() { awk -v ms="$1" 'BEGIN { printf "%.1fs", ms / 1000 }'; }
die() { echo "error: $*" >&2; exit 1; }

# ── Identity and the archive this commit produces ────────────────────────────────────
COMMIT=$(git -C "$TREE" rev-parse --short HEAD)
BRANCH=$(git -C "$TREE" rev-parse --abbrev-ref HEAD)
[ "$BRANCH" = HEAD ] && BRANCH=detached
DIRTY=0
[ -n "$(git -C "$TREE" status --porcelain)" ] && DIRTY=1
LABEL="$BRANCH@$COMMIT"
[ "$DIRTY" = 1 ] && LABEL="$LABEL-dirty"
SLUG=$(printf '%s' "$BRANCH" | tr '/ ' '--')
ART_DIR="$TREE/target/dev-deploy/ios"
if [ "$DIRTY" = 1 ]; then
  ART="$ART_DIR/SpliceDev-iOS-$SLUG-$COMMIT-dirty-$(date +%Y%m%d-%H%M%S).zip"
else
  ART="$ART_DIR/SpliceDev-iOS-$SLUG-$COMMIT.zip"
fi
META="${ART%.zip}.txt"
# A dirty tree has no stable identity, so each build keeps its own timestamped archive. A small
# pointer file names the newest one, which is what --skip-build installs later (the archive is
# still checked against the commit and dirty flag recorded in its meta file).
LATEST="$ART_DIR/SpliceDev-iOS-$SLUG-$COMMIT-dirty.latest"

# CFBundleVersion has to be numeric (iOS refuses other shapes when installing); the branch and
# commit live in SpliceDevBuild and in the app's About line.
BUILD=$(date -u +%Y%m%d%H%M%S)

preflight() {
  [ -x "$MESH" ] || MESH=$(command -v mesh) || die "mesh CLI not found"
  # mesh wants its flags before the target (`mesh exec [flags] <target> …`).
  if ! "$MESH" exec --timeout 10 --no-stall "$REMOTE" true >/dev/null 2>&1; then
    echo "error: $REMOTE is not reachable over the mesh (asleep or offline)." >&2
    if [ -f "$ART" ]; then
      echo "The built app for $LABEL is at: $ART" >&2
      echo "Once the laptop is awake, re-run: $0 --skip-build" >&2
    else
      echo "Build it now with '$0 --build-only', then install later with '$0 --skip-build'." >&2
    fi
    exit 1
  fi
}

reuse_archive() {
  if [ ! -f "$ART" ] && [ -f "$LATEST" ]; then
    POINTED=$(cat "$LATEST")
    if [ -n "$POINTED" ] && [ -f "$ART_DIR/$POINTED" ]; then
      ART="$ART_DIR/$POINTED"
      META="${ART%.zip}.txt"
    fi
  fi
  [ -f "$ART" ] && [ -f "$META" ] || die "no archive for $LABEL at $ART; run once without --skip-build"
  MCOMMIT=$(sed -n 's/^COMMIT=//p' "$META")
  MDIRTY=$(sed -n 's/^DIRTY=//p' "$META")
  [ "$MCOMMIT" = "$COMMIT" ] && [ "$MDIRTY" = "$DIRTY" ] \
    || die "$ART was built from $MCOMMIT (dirty=$MDIRTY), not $COMMIT (dirty=$DIRTY); rebuild without --skip-build"
  SIZE=$(du -h "$ART" | awk '{print $1}')
  BUILD=$(sed -n 's/^BUILD=//p' "$META")
  [ -n "$BUILD" ] || die "$META has no BUILD line; rebuild without --skip-build"
  BUILD_MS=0
  BUNDLE_MS=0
  ARCHIVE_MS=0
  echo "Splice Dev · iOS · worktree $TREE"
  echo "→ reusing $ART ($SIZE)"
}

if [ "$SKIP_BUILD" = 1 ]; then
  [ "$BUILD_ONLY" = 1 ] && die "--skip-build and --build-only do not go together"
  reuse_archive
  [ "$DRY_RUN" = 1 ] || preflight
else
  # Build-only and dry runs need no laptop; they are how an archive is prepared offline.
  if [ "$BUILD_ONLY" != 1 ] && [ "$DRY_RUN" != 1 ]; then preflight; fi
  [ -x "$TOOLCHAIN/cargo" ] || die "rustup 1.99.1 not found at $TOOLCHAIN"
  echo "Splice Dev · iOS · worktree $TREE"
fi
START=$(now)

# ── Build ─────────────────────────────────────────────────────────────────────────────
if [ "$SKIP_BUILD" != 1 ]; then
  OUT="$TREE/target/ios-dev"
  BIN="$TREE/target/aarch64-apple-ios/release/splice"
  echo "→ building aarch64-apple-ios (release, incremental, 3 jobs)"
  T=$(now)
  (
    cd "$TREE"
    export PATH="$TOOLCHAIN:$PATH"
    export SPLICE_EDITION=dev
    export CARGO_INCREMENTAL=1
    export CARGO_BUILD_JOBS=3
    export CARGO_TARGET_DIR="$TREE/target"
    cargo build --release --target aarch64-apple-ios
  )
  BUILD_MS=$(( $(now) - T ))
  [ -x "$BIN" ] || die "$BIN was not produced"

  # ── Bundle with the dev flavour and ad-hoc sign ──────────────────────────────────────
  echo "→ bundling (Splice Dev, orange icon) and signing (ad-hoc)"
  T=$(now)
  APP="$OUT/$APP_NAME.app"
  rm -rf "$APP"
  # This checkout's ios.sh packages whatever tree SPLICE_IOS_TREE names, so the target worktree
  # does not need the dev flavour merged to be deployed.
  SPLICE_EDITION=dev SPLICE_IOS_BUILD="$BUILD" SPLICE_IOS_BUNDLE_ID="$BUNDLE_ID" \
    SPLICE_IOS_TREE="$TREE" CARGO_TARGET_DIR="$TREE/target" \
    "$REPO/scripts/ios.sh" --target device --release --binary "$BIN" --out "$OUT" --sign -
  BUNDLE_MS=$(( $(now) - T ))
  [ -d "$APP" ] || die "$APP was not produced"
  GOT_ID=$(plutil -extract CFBundleIdentifier raw "$APP/Info.plist")
  [ "$GOT_ID" = "$BUNDLE_ID" ] || die "$APP has bundle id $GOT_ID, not $BUNDLE_ID"
  GOT_NAME=$(plutil -extract CFBundleDisplayName raw "$APP/Info.plist")
  [ "$GOT_NAME" = "$APP_NAME" ] || die "$APP is named '$GOT_NAME', not '$APP_NAME'"
  GOT_BUILD=$(plutil -extract CFBundleVersion raw "$APP/Info.plist")
  [ "$GOT_BUILD" = "$BUILD" ] || die "$APP has build $GOT_BUILD, not $BUILD"
  GOT_LABEL=$(plutil -extract SpliceDevBuild raw "$APP/Info.plist")
  [ "$GOT_LABEL" = "$LABEL" ] || die "$APP says $GOT_LABEL, not $LABEL"
  for icon in AppIcon60x60@2x.png AppIcon60x60@3x.png; do
    [ -f "$APP/$icon" ] || die "the dev icon ($icon) is missing from the bundle"
  done

  # ── Archive ─────────────────────────────────────────────────────────────────────────
  echo "→ archiving $ART"
  T=$(now)
  mkdir -p "$ART_DIR"
  ditto -c -k --sequesterRsrc --keepParent "$APP" "$ART"
  ARCHIVE_MS=$(( $(now) - T ))
  SIZE=$(du -h "$ART" | awk '{print $1}')
  {
    echo "COMMIT=$COMMIT"
    echo "BRANCH=$BRANCH"
    echo "DIRTY=$DIRTY"
    echo "LABEL=$LABEL"
    echo "BUNDLE_ID=$BUNDLE_ID"
    echo "BUILD=$BUILD"
    echo "BUILT_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "SIZE=$SIZE"
  } > "$META"
  if [ "$DIRTY" = 1 ]; then
    printf '%s\n' "$(basename "$ART")" > "$LATEST"
  fi
fi

if [ "$BUILD_ONLY" = 1 ]; then
  printf '\nSplice Dev (iOS) built for %s\n  archive    %s (%s)\n  id         %s\n  build      %s\n' \
    "$LABEL" "$ART" "$SIZE" "$BUNDLE_ID" "$BUILD"
  printf '  timings    build %s · bundle+sign %s · archive %s\n' \
    "$(fmt "$BUILD_MS")" "$(fmt "$BUNDLE_MS")" "$(fmt "$ARCHIVE_MS")"
  echo "  install    when the laptop is awake and the iPhone is plugged in: $0 --skip-build"
  exit 0
fi

# ── The laptop-side commands ──────────────────────────────────────────────────────────
STAMP=$(date +%Y%m%d-%H%M%S)
REMOTE_ZIP="/tmp/SpliceDev-iOS-$STAMP.zip"
REMOTE_SH="/tmp/splice-ios-dev-install-$STAMP.sh"

if [ "$DRY_RUN" = 1 ]; then
  printf '\nSplice Dev (iOS) built for %s\n  archive    %s (%s)\n  app        %s\n  id         %s\n  build      %s\n' \
    "$LABEL" "$ART" "$SIZE" "$APP_NAME.app" "$BUNDLE_ID" "$BUILD"
  printf '  timings    build %s · bundle+sign %s · archive %s\n' \
    "$(fmt "$BUILD_MS")" "$(fmt "$BUNDLE_MS")" "$(fmt "$ARCHIVE_MS")"
  cat <<EOF

dry run: the laptop was not contacted. These are the commands the real run sends to $REMOTE:

  $MESH cp "$ART" "$REMOTE:$REMOTE_ZIP"
  $MESH cp "$INSTALLER" "$REMOTE:$REMOTE_SH"
  $MESH exec --timeout 900 --no-stall \\
    -e SPLICE_IOS_ZIP="$REMOTE_ZIP" \\
    -e SPLICE_IOS_APP_NAME="$APP_NAME" \\
    -e SPLICE_IOS_BUNDLE_ID="$BUNDLE_ID" \\
    -e SPLICE_TEAM_ID="$TEAM_ID" \\
    -e SPLICE_IOS_BUILD="$BUILD" \\
    -e SPLICE_IOS_LABEL="$LABEL" \\
    -e SPLICE_IOS_DEVICE="${DEVICE:-<detected>}" \\
    "$REMOTE" bash "$REMOTE_SH"

On the laptop that installer will, in order:
  1. xcrun devicectl list devices  (pick the connected iPhone, honouring --device)
  2. find a development profile for $BUNDLE_ID that includes its UDID, or create one with
     xcodebuild -allowProvisioningUpdates -allowProvisioningDeviceRegistration
  3. embed the profile, then codesign --force --sign "Apple Development: …" (one keychain prompt)
  4. xcrun devicectl device install app --device <udid> "…/$APP_NAME.app"
  5. xcrun devicectl device process launch --device <udid> --terminate-existing $BUNDLE_ID
EOF
  exit 0
fi

# ── Transfer ──────────────────────────────────────────────────────────────────────────
echo "→ copying to $REMOTE ($SIZE)"
T=$(now)
"$MESH" cp "$ART" "$REMOTE:$REMOTE_ZIP"
"$MESH" cp "$INSTALLER" "$REMOTE:$REMOTE_SH"
TRANSFER_MS=$(( $(now) - T ))

# ── Sign and install on the laptop ───────────────────────────────────────────────────
echo "→ signing and installing on $REMOTE"
T=$(now)
set -- --timeout 900 --no-stall \
  -e SPLICE_IOS_ZIP="$REMOTE_ZIP" \
  -e SPLICE_IOS_APP_NAME="$APP_NAME" \
  -e SPLICE_IOS_BUNDLE_ID="$BUNDLE_ID" \
  -e SPLICE_TEAM_ID="$TEAM_ID" \
  -e SPLICE_IOS_BUILD="$BUILD" \
  -e SPLICE_IOS_LABEL="$LABEL"
if [ -n "$DEVICE" ]; then set -- "$@" -e SPLICE_IOS_DEVICE="$DEVICE"; fi
"$MESH" exec "$@" "$REMOTE" bash "$REMOTE_SH"
INSTALL_MS=$(( $(now) - T ))

# ── Summary ──────────────────────────────────────────────────────────────────────────
TOTAL_MS=$(( $(now) - START ))
printf '\nSplice Dev installed on the iPhone from %s\n  app        %s\n  id         %s\n  build      %s (%s)\n  archive    %s\n' \
  "$REMOTE" "$APP_NAME.app" "$BUNDLE_ID" "$BUILD" "$LABEL" "$ART"
printf '  timings    build %s · bundle+sign %s · archive %s · transfer %s · sign+install+launch %s · total %s\n' \
  "$(fmt "$BUILD_MS")" "$(fmt "$BUNDLE_MS")" "$(fmt "$ARCHIVE_MS")" "$(fmt "$TRANSFER_MS")" "$(fmt "$INSTALL_MS")" "$(fmt "$TOTAL_MS")"
