#!/usr/bin/env bash
# Build Splice (Web) — the wasm32 MVP — into a static folder and say how to open it.
#
#   scripts/web-build.sh                 release build into dist/
#   scripts/web-build.sh --dev           fast unoptimized build
#   scripts/web-build.sh --serve         build, then serve dist/ on http://localhost:8080
#   scripts/web-build.sh --out DIR       another output folder (not /, ., .., $HOME, or the repo)
#
# Requires: the wasm32-unknown-unknown target for the build toolchain and a wasm-bindgen CLI
# whose version matches Cargo.lock (`cargo install wasm-bindgen-cli --version <lock> --locked`).
#
# The app's JS, wasm, snippets, fonts and hls.js are content-hashed into v/<hash>/ so Cloudflare
# can serve them immutable; the generated sw.js caches that directory (plus index.html) so a
# refresh is served from the browser cache, and _headers sets the cache policy/Content-Type.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"
target_dir=${CARGO_TARGET_DIR:-$root/target}

# Public origin for the canonical and Open Graph URLs: the custom domain in cloudflare.config.ts
# (SPLICE_WEB_SITE_URL overrides it, e.g. for a preview). og:image is variant B (web/og/og-b.html:
# brand over a cropped app window); the minimal variant A ships alongside as og-image-a.png.
site_url=${SPLICE_WEB_SITE_URL:-https://splice.leomindlin.xyz}
# The release identity stamped into index.html, sw.js and version.json. It changes on every
# release (Cargo.toml version plus the commit being deployed), and the running page compares it
# with /version.json to notice a new deploy. SPLICE_WEB_VERSION/SPLICE_WEB_BUILD are for tests.
web_version=${SPLICE_WEB_VERSION:-$(python3 - "$root/Cargo.toml" <<'PY'
import sys, tomllib
with open(sys.argv[1], "rb") as fh:
    print(tomllib.load(fh)["package"]["version"])
PY
)}
commit_sha=${GITHUB_SHA:-$(git -C "$root" rev-parse HEAD 2>/dev/null || echo local)}
commit_short=${commit_sha:0:7}
web_build=${SPLICE_WEB_BUILD:-"$web_version+$commit_short"}
og_image=og-image.png
og_image_alt="Splice app icon and wordmark on a black background, above a cropped view of the app window with its Home, Movies and Shows tabs."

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
        -h|--help) sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
done

# Refuse dangerous output paths before anything builds or deletes. Symlinks and relative
# segments are resolved with realpath; the repo root and its ancestors are never valid outputs.
out_abs=$(python3 -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "$out")
repo_abs=$(python3 -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "$root")
home_abs=$(python3 -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "$HOME")
case "/$out/" in
    */../*) echo "refusing unsafe --out path containing '..': $out" >&2; exit 2 ;;
esac
if [[ -z $out || $out == / || $out == . || $out == .. || $out_abs == / ||
      $out_abs == "$home_abs" || $out_abs == "$repo_abs" || $out_abs == "$(dirname -- "$repo_abs")" ||
      $repo_abs == "$out_abs"/* ]]; then
    echo "refusing unsafe --out path: '$out'" >&2
    exit 2
fi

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
    wasm="$target_dir/wasm32-unknown-unknown/debug/splice.wasm"
else
    echo "Building Splice (Web) (wasm32, release)…"
    CARGO_PROFILE_RELEASE_OPT_LEVEL=${CARGO_PROFILE_RELEASE_OPT_LEVEL:-z} \
    CARGO_PROFILE_RELEASE_LTO=${CARGO_PROFILE_RELEASE_LTO:-fat} \
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS=${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-1} \
    CARGO_PROFILE_RELEASE_DEBUG=${CARGO_PROFILE_RELEASE_DEBUG:-0} \
    CARGO_PROFILE_RELEASE_STRIP=${CARGO_PROFILE_RELEASE_STRIP:-debuginfo} \
    CARGO_PROFILE_RELEASE_PANIC=${CARGO_PROFILE_RELEASE_PANIC:-abort} \
    "$cargo" build --target wasm32-unknown-unknown --lib --release
    wasm="$target_dir/wasm32-unknown-unknown/release/splice.wasm"
fi

rm -rf -- "$out"
mkdir -p "$out"
# Workers Static Assets caps each file at 25 MiB. The release wasm is ~28 MiB with the debug
# `name` section that wasm-bindgen carries over (Rune's monomorphised generics make it ~9 MiB);
# drop it and the producers telemetry section so dist/ fits without changing the code.
wasm-bindgen --target web --out-dir "$out" --out-name app --no-typescript \
    --remove-name-section --remove-producers-section "$wasm"

# Rune's embedded fonts are a Latin/Greek/Cyrillic subset; the full faces beside app.js are
# fetched after the first frame for anything else. Without them the app still draws. Prefer the
# vendored Rune crate (third_party/rune) and fall back to Cargo's pinned git checkout.
rune_assets_dir="$root/third_party/rune/crates/rune/assets/web"
if [[ ! -d $rune_assets_dir ]]; then
    rune_assets_dir=$(find "${CARGO_HOME:-$HOME/.cargo}/git/checkouts" -path '*/d81a070/crates/rune/assets/web' -type d 2>/dev/null | head -1)
