#!/usr/bin/env bash
# Build the web MVP and publish it to Cloudflare Workers (splice.leomindlin.xyz).
#
#   scripts/web-deploy.sh                release build, then `cf build` and `cf deploy --prebuilt`
#   scripts/web-deploy.sh --dev          fast unoptimized build, then deploy
#   scripts/web-deploy.sh --dry-run      build, then show what would be uploaded
#
# Authentication: set CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID in the environment, or run
# `npx cf auth login` once. The Worker, its custom domain and the SPA fallback live in
# cloudflare.config.ts; the assets directory lives in wrangler.config.ts.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

dry_run=false
build_args=()
for arg in "$@"; do
    case "$arg" in
        --dry-run) dry_run=true ;;
        *) build_args+=("$arg") ;;
    esac
done

scripts/web-build.sh "${build_args[@]}"

# `cf` and Wrangler are pinned development dependencies; `npm ci` installs exactly the lockfile.
if [[ ! -d node_modules ]]; then
    echo "Installing deployment dependencies (npm ci)…"
    npm ci
fi

# Build Output is produced once and then deployed from that exact output. `cf deploy --prebuilt`
# does not rebuild, so what is validated here is what Cloudflare receives.
npx cf build

deploy=(npx cf deploy --prebuilt)
if $dry_run; then
    deploy+=(--dry-run)
fi
"${deploy[@]}"
