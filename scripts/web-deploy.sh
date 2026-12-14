#!/usr/bin/env bash
# Build the web MVP and publish it to Cloudflare Workers (splice.leomindlin.xyz).
#
#   scripts/web-deploy.sh                release build, then `wrangler deploy`
#   scripts/web-deploy.sh --dev          fast unoptimized build, then deploy
#   scripts/web-deploy.sh --dry-run      build, then show what would be uploaded
#
# Authentication: set CLOUDFLARE_API_TOKEN in the environment, or run `npx wrangler login`
# once. The Worker, its assets and the custom domain live in wrangler.jsonc.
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

deploy=(npx --yes wrangler@latest deploy)
if $dry_run; then
    deploy+=(--dry-run)
fi
"${deploy[@]}"