fi
if [[ -n $rune_assets_dir && -d $rune_assets_dir ]]; then
    cp "$rune_assets_dir"/Inter-*.ttf "$out"/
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
# Serve the generated web-edition notices as plain text (the in-app dialog links to it).
cp THIRD-PARTY-NOTICES.web.txt "$out/third-party-notices.txt"

# Third-party notices, served at /THIRD-PARTY-NOTICES.txt; absent until the notices file is generated.
if [[ -f THIRD-PARTY-NOTICES.txt ]]; then
    cp THIRD-PARTY-NOTICES.txt "$out/THIRD-PARTY-NOTICES.txt"
fi

# Social-share cards and icons. Rendered and committed under web/og/ (re-run web/og/render.py after
# editing its templates), so the build itself needs no browser; copied here beside index.html.
for asset in og-image.png og-image-a.png avatar.png apple-touch-icon.png \
             favicon.ico favicon.svg favicon-16x16.png favicon-32x32.png; do
    cp "web/og/$asset" "$out/$asset"
done

# Everything the app loads is content-hashed into v/<hash>/: app.js resolves app_bg.wasm,
# snippets and the on-demand Inter faces relative to import.meta.url (or the advertised asset
# base for hls.js), so they travel together. A change to any of them changes the directory and
# busts the immutable HTTP cache and the service worker cache.
asset_hash=$(python3 - "$out" <<'PY'
import hashlib, os, sys
root = sys.argv[1]
names = []
for top in ("app.js", "app_bg.wasm", "snippets", "hls.light.min.js"):
    p = os.path.join(root, top)
    if os.path.isfile(p):
        names.append(top)
    elif os.path.isdir(p):
        for dp, dn, fn in os.walk(p):
            for f in fn:
                names.append(os.path.relpath(os.path.join(dp, f), root).replace(os.sep, "/"))
for f in os.listdir(root):
    if f.startswith("Inter-") and f.endswith(".ttf"):
        names.append(f)
h = hashlib.sha256()
for name in sorted(set(names)):
    h.update(name.encode())
    h.update(b"\0")
    with open(os.path.join(root, name), "rb") as fh:
        h.update(fh.read())
    h.update(b"\0")
print(h.hexdigest()[:16])
PY
)
asset_dir="v/$asset_hash"
mkdir -p "$out/$asset_dir"
mv "$out/app.js" "$out/app_bg.wasm" "$out/snippets" "$out/$asset_dir/"
for f in "$out"/Inter-*.ttf "$out"/hls.light.min.js; do
    [[ -e $f ]] && mv "$f" "$out/$asset_dir/"
done

