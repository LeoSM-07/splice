#!/usr/bin/env bash
# Build Splice (Web) — the wasm32 MVP — into a static folder and say how to open it.
#
#   scripts/web-build.sh                 release build into dist/
#   scripts/web-build.sh --dev           fast unoptimized build
#   scripts/web-build.sh --serve         build, then serve dist/ on http://localhost:8080
#   scripts/web-build.sh --out DIR       another output folder
#
# Requires: the wasm32-unknown-unknown target for the build toolchain and a wasm-bindgen CLI
# whose version matches Cargo.lock (`cargo install wasm-bindgen-cli --version <lock> --locked`).
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

out=dist
serve=false
dev=false
port=8080
while (($#)); do
    case "$1" in
        --out) out=${2:?--out needs a directory}; shift 2 ;;
        --serve) serve=true; shift ;;
        --port) port=${2:?--port needs a number}; shift 2 ;;
        --dev) dev=true; shift ;;
        -h|--help) sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
done

# This app pins Rune d81a070, whose dependency set needs Rust 1.96+. Prefer the toolchain Rune
# uses when it is installed; RUSTC is set alongside Cargo so a Homebrew `cargo` still finds the
# matching compiler.
toolchain=${SPLICE_WEB_TOOLCHAIN:-1.99.1}
cargo=$(rustup which --toolchain "$toolchain" cargo 2>/dev/null || command -v cargo)
rustc=$(rustup which --toolchain "$toolchain" rustc 2>/dev/null || command -v rustc)
export RUSTC=$rustc
if ! "$rustc" --print target-list | grep -qx wasm32-unknown-unknown; then
    echo "the build toolchain does not know wasm32-unknown-unknown" >&2
    exit 2
fi
if ! rustup target list --installed --toolchain "$toolchain" 2>/dev/null | grep -qx wasm32-unknown-unknown; then
    echo "Installing the wasm32 target for $toolchain…"
    rustup target add --toolchain "$toolchain" wasm32-unknown-unknown
fi

lock_version=$(python3 -c 'import sys,tomllib; print(next(p["version"] for p in tomllib.load(open("Cargo.lock","rb"))["package"] if p["name"]=="wasm-bindgen"))')
if ! command -v wasm-bindgen >/dev/null || [[ $(wasm-bindgen --version) != "wasm-bindgen $lock_version" ]]; then
    echo "wasm-bindgen $lock_version is required. Install it with:" >&2
    echo "  cargo install wasm-bindgen-cli --version $lock_version --locked" >&2
    exit 2
fi

if $dev; then
    echo "Building Splice (Web) (wasm32, dev)…"
    "$cargo" build --target wasm32-unknown-unknown --lib
    wasm=target/wasm32-unknown-unknown/debug/splice.wasm
else
    echo "Building Splice (Web) (wasm32, release)…"
    CARGO_PROFILE_RELEASE_OPT_LEVEL=${CARGO_PROFILE_RELEASE_OPT_LEVEL:-s} \
    CARGO_PROFILE_RELEASE_LTO=${CARGO_PROFILE_RELEASE_LTO:-thin} \
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS=${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-1} \
    CARGO_PROFILE_RELEASE_DEBUG=${CARGO_PROFILE_RELEASE_DEBUG:-0} \
    CARGO_PROFILE_RELEASE_STRIP=${CARGO_PROFILE_RELEASE_STRIP:-debuginfo} \
    "$cargo" build --target wasm32-unknown-unknown --lib --release
    wasm=target/wasm32-unknown-unknown/release/splice.wasm
fi

rm -rf "$out"
mkdir -p "$out"
# Workers Static Assets caps each file at 25 MiB. The release wasm is ~28 MiB with the debug
# `name` section that wasm-bindgen carries over (Rune's monomorphised generics make it ~9 MiB);
# drop it and the producers telemetry section so dist/ fits without changing the code.
wasm-bindgen --target web --out-dir "$out" --out-name app --no-typescript \
    --remove-name-section --remove-producers-section "$wasm"

# Rune's embedded fonts are a Latin/Greek/Cyrillic subset; the full faces beside app.js are
# fetched after the first frame for anything else. Without them the app still draws.
rune_assets=$(find "${CARGO_HOME:-$HOME/.cargo}/git/checkouts" -path '*/d81a070/crates/rune/assets/web/Inter-*.ttf' 2>/dev/null | head -1)
if [[ -n $rune_assets ]]; then
    cp "${rune_assets%/*}"/Inter-*.ttf "$out"/
fi

# hls.js: vendored beside the app, so playback has no runtime CDN dependency and a strict CSP
# needs no third-party script origin. The light build carries the HLS/MSE path this player uses;
# it is fetched once into a cache (target/ is gitignored) and its bytes are checked against the
# pinned digest below every build. Bump both together when upgrading.
hls_version=1.6.15
hls_sha256=9467b9a3278bce740773e59423409a02fbcbb8dc668371f17198b18c2a1ab336
hls_url="https://cdn.jsdelivr.net/npm/hls.js@$hls_version/dist/hls.light.min.js"
hls_cache="${SPLICE_WEB_CACHE:-target/web-cache}/hls-$hls_version.light.min.js"

sha256_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    else
        shasum -a 256 "$1" | awk '{print $1}'
    fi
}

if [[ ! -f $hls_cache ]] || [[ $(sha256_file "$hls_cache") != "$hls_sha256" ]]; then
    if ! command -v curl >/dev/null 2>&1; then
        echo "curl is needed once to fetch hls.js $hls_version" >&2
        exit 2
    fi
    echo "Fetching hls.js $hls_version (light, minified)…"
    mkdir -p "${hls_cache%/*}"
    rm -f "$hls_cache"
    curl -fsSL --retry 3 --connect-timeout 10 -o "$hls_cache" "$hls_url"
    if [[ $(sha256_file "$hls_cache") != "$hls_sha256" ]]; then
        rm -f "$hls_cache"
        echo "hls.js did not match the pinned sha256; refusing to vendor it." >&2
        exit 2
    fi
fi
cp "$hls_cache" "$out/hls.light.min.js"

cat > "$out/index.html" <<'HTML'
<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<meta name="color-scheme" content="dark">
<title>Splice (Web)</title>
<style>
    html, body { margin: 0; width: 100%; height: 100%; overflow: hidden; background: #080808; overscroll-behavior: none; touch-action: pinch-zoom; }
    #status { font: 15px system-ui, sans-serif; color: #bbb; padding: 24px; }
    #status a { color: #7aa2f7; }
    :focus-visible { outline: 2px solid Highlight; outline-offset: 2px; }
</style>
<main id="status" aria-live="polite">Loading Splice…</main>
<script type="module">
if (new URLSearchParams(location.search).has('automation')) globalThis.RUNE_AUTOMATION = true;
import init, { start } from './app.js';
try {
    await init();
    // The app owns the canvas and never returns; remove the loading note first.
    document.querySelector('#status').remove();
    start();
} catch (error) {
    const status = document.querySelector('#status');
    status.textContent = String(error);
    console.error(error);
}
</script>
</html>
HTML

echo
echo "Built $out/"
echo "Serve it (WebGPU needs localhost or HTTPS; the WebGL2 fallback is compiled in):"
echo "  python3 -m http.server $port --directory $out"
echo "  open http://localhost:$port/"
echo
echo "Video uses the browser's decoder and Jellyfin HLS through the vendored hls.js; downloads are a desktop feature. See docs/web-mvp.md."

if $serve; then
    echo
    echo "Serving http://localhost:$port/ — Ctrl-C to stop."
    exec python3 -m http.server "$port" --directory "$out"
fi
