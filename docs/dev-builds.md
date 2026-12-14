# Splice Dev (internal builds)

Splice Dev is an internal build for trying unmerged work on the Mac that uses Splice. It sits
beside the release app, never updates itself, and is never published. The orchestrator builds it
from any branch or worktree on `santa-monica-mini` and copies it straight to the laptop.

## Deploying

From a worktree:

```sh
scripts/dev-deploy.sh                 # build the worktree the script lives in
scripts/dev-deploy.sh ~/src/splice-feature   # or build another worktree
scripts/dev-deploy.sh --build-only    # build the archive, without touching the laptop
scripts/dev-deploy.sh --skip-build    # install the archive built for this commit
```

The script builds the `dev` flavour in the release profile (incremental, four jobs, rustup
1.99.1), bundles and ad-hoc signs it, zips it to
`target/dev-deploy/SpliceDev-<branch>-<commit>.zip`, transfers it over the mesh to
`leo-macbook-pro`, replaces `/Applications/Splice Dev.app` atomically, strips quarantine and
opens it. It prints each stage's timing at the end. Set `SPLICE_DEV_REMOTE` to target another
mesh device.

The laptop is checked before anything expensive runs, with a 10-second timeout. If it is asleep,
the script stops with a message and leaves the archive in place; once it is awake,
`--skip-build` installs that archive if its recorded commit matches the worktree (an existing
archive for the same commit is reused; a stale one is refused). `--build-only` prepares the
archive while the laptop is away.

Ad-hoc signing is deliberate: the Developer ID certificate lives only in the laptop's keychain,
so the build here must not use it (and must not trigger a keychain prompt). If Gatekeeper asks on
first launch, choose **Open** once; the script also removes the quarantine attribute after
installation.

## What differs from release

| | Release | Splice Dev |
| --- | --- | --- |
| App / bundle name | `Splice.app` | `Splice Dev.app` |
| Bundle identifier | `app.splice.desktop` | `app.splice.desktop.dev` |
| Data directory | `~/Library/Application Support/Splice` | `~/Library/Application Support/Splice Dev` |
| Icon | graphite slab | the same glyph on `#F86815` orange |
| Window title / About / What's New | `Splice` | `Splice Dev`, plus the branch and short commit |
| Updater | GitHub Releases feed | none: no feed in the bundle, no checks, no palette row |
| What's New on launch | opens after an update | only from ⌘K |

`SPLICE_HOME` still overrides the data directory for either edition.

### First launch and sign-in

The dev directory is separate, so a dev build cannot corrupt the release app's data. On first
launch, if `~/Library/Application Support/Splice Dev` does not exist, Splice Dev copies
`profiles.json` (and the legacy `session.json` if present) from the release directory, so the
profile stays signed in. Downloads, image caches and `player.json` are **not** copied; a dev
build starts with an empty Downloads page and its own caches. The copy happens once; an existing
dev directory is never overwritten.

### Building the dev flavour by hand

The flavour is selected at build time with `SPLICE_EDITION=dev` (build.rs turns it into the
`splice_dev` cfg read by `src/edition.rs`):

```sh
SPLICE_EDITION=dev scripts/render-icon.sh dev   # macos/AppIcon-dev.icns, only when the SVG changes
SPLICE_EDITION=dev scripts/bundle-macos.sh      # target/bundle/Splice Dev.app
```

With no `SPLICE_EDITION`, both scripts produce the normal release bundle exactly as before, and
`.github/workflows/release.yml` never sets it: releases are unaffected and never upload a dev
build.

## Timings

Measured on `santa-monica-mini` (Apple silicon, `CARGO_BUILD_JOBS=4`, rustup 1.99.1):

| Stage | Time |
| --- | --- |
| First release build of a tree whose `target/` was seeded from the main checkout | 5m 23s |
| Rebuild after a source change (incremental, app crate only) | 15s |
| Bundle + dylibbundler + ad-hoc sign | 17s |
| `ditto` archive (105 MB app → 46 MB zip) | 3s |
| Transfer, install and launch over the mesh | a few seconds |

The build uses Cargo's release profile (no LTO, exactly what a release ships for realistic
performance) with `CARGO_INCREMENTAL=1`; Rune's dependency tree dominates the first build, and
incremental rebuilds stay in seconds. A tree with no seeded `target/` pays the full dependency
build once.

