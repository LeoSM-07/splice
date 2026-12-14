#!/bin/sh
# Build the internal "Splice Dev" edition from a worktree and install it on the laptop.
#
#   scripts/dev-deploy.sh [--skip-build] [--build-only] [path-to-worktree]
#   scripts/dev-deploy.sh --ios …      Splice Dev for the iPhone (see dev-deploy-ios.sh)
#
# With no path the worktree this script lives in is used. The build uses the rustup 1.99.1
# toolchain (Homebrew's rustc is too old for Rune), the release profile with incremental enabled
# for sensible rebuild times, and four parallel jobs. The bundle is ad-hoc signed here; the
# Developer ID certificate exists only in the laptop's keychain and is never touched, so this
# never asks for a password.
#
# The app is zipped into target/dev-deploy/ (a known path beside the build), copied over the mesh
# to `leo-macbook-pro`, unpacked into /Applications, replacing an older copy after quitting it,
# and opened. Every stage is timed and the timings are printed at the end.
#
# Flags:
#   --skip-build   reuse the archive already built for this commit (no cargo/bundle/ditto)
#   --build-only   build and archive, but do not touch the laptop; useful while it is asleep
#   --ios          build the iOS app instead and install it on the paired iPhone
#                  (--dry-run and --device are accepted there too)
#
# An offline laptop is detected before a build starts, with a short timeout, and the archive is
# kept so a later `--skip-build` can install it without rebuilding.
set -eu

usage() {
  sed -n '2,24p' "$0" | sed 's/^# \{0,1\}//'
}

REPO=$(cd "$(dirname "$0")/.." && pwd)
# The iPhone deploy shares the flags but has a different remote half; it lives in its own script.
for arg in "$@"; do
  if [ "$arg" = "--ios" ]; then
    exec "$REPO/scripts/dev-deploy-ios.sh" "$@"
  fi
done
TREE=$REPO
SKIP_BUILD=0
BUILD_ONLY=0
for arg in "$@"; do
  case "$arg" in
    --skip-build) SKIP_BUILD=1 ;;
    --build-only) BUILD_ONLY=1 ;;
    -h|--help) usage; exit 0 ;;
    -*) echo "error: unknown option $arg (try --help)" >&2; exit 1 ;;
    *) TREE=$arg ;;
  esac