cat > "$out/index.html" <<'HTML'
<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<meta name="color-scheme" content="dark">
<title>Splice — A minimal Jellyfin client</title>
<meta name="description" content="A minimal Jellyfin client for the web. Sign in to your Jellyfin server to browse and watch your library.">
<meta name="theme-color" content="#080808">
<link rel="canonical" href="__SITE_URL__/">
<link rel="icon" href="/favicon.ico" sizes="any">
<link rel="icon" href="/favicon.svg" type="image/svg+xml">
<link rel="icon" href="/favicon-32x32.png" type="image/png" sizes="32x32">
<link rel="icon" href="/favicon-16x16.png" type="image/png" sizes="16x16">
<link rel="apple-touch-icon" sizes="180x180" href="/apple-touch-icon.png">
<link rel="modulepreload" href="__ASSET_BASE__app.js">
<link rel="preload" href="__ASSET_BASE__app_bg.wasm" as="fetch" type="application/wasm" crossorigin>
<script>globalThis.__SPLICE_ASSET_BASE__ = "__ASSET_BASE__"; globalThis.__SPLICE_VERSION__ = "__VERSION__"; globalThis.__SPLICE_BUILD__ = "__BUILD__";</script>
<meta property="og:type" content="website">
<meta property="og:site_name" content="Splice">
<meta property="og:title" content="Splice — A minimal Jellyfin client">
<meta property="og:description" content="A minimal Jellyfin client for the web. Sign in to your Jellyfin server to browse and watch your library.">
<meta property="og:url" content="__SITE_URL__/">
<meta property="og:image" content="__SITE_URL__/__OG_IMAGE__">
<meta property="og:image:type" content="image/png">
<meta property="og:image:width" content="1200">
<meta property="og:image:height" content="630">
<meta property="og:image:alt" content="__OG_IMAGE_ALT__">
<meta name="twitter:card" content="summary_large_image">
<meta name="twitter:title" content="Splice — A minimal Jellyfin client">
<meta name="twitter:description" content="A minimal Jellyfin client for the web. Sign in to your Jellyfin server to browse and watch your library.">
<meta name="twitter:image" content="__SITE_URL__/__OG_IMAGE__">
<meta name="twitter:image:alt" content="__OG_IMAGE_ALT__">
<style>
    html, body { margin: 0; width: 100%; height: 100%; overflow: hidden; background: #080808; overscroll-behavior: none; touch-action: pinch-zoom; color-scheme: dark; }
    #status { position: fixed; inset: 0; z-index: 1000; display: none; align-items: center; justify-content: center; box-sizing: border-box; padding: 32px 24px; background: #080808; color: #e8e8e8; font: 15px/1.5 system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; overflow: auto; }
    #status.visible { display: flex; }
    #status.skeleton { display: block; padding: 0; overflow: hidden; pointer-events: none; }
    #status .sk-pulse { animation: sk-pulse 1.4s ease-in-out infinite; }
    @keyframes sk-pulse { 0%, 100% { opacity: 0.62; } 50% { opacity: 1; } }
    @media (prefers-reduced-motion: reduce) { #status .sk-pulse { animation: none; } }
    #status .sk-home { display: flex; flex-direction: column; width: 100%; height: 100%; background: #080808; }
    #status .sk-bar { display: flex; align-items: center; justify-content: space-between; height: 52px; padding: 0 16px; box-sizing: border-box; flex: none; }
    #status .sk-word { width: 42px; height: 12px; border-radius: 4px; background: #262626; }
    #status .sk-tabs { display: flex; align-items: center; gap: 6px; }
    #status .sk-tab { width: 82px; height: 30px; border-radius: 8px; background: #1e1e1e; }
    #status .sk-tab:first-child { background: #2a2a2a; }
    #status .sk-search { width: 190px; height: 30px; border-radius: 8px; background: #1a1a1a; }
    #status .sk-panel { flex: 1; margin: 0 8px 8px; padding: 24px 18px; box-sizing: border-box; border: 1px solid #1f1f1f; border-radius: 12px; background: #0b0b0b; overflow: hidden; }
    #status .sk-rowhead { width: 150px; height: 17px; border-radius: 5px; background: #242424; margin: 0 0 15px 8px; }
    #status .sk-rowhead.short { width: 92px; margin-top: 34px; }
    #status .sk-cards { display: flex; gap: 17px; padding: 0 8px; }
    #status .sk-card { width: 151px; flex: none; }
    #status .sk-poster { width: 151px; height: 230px; border-radius: 8px; background: #1d1d1d; }
    #status .sk-line { height: 10px; border-radius: 4px; background: #202020; margin-top: 10px; }
    #status .sk-line.short { width: 70%; }
    #status .sk-auth { display: flex; align-items: center; justify-content: center; width: 100%; height: 100%; background: #080808; }
    #status .sk-auth-card { width: 380px; max-width: calc(100vw - 48px); padding: 24px; box-sizing: border-box; border: 1px solid #1f1f1f; border-radius: 12px; background: #0d0d0d; }
    #status .sk-auth-card .sk-title { width: 106px; height: 23px; border-radius: 5px; background: #262626; margin-bottom: 14px; }
    #status .sk-auth-card .sk-lead { width: 82%; height: 12px; border-radius: 4px; background: #1d1d1d; margin-bottom: 20px; }
    #status .sk-auth-card .sk-field { width: 100%; height: 40px; border-radius: 8px; background: #1a1a1a; margin-bottom: 14px; box-sizing: border-box; }
    #status .sk-auth-card .sk-button { width: 100%; height: 38px; border-radius: 8px; background: #242424; box-sizing: border-box; }
    #status .screen { width: 100%; max-width: 460px; display: flex; flex-direction: column; align-items: center; gap: 10px; text-align: center; }
    #status .logo { width: 64px; height: 64px; margin-bottom: 4px; flex: none; }
    #status .logo svg { display: block; width: 100%; height: 100%; }
    #status h1 { margin: 0; color: #f4f4f4; font-size: 22px; font-weight: 600; line-height: 1.25; letter-spacing: -0.01em; }
    #status .lead { margin: 0; color: #a3a3a3; }
    #status .support { width: 100%; margin-top: 10px; padding: 14px 16px; box-sizing: border-box; border: 1px solid #242424; border-radius: 12px; background: #101010; color: #cfcfcf; font-size: 14px; }
    #status .support .label { margin: 0 0 8px; color: #808080; font-size: 11px; font-weight: 600; letter-spacing: 0.08em; text-transform: uppercase; }
    #status .support ul { margin: 0; padding: 0; list-style: none; display: flex; flex-wrap: wrap; justify-content: center; gap: 6px 18px; }
    #status .support li { white-space: nowrap; }
    #status .support .note { margin: 10px 0 0; color: #7d7d7d; font-size: 12px; }
    #status .button { display: inline-flex; align-items: center; justify-content: center; margin-top: 10px; padding: 9px 18px; border: 0; border-radius: 8px; background: #f0f0f0; color: #080808; font: 600 14px/1.2 system-ui, sans-serif; text-decoration: none; cursor: pointer; }
    #status .button:hover { background: #fff; }
    #status details { width: 100%; margin-top: 14px; color: #888; font-size: 12px; text-align: left; }
    #status details summary { cursor: pointer; text-align: center; user-select: none; }
    #status details pre { margin: 8px 0 0; padding: 10px 12px; border: 1px solid #222; border-radius: 8px; background: #0d0d0d; color: #a0a0a0; font: 11px/1.5 ui-monospace, SFMono-Regular, Menlo, monospace; white-space: pre-wrap; overflow-wrap: anywhere; max-height: 180px; overflow: auto; }
    :focus-visible { outline: 2px solid Highlight; outline-offset: 2px; }
</style>
<main id="status" aria-live="polite"></main>
<template id="logo-mark">
<!-- Splice app mark, cropped as in web/og/favicon.svg (source: macos/AppIcon.svg). Inline so it
     renders before any asset request can resolve. -->
<svg xmlns="http://www.w3.org/2000/svg" viewBox="100 100 824 824" aria-hidden="true">
<defs>
    <linearGradient id="logo-slab" x1="0" y1="100" x2="0" y2="924" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#2A2A2A"/>
      <stop offset="1" stop-color="#121212"/>
    </linearGradient>
    <linearGradient id="logo-rim" x1="0" y1="100" x2="0" y2="924" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#FFFFFF" stop-opacity="0.16"/>
      <stop offset="0.5" stop-color="#FFFFFF" stop-opacity="0.03"/>
      <stop offset="1" stop-color="#FFFFFF" stop-opacity="0.06"/>
    </linearGradient>
    <linearGradient id="logo-back" x1="0" y1="232" x2="0" y2="736" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#6A6A6A"/>
      <stop offset="1" stop-color="#3E3E3E"/>
    </linearGradient>
    <linearGradient id="logo-front" x1="0" y1="288" x2="0" y2="792" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#F2F2F2"/>
      <stop offset="1" stop-color="#ABABAB"/>
    </linearGradient>
    <linearGradient id="logo-edge" x1="0" y1="288" x2="0" y2="792" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#FFFFFF" stop-opacity="0.9"/>
      <stop offset="0.25" stop-color="#FFFFFF" stop-opacity="0"/>
    </linearGradient>
    <linearGradient id="logo-play" x1="0" y1="437" x2="0" y2="643" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#5CACFF"/>
      <stop offset="1" stop-color="#2F7FE3"/>
    </linearGradient>
</defs>
<rect x="100" y="100" width="824" height="824" rx="185" fill="url(#logo-slab)"/>
<rect x="101.5" y="101.5" width="821" height="821" rx="183.5" fill="none" stroke="url(#logo-rim)" stroke-width="3"/>
<rect x="360" y="232" width="360" height="504" rx="52" fill="url(#logo-back)"/>
<rect x="304" y="288" width="360" height="504" rx="52" fill="url(#logo-front)" stroke="#161616" stroke-width="16"/>
<rect x="313.5" y="297.5" width="341" height="485" rx="42.5" fill="none" stroke="url(#logo-edge)" stroke-width="3"/>
<path d="M446 455 L446 625 L566 540 Z" fill="url(#logo-play)" stroke="url(#logo-play)" stroke-width="36" stroke-linejoin="round"/>
</svg>
</template>
<script type="module">
if (new URLSearchParams(location.search).has('automation')) globalThis.RUNE_AUTOMATION = true;

const status = document.querySelector('#status');
let placeholderTimer = null;

function node(tag, className, text) {
    const el = document.createElement(tag);
    if (className) el.className = className;
    if (text !== undefined) el.textContent = text;
    return el;
}

function hasSavedSession() {
    try {
        const raw = localStorage.getItem('splice:profiles.json');
        if (!raw) return false;
        const data = JSON.parse(raw);
        const servers = Array.isArray(data.servers) ? data.servers : [];
        return servers.some((s) => s && s.active && Array.isArray(s.list) &&
            s.list.some((p) => p && p.user_id === s.active));
    } catch (error) {
        return false;
    }
}

function showSkeleton() {
    if (!status.isConnected) return;
    let root;
    if (hasSavedSession()) {
        root = node('div', 'sk-home');
        const bar = node('div', 'sk-bar');
        bar.append(node('div', 'sk-word sk-pulse'));
        const tabs = node('div', 'sk-tabs');
        tabs.append(node('span', 'sk-tab sk-pulse'), node('span', 'sk-tab sk-pulse'), node('span', 'sk-tab sk-pulse'));
        bar.append(tabs, node('div', 'sk-search sk-pulse'));
        const panel = node('div', 'sk-panel');
        panel.append(node('div', 'sk-rowhead sk-pulse'));
        const cards = (count) => {
            const row = node('div', 'sk-cards');
            for (let i = 0; i < count; i++) {
                const card = node('div', 'sk-card');
                card.append(node('div', 'sk-poster sk-pulse'), node('div', 'sk-line sk-pulse'), node('div', 'sk-line short sk-pulse'));
                row.append(card);
            }
            return row;
        };
        panel.append(cards(3), node('div', 'sk-rowhead short sk-pulse'), cards(1));
        root.append(bar, panel);
    } else {
        root = node('div', 'sk-auth');
        const card = node('div', 'sk-auth-card');
        card.append(
            node('div', 'sk-title sk-pulse'),
            node('div', 'sk-lead sk-pulse'),
            node('div', 'sk-field sk-pulse'),
            node('div', 'sk-button sk-pulse'),
        );
        root.append(card);
    }
    status.replaceChildren(root);
    status.classList.remove('visible');
    status.classList.add('skeleton', 'visible');
}

// The inline skeleton is only revealed if startup has not presented its first frame within
// 180 ms. Rust removes #status in its on_ready callback (after the first frame), so a cached
// start that beats the timer never shows anything at all.
placeholderTimer = setTimeout(showSkeleton, 180);

function screen(title, message) {
    clearTimeout(placeholderTimer);
    if (!status.isConnected) document.body.append(status);
    status.classList.remove('skeleton');
    status.classList.add('visible');
    status.replaceChildren();
    const root = node('section', 'screen');
    const logo = node('div', 'logo');
    logo.setAttribute('aria-hidden', 'true');
    logo.append(document.querySelector('#logo-mark').content.cloneNode(true));
    root.append(logo, node('h1', '', title), node('p', 'lead', message));
    status.append(root);
    return root;
}

function showUnsupported() {
    const root = screen(
        'Splice needs a newer browser',
        "Your browser doesn't support a feature Splice needs.",
    );
    const support = node('div', 'support');
    support.append(node('p', 'label', 'Supported browsers'));
    const list = node('ul');
    for (const name of ['Chrome / Edge 137+', 'Firefox 153+', 'Safari 27+ (iOS 27+)']) {
        list.append(node('li', '', name));
    }
    support.append(list, node('p', 'note', 'Requires WebAssembly JSPI and WebGPU or WebGL2.'));
    const link = node('a', 'button', 'Download Chrome');
    link.href = 'https://www.google.com/chrome/';
    link.target = '_blank';
    link.rel = 'noopener noreferrer';
    root.append(support, link);
}

function showError(error) {
    const root = screen(
        'Something went wrong loading Splice',
        "Splice couldn't finish starting. Reloading usually fixes it.",
    );
    const reload = node('button', 'button', 'Reload');
    reload.type = 'button';
    reload.addEventListener('click', () => location.reload());
    const details = node('details');
    const summary = node('summary', '', 'Details');
    const pre = node('pre');
    pre.textContent = String((error && (error.stack || error.message)) || error);
    details.append(summary, pre);
    root.append(reload, details);
}

function hasJspi() {
    return typeof WebAssembly === 'object' && WebAssembly !== null &&
        typeof WebAssembly.Suspending === 'function' &&
        typeof WebAssembly.promising === 'function';
}

function hasGraphics() {
    try {
        if (typeof navigator === 'object' && navigator !== null && 'gpu' in navigator && navigator.gpu) return true;
    } catch (error) {}
    if (typeof WebGL2RenderingContext === 'undefined') return false;
    try {
        const gl = document.createElement('canvas').getContext('webgl2');
        if (!gl) return false;
        const lose = gl.getExtension('WEBGL_lose_context');
        if (lose) lose.loseContext();
        return true;
    } catch (error) {
        return false;
    }
}

// Check capabilities before downloading or instantiating the wasm module. JSPI is used by
// Rune's task fibers and the `start` export; without it app.js throws a raw TypeError on the
// WebAssembly.Suspending constructor. The GPU probe accepts WebGPU or the compiled-in WebGL2
// fallback.
if (!hasJspi()) {
    showUnsupported();
} else {
    try {
        const { default: init, start } = await import('__ASSET_BASE__app.js');
        const initPromise = init();
        // Let the wasm fetch/streaming compilation begin before the synchronous WebGL probe.
        await new Promise((resolve) => setTimeout(resolve, 0));
        if (!hasGraphics()) {
            showUnsupported();
            initPromise.catch(() => {});
        } else {
            // Register the asset cache worker once the app has presented its first frame (Rust's
            // on_ready removes #status). Registering after the first frame keeps cache filling
            // off the startup path, and the worker serves hashed assets cache-first on refreshes.
            const watchReady = () => {
                if (document.getElementById('status')) return;
                observer.disconnect();
                if ('serviceWorker' in navigator) {
                    navigator.serviceWorker.register('/sw.js', { updateViaCache: 'none' }).catch(() => {});
                }
            };
            const observer = new MutationObserver(watchReady);
            observer.observe(document.documentElement, { childList: true, subtree: true });
            await initPromise;
            await start();
        }
    } catch (error) {
        showError(error);
        console.error(error);
    }
}
</script>
</html>
HTML

# Fill the canonical/Open Graph/asset placeholder (the heredoc is quoted so its JS stays literal).
sed -e "s|__SITE_URL__|$site_url|g" -e "s|__OG_IMAGE__|$og_image|g" -e "s|__OG_IMAGE_ALT__|$og_image_alt|g" \
    -e "s|__ASSET_BASE__|/$asset_dir/|g" -e "s|__VERSION__|$web_version|g" -e "s|__BUILD__|$web_build|g" \
    "$out/index.html" > "$out/index.html.tmp"
mv "$out/index.html.tmp" "$out/index.html"

# The deployed release identity: tiny, revalidated on every check, never cached stale.
python3 - "$out/version.json" "$web_version" "$web_build" <<'PY'
import json, sys
path, version, build = sys.argv[1:4]
with open(path, "w") as fh:
    json.dump({"version": version, "build": build}, fh, separators=(",", ":"))
    fh.write("\n")
PY

# The service worker precaches the shell and the hashed startup assets (JS, wasm, snippets —
# already in the browser's HTTP cache by the time the app registers it after its first frame).
# Latin/Greek/Cyrillic full fonts and hls.js are fetched into the same cache lazily on use.
precache=$(python3 - "$out" "$asset_dir" <<'PY'
import json, os, sys
root, ad = sys.argv[1], sys.argv[2]
items = ["/"]
files = []
for dp, dn, fn in os.walk(os.path.join(root, ad)):
    for f in fn:
        files.append(os.path.relpath(os.path.join(dp, f), root).replace(os.sep, "/"))
for rel in sorted(files):
    if rel.endswith(".ttf") or rel.endswith("/hls.light.min.js"):
        continue
    items.append("/" + rel)
print(json.dumps(items))
PY
)
python3 - "$out/sw.js" "$web_build" "$precache" <<'PY'
import sys
path, version, precache = sys.argv[1:4]
worker = """// Generated by scripts/web-build.sh. Cache-first for the content-hashed app assets, network-first
// for the HTML shell, and it activates as soon as a new build is installed so an open page can
// move to the new release without a hard refresh.
const VERSION = '%s';
const CACHE = 'splice-' + VERSION;
const PRECACHE = %s;

self.addEventListener('install', (event) => {
    event.waitUntil((async () => {
        const cache = await caches.open(CACHE);
        await cache.addAll(PRECACHE);
        await self.skipWaiting();
    })());
});

self.addEventListener('activate', (event) => {
    event.waitUntil((async () => {
        const keys = await caches.keys();
        await Promise.all(keys
            .filter((key) => key.startsWith('splice-') && key !== CACHE)
            .map((key) => caches.delete(key)));
        await self.clients.claim();
    })());
});

self.addEventListener('message', (event) => {
    if (event.data && event.data.type === 'SKIP_WAITING') self.skipWaiting();
});

self.addEventListener('fetch', (event) => {
    const req = event.request;
    if (req.method !== 'GET') return;
    const url = new URL(req.url);
    if (url.origin !== self.location.origin) return;
    if (url.pathname === '/sw.js' || url.pathname === '/version.json' || url.pathname === '/_headers') return;
    if (req.mode === 'navigate') {
        event.respondWith((async () => {
            try {
                const res = await fetch(url.href, { cache: 'no-cache', credentials: 'same-origin' });
                if (res && res.ok) {
                    const cache = await caches.open(CACHE);
                    await cache.put('/', res.clone());
                    return res;
                }
            } catch (error) {}
            const cache = await caches.open(CACHE);
            const cached = await cache.match('/', { ignoreVary: true })
                || await cache.match('/index.html', { ignoreVary: true });
            if (cached) return cached;
            return fetch(req);
        })());
        return;
    }
    if (url.pathname.startsWith('/v/')) {
        event.respondWith((async () => {
            const cache = await caches.open(CACHE);
            const cached = await cache.match(req, { ignoreVary: true });
            if (cached) return cached;
            const res = await fetch(req);
            if (res.ok) await cache.put(req, res.clone());
            return res;
        })());
    }
});
""" % (version, precache)
with open(path, "w") as fh:
    fh.write(worker)
PY

# Cloudflare Workers Static Assets reads _headers from the assets directory. Hashed files never
# change at their URL and are cached for a year; the shell, the worker and the version manifest
# revalidate so a deploy is picked up, and the wasm MIME type is explicit for streaming.
cat > "$out/_headers" <<HEADERS
/index.html
  Cache-Control: public, max-age=0, must-revalidate
/
  Cache-Control: public, max-age=0, must-revalidate
/sw.js
  Cache-Control: no-cache
/version.json
  Cache-Control: no-cache
/$asset_dir/*
  Cache-Control: public, max-age=31536000, immutable
/$asset_dir/app_bg.wasm
  Content-Type: application/wasm
HEADERS

echo
echo "Built $out/"
echo "Serve it (WebGPU needs localhost or HTTPS; the WebGL2 fallback is compiled in):"
echo "  python3 -m http.server $port --bind 127.0.0.1 --directory $out"
echo "  open http://localhost:$port/"
echo
echo "Video uses the browser's decoder and Jellyfin HLS through the vendored hls.js; downloads are a desktop feature. See docs/web-mvp.md."

if $serve; then
    echo
    echo "Serving http://localhost:$port/ — Ctrl-C to stop."
    exec python3 -m http.server "$port" --bind 127.0.0.1 --directory "$out"
fi
