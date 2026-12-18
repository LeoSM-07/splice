#!/bin/bash
# Render the Rune home-customization mockup scenes offscreen against the local dev Jellyfin fixture.
set -uo pipefail
PORT=18997
MEDIA=/tmp/splice-mockup-jf-media
mkdir -p mockups/home/out
if ! curl -s -o /dev/null --max-time 1 "http://127.0.0.1:$PORT/System/Info/Public"; then
  rm -f /tmp/splice-mockup-jf.log
  (python3 scripts/dev-jellyfin.py --port "$PORT" --media "$MEDIA" >/tmp/splice-mockup-jf.log 2>&1 & echo $! > /tmp/splice-mockup-jf.pid)
  for i in $(seq 1 300); do
    code=$(curl -s -o /dev/null -w "%{http_code}" "http://127.0.0.1:$PORT/System/Info/Public" || true)
    [ "$code" = "200" ] && break
    sleep 0.5
  done
  echo "fixture server: $code after $i tries"
  trap 'kill "$(cat /tmp/splice-mockup-jf.pid)" 2>/dev/null || true' EXIT
fi
export SPLICE_TEST_SERVER="http://127.0.0.1:$PORT"
# The shared laptop target dir is used by other agents' branches concurrently; keep an isolated
# APFS clone so our crate metadata can never be mixed up with theirs.
SHARED="$HOME/Library/Caches/splice-agent-target"
MOCK_TARGET="$HOME/Library/Caches/splice-agent-target-mockups"
if [ ! -d "$MOCK_TARGET" ]; then cp -cR "$SHARED" "$MOCK_TARGET" 2>/dev/null || cp -R "$SHARED" "$MOCK_TARGET"; fi
export CARGO_TARGET_DIR="$MOCK_TARGET"
touch crates/splice-core/src/api.rs crates/splice-core/src/lib.rs
cargo build --bin splice 2>&1 | grep -E "^(error|warning: `splice`|    Finished)" -A8 | head -40
BIN="$CARGO_TARGET_DIR/debug/splice"
PREFIX="${1:-}"
while read -r scene out size scale chrome; do
  [ -z "$scene" ] && continue
  [ -n "$PREFIX" ] && [[ "$scene" != ${PREFIX}* ]] && continue
  args=(--scene "$scene" --snap "mockups/home/out/$out" --size "$size" --scale "$scale" --theme dark --settle)
  [ "$chrome" = "1" ] && args+=(--chrome)
  started=$(date +%s)
  "$BIN" "${args[@]}" >"/tmp/mock-$scene.log" 2>&1
  rc=$?
  echo "$scene -> $out rc=$rc $(( $(date +%s) - started ))s $(grep -m1 -E 'rune: duplicate|rune: chrome' "/tmp/mock-$scene.log" | cut -c1-110 || true)"
  [ $rc -ne 0 ] && tail -20 "/tmp/mock-$scene.log"
done < mockups/home/scenes.txt
tar -czf mockups/home/out.tgz -C mockups/home out
