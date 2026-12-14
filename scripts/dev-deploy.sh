#!/bin/sh
# Build the internal "Splice Dev" edition from a worktree and install it on the laptop.
#
#   scripts/dev-deploy.sh [path-to-worktree]
#
# With no argument the worktree this script lives in is built. The build uses the rustup 1.99.1
# toolchain (Homebrew's rustc is too old for Rune), the release profile with incremental enabled
# for sensible rebuild times, and four parallel jobs. The bundle is ad-hoc signed here; the
# Developer ID certificate exists only in the laptop's keychain and is never touched, so this
# never asks for a password.
#
# The app is zipped, copied over the mesh to `leo-macbook-pro`, unpacked into /Applications,
# replacing an older copy after quitting it, and opened. Every stage is timed and the timings are
# printed at the end.
set -eu

REPO=$(cd "$(dirname "$0")/.." && pwd)
TREE=${1:-$REPO}
case "$TREE" in
  /*) ;;
  *) TREE=$(cd "$TREE" && pwd) ;;
esac
[ -f "$TREE/Cargo.toml" ] || { echo "error: $TREE is not a Splice worktree" >&2; exit 1; }

REMOTE=${SPLICE_DEV_REMOTE:-leo-macbook-pro}
REMOTE_APP="/Applications/Splice Dev.app"
MESH=${MESH:-/Users/mini/.local/bin/mesh}
command -v "$MESH" >/dev/null 2>&1 || MESH=$(command -v mesh) || { echo "error: mesh CLI not found" >&2; exit 1; }
TOOLCHAIN=${SPLICE_RUST_TOOLCHAIN:-$HOME/.rustup/toolchains/1.99.1-aarch64-apple-darwin/bin}
[ -x "$TOOLCHAIN/cargo" ] || { echo "error: rustup 1.99.1 not found at $TOOLCHAIN" >&2; exit 1; }

now() { perl -MTime::HiRes=time -e 'printf "%.0f\n", time*1000'; }
fmt() { awk -v ms="$1" 'BEGIN { printf "%.1fs", ms / 1000 }'; }

# Fail before an expensive build when the laptop is asleep or off the mesh.
if ! "$MESH" exec "$REMOTE" true >/dev/null 2>&1; then
  echo "error: $REMOTE is not reachable over the mesh (is it awake?)" >&2
  exit 1
fi

echo "Splice Dev · worktree $TREE"
START=$(now)

# ── Build ─────────────────────────────────────────────────────────────────────────────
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

# ── Bundle and ad-hoc sign ────────────────────────────────────────────────────────────
echo "→ bundling and signing (ad-hoc)"
T=$(now)
SPLICE_EDITION=dev PROFILE=release NO_BUILD=1 CODESIGN_IDENTITY=- \
  "$TREE/scripts/bundle-macos.sh"
BUNDLE_MS=$(( $(now) - T ))
APP_PATH="$TREE/target/bundle/Splice Dev.app"
[ -d "$APP_PATH" ] || { echo "error: $APP_PATH was not produced" >&2; exit 1; }

# ── Archive ───────────────────────────────────────────────────────────────────────────
echo "→ archiving"
T=$(now)
STAMP=$(date +%Y%m%d-%H%M%S)
ZIP="${TMPDIR:-/tmp}/SpliceDev-$STAMP.zip"
ditto -c -k --sequesterRsrc --keepParent "$APP_PATH" "$ZIP"
ARCHIVE_MS=$(( $(now) - T ))
SIZE=$(du -h "$ZIP" | awk '{print $1}')

# ── Transfer ──────────────────────────────────────────────────────────────────────────
echo "→ copying to $REMOTE ($SIZE)"
T=$(now)
REMOTE_ZIP="/tmp/SpliceDev-$STAMP.zip"
"$MESH" cp "$ZIP" "$REMOTE:$REMOTE_ZIP"
TRANSFER_MS=$(( $(now) - T ))

# ── Install and launch ────────────────────────────────────────────────────────────────
echo "→ installing $REMOTE_APP"
T=$(now)
"$MESH" exec "$REMOTE" --timeout 120 --no-stall -e ZIP="$REMOTE_ZIP" -e STAMP="$STAMP" -s <<'REMOTE'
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
rm -f "$ZIP"

# ── Summary ──────────────────────────────────────────────────────────────────────────
TOTAL_MS=$(( $(now) - START ))
BUNDLE_ID=$(plutil -extract CFBundleIdentifier raw "$APP_PATH/Contents/Info.plist")
BUILD=$(plutil -extract CFBundleVersion raw "$APP_PATH/Contents/Info.plist")
printf '\nSplice Dev installed on %s\n  bundle     %s\n  id         %s\n  build      %s\n' \
  "$REMOTE" "$REMOTE_APP" "$BUNDLE_ID" "$BUILD"
printf '  timings    build %s · bundle+sign %s · archive %s · transfer %s · install+launch %s · total %s\n' \
  "$(fmt "$BUILD_MS")" "$(fmt "$BUNDLE_MS")" "$(fmt "$ARCHIVE_MS")" "$(fmt "$TRANSFER_MS")" "$(fmt "$INSTALL_MS")" "$(fmt "$TOTAL_MS")"