done
case "$TREE" in
  /*) ;;
  *) TREE=$(cd "$TREE" && pwd) ;;
esac
[ -f "$TREE/Cargo.toml" ] || { echo "error: $TREE is not a Splice worktree" >&2; exit 1; }

REMOTE=${SPLICE_DEV_REMOTE:-leo-macbook-pro}
REMOTE_APP="/Applications/Splice Dev.app"
MESH=${MESH:-/Users/mini/.local/bin/mesh}
TOOLCHAIN=${SPLICE_RUST_TOOLCHAIN:-$HOME/.rustup/toolchains/1.99.1-aarch64-apple-darwin/bin}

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
ART_DIR="$TREE/target/dev-deploy"
if [ "$DIRTY" = 1 ]; then
  # An uncommitted tree is not reproducible: keep each build under its own name.
  ART="$ART_DIR/SpliceDev-$SLUG-$COMMIT-dirty-$(date +%Y%m%d-%H%M%S).zip"
else
  ART="$ART_DIR/SpliceDev-$SLUG-$COMMIT.zip"
fi
META="${ART%.zip}.txt"

# Fail before anything expensive when the laptop is asleep or off the mesh.
# mesh wants its flags before the target (`mesh exec [flags] <target> …`); after it, they are
# taken as the remote command.
preflight() {
  [ -x "$MESH" ] || MESH=$(command -v mesh) || die "mesh CLI not found"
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

# Reuse only an archive that was built from exactly this commit (and the same dirty state).
reuse_archive() {
  [ -f "$ART" ] && [ -f "$META" ] || die "no archive for $LABEL at $ART; run once without --skip-build"
  MCOMMIT=$(sed -n 's/^COMMIT=//p' "$META")
  MDIRTY=$(sed -n 's/^DIRTY=//p' "$META")
  [ "$MCOMMIT" = "$COMMIT" ] && [ "$MDIRTY" = "$DIRTY" ] \
    || die "$ART was built from $MCOMMIT (dirty=$MDIRTY), not $COMMIT (dirty=$DIRTY); rebuild without --skip-build"
  SIZE=$(du -h "$ART" | awk '{print $1}')
  BUNDLE_ID=$(sed -n 's/^BUNDLE_ID=//p' "$META")
  BUILD=$(sed -n 's/^BUILD=//p' "$META")
  BUILD_MS=0
  BUNDLE_MS=0
  ARCHIVE_MS=0
  echo "Splice Dev · worktree $TREE"
  echo "→ reusing $ART ($SIZE)"
}

if [ "$SKIP_BUILD" = 1 ]; then
  [ "$BUILD_ONLY" = 1 ] && die "--skip-build and --build-only do not go together"
  reuse_archive
  preflight
else
  # Build-only runs are how an archive is prepared while the laptop is away; they need no mesh.
  [ "$BUILD_ONLY" = 1 ] || preflight
  [ -x "$TOOLCHAIN/cargo" ] || die "rustup 1.99.1 not found at $TOOLCHAIN"
  echo "Splice Dev · worktree $TREE"
fi
START=$(now)

# ── Build ─────────────────────────────────────────────────────────────────────────────
if [ "$SKIP_BUILD" != 1 ]; then
  echo "→ building (release, incremental, 4 jobs)"
  T=$(now)
  (
    cd "$TREE"
    export PATH="$TOOLCHAIN:$PATH"
    export SPLICE_EDITION=dev
    export CARGO_INCREMENTAL=1
    export CARGO_BUILD_JOBS=4
    cargo build --release
  )
  BUILD_MS=$(( $(now) - T ))

  # ── Bundle and ad-hoc sign ──────────────────────────────────────────────────────────
  echo "→ bundling and signing (ad-hoc)"
  T=$(now)
  SPLICE_EDITION=dev PROFILE=release NO_BUILD=1 CODESIGN_IDENTITY=- \
    "$TREE/scripts/bundle-macos.sh"
  BUNDLE_MS=$(( $(now) - T ))
  APP_PATH="$TREE/target/bundle/Splice Dev.app"
  [ -d "$APP_PATH" ] || die "$APP_PATH was not produced"
  BUNDLE_ID=$(plutil -extract CFBundleIdentifier raw "$APP_PATH/Contents/Info.plist")
  BUILD=$(plutil -extract CFBundleVersion raw "$APP_PATH/Contents/Info.plist")

  # ── Archive ─────────────────────────────────────────────────────────────────────────
  echo "→ archiving $ART"
  T=$(now)
  mkdir -p "$ART_DIR"
  ditto -c -k --sequesterRsrc --keepParent "$APP_PATH" "$ART"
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
fi

if [ "$BUILD_ONLY" = 1 ]; then
  printf '\nSplice Dev built for %s\n  archive    %s (%s)\n  id         %s\n  build      %s\n' \
    "$LABEL" "$ART" "$SIZE" "$BUNDLE_ID" "$BUILD"
  printf '  timings    build %s · bundle+sign %s · archive %s\n' \
    "$(fmt "$BUILD_MS")" "$(fmt "$BUNDLE_MS")" "$(fmt "$ARCHIVE_MS")"
  echo "  install    when the laptop is awake: $0 --skip-build"
  exit 0
fi

# ── Transfer ──────────────────────────────────────────────────────────────────────────
STAMP=$(date +%Y%m%d-%H%M%S)
echo "→ copying to $REMOTE ($SIZE)"
T=$(now)
REMOTE_ZIP="/tmp/SpliceDev-$STAMP.zip"
"$MESH" cp "$ART" "$REMOTE:$REMOTE_ZIP"
TRANSFER_MS=$(( $(now) - T ))

# ── Install and launch ────────────────────────────────────────────────────────────────
echo "→ installing $REMOTE_APP"
T=$(now)
"$MESH" exec --timeout 120 --no-stall -e ZIP="$REMOTE_ZIP" -e STAMP="$STAMP" "$REMOTE" -s <<'REMOTE'
set -eu
APP="/Applications/Splice Dev.app"
ZIP=${ZIP:?}
STAMP=${STAMP:?}
EXE="$APP/Contents/MacOS/splice"

# Quit an older dev build first; pkill by bundle path avoids an Automation permission prompt.
pkill -f "$EXE" 2>/dev/null || true
i=0
while pgrep -f "$EXE" >/dev/null 2>&1 && [ "$i" -lt 20 ]; do sleep 0.25; i=$((i+1)); done
pkill -9 -f "$EXE" 2>/dev/null || true

# Unpack on the same volume as the destination so the final move is a rename, not a copy.
TMP=$(mktemp -d "/Applications/.splice-dev-install.$STAMP.XXXXXX")
trap 'rm -rf "$TMP"' EXIT
ditto -x -k "$ZIP" "$TMP"
NEW="$TMP/Splice Dev.app"
[ -d "$NEW" ] || { echo "error: the archive has no Splice Dev.app" >&2; exit 1; }
xattr -dr com.apple.quarantine "$NEW" 2>/dev/null || true

OLD="$TMP/old.app"
if [ -d "$APP" ]; then mv "$APP" "$OLD"; fi
if mv "$NEW" "$APP"; then
  rm -rf "$OLD"
else
  [ -d "$OLD" ] && mv "$OLD" "$APP"
  echo "error: could not move the new bundle into place" >&2
  exit 1
fi
rm -f "$ZIP"
open "$APP"

# Wait for the process to appear so a broken launch is reported here, not discovered later.
i=0
while [ "$i" -lt 40 ]; do
  pgrep -f "$EXE" >/dev/null 2>&1 && break
  sleep 0.25; i=$((i+1))
done
if pgrep -f "$EXE" >/dev/null 2>&1; then
  echo "launched: $(pgrep -f "$EXE" | tr '\n' ' ')"
else
  echo "warning: $APP is not running after 10 s" >&2
fi
REMOTE
INSTALL_MS=$(( $(now) - T ))

# ── Summary ──────────────────────────────────────────────────────────────────────────
TOTAL_MS=$(( $(now) - START ))
printf '\nSplice Dev installed on %s\n  bundle     %s\n  id         %s\n  build      %s\n  archive    %s\n' \
  "$REMOTE" "$REMOTE_APP" "$BUNDLE_ID" "$BUILD" "$ART"
printf '  timings    build %s · bundle+sign %s · archive %s · transfer %s · install+launch %s · total %s\n' \
  "$(fmt "$BUILD_MS")" "$(fmt "$BUNDLE_MS")" "$(fmt "$ARCHIVE_MS")" "$(fmt "$TRANSFER_MS")" "$(fmt "$INSTALL_MS")" "$(fmt "$TOTAL_MS")"
