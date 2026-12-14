#!/bin/sh
# Swap a verified Splice.app into place after the running copy exits, then open it.
#
# usage: install-update.sh <pid> <running.app> <staged.app> <log>
#
# The app writes this script to its update cache and starts it with /bin/sh just before
# exiting. It waits for <pid> (the old process) to go away, moves the old bundle aside, moves
# the staged bundle in, relaunches it, and only then removes the old copy. Any failure restores
# the old bundle: the install folder is never left without a Splice.app.
set -u

pid=${1:-}
target=${2:-}
staged=${3:-}
log=${4:-}

[ -n "$log" ] || exit 1
exec >>"$log" 2>&1
echo "[$(date '+%Y-%m-%d %H:%M:%S')] installing $staged over $target (pid $pid)"

fail() { echo "error: $*"; exit 1; }

[ -n "$pid" ] && [ -n "$target" ] && [ -n "$staged" ] || fail "usage"
[ -d "$staged" ] || fail "the staged app is missing: $staged"
[ -d "$target" ] || fail "the running app is missing: $target"

parent=$(dirname "$target")
name=$(basename "$target")

# Wait for the app to exit (30 s); never replace a bundle that is still running.
i=0
while kill -0 "$pid" 2>/dev/null; do
  sleep 0.2
  i=$((i + 1))
  [ "$i" -ge 150 ] && fail "pid $pid is still running"
done

backup="$parent/.$name.previous"
rm -rf "$backup"
mv "$target" "$backup" || fail "couldn't move the old app aside"
if ! mv "$staged" "$target"; then
  mv "$backup" "$target" || true
  fail "couldn't move the update in; restored the old app"
fi
# The app wrote the download itself; drop any quarantine xattr copied from a development zip.
xattr -dr com.apple.quarantine "$target" 2>/dev/null || true

if open -n "$target"; then
  echo "launched $target"
  sleep 2
  rm -rf "$backup"
else
  echo "launch failed; restoring the old app"
  rm -rf "$parent/.$name.failed"
  mv "$target" "$parent/.$name.failed" || true
  if ! mv "$backup" "$target"; then
    # Keep the old bundle under its backup name rather than delete the only working copy.
    echo "warning: couldn't restore; the old app is at $backup"
    exit 1
  fi
  rm -rf "$parent/.$name.failed"
  open -n "$target" 2>/dev/null || true
  fail "the new app didn't launch"
fi
echo "done"
