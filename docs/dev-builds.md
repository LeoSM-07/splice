# Splice Dev (internal builds)

Splice Dev is an internal build for trying unmerged work on the Macs and iPhones that use
Splice. It sits beside the release app, never updates itself, and is never published. The
orchestrator builds it from any branch or worktree on `santa-monica-mini` and copies it straight
to the laptop.

## Deploying the Mac app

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

## Deploying to the iPhone

```sh
scripts/dev-deploy.sh --ios                 # build and install on the paired iPhone
scripts/dev-deploy.sh --ios ~/src/splice-feature  # or build another worktree
scripts/dev-deploy.sh --ios --build-only    # build the archive, without touching the laptop
scripts/dev-deploy.sh --ios --skip-build    # install the archive built for this commit
scripts/dev-deploy.sh --ios --dry-run       # build, then print the laptop-side commands
scripts/dev-deploy.sh --ios --device <udid> # pick a phone when several are connected
```

The mini has no Apple account and no signing identity, so the work is split:

- **Here**: builds `aarch64-apple-ios` in the release profile (incremental, three jobs, rustup
  1.99.1) with `SPLICE_EDITION=dev`, bundles it through `scripts/ios.sh` (bundle id
  `app.splice.ios.dev`, name **Splice Dev**, orange icon, `branch@commit` in Profile > About),
  ad-hoc signs, and zips it to
  `target/dev-deploy/ios/SpliceDev-iOS-<branch>-<commit>.zip`.
- **On the laptop**, through the mesh: finds the connected iPhone with
  `xcrun devicectl list devices`, finds a development profile that covers that phone — an
  app-specific one for `app.splice.ios.dev`, or the team wildcard profile Xcode's automatic
  signing hands out for an app with no special capabilities — or creates one with Xcode's
  automatic signing (`xcodebuild -allowProvisioningUpdates -allowProvisioningDeviceRegistration`
  on a small generated placeholder app). A wildcard profile is embedded as-is and the app is
  signed with its own bundle id, exactly as Xcode signs such an app. Then it codesigns once with
  the Apple Development identity, installs with `xcrun devicectl device install app`, and
  launches the app.

The archive is reused or refused by commit exactly like the Mac path, so `--build-only` while
the laptop is asleep and `--skip-build` later is the intended pattern. `--dry-run` prints the
`mesh cp`/`mesh exec` commands and the devicectl steps without contacting the laptop. Because
the packaging scripts come from the checkout that runs the deploy (`scripts/ios.sh` builds
whatever tree it is pointed at), the target worktree needs no merge: any branch with the iOS app
can be installed.

### One-time setup

These are already true for the current laptop; a new Mac or phone needs them.

1. **Laptop**: Xcode is signed in to the paid team (`YMN3MW57X2`) under
   Xcode > Settings > Accounts, with an Apple Development certificate in the login keychain.
   `xcode-select` may point at the Command Line Tools; the scripts set
   `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer` themselves.
2. **iPhone**: Developer Mode is on (Settings > Privacy & Security > Developer Mode). Plug it in
   with a USB cable and unlock it for the deploy (a paired Wi-Fi connection works too, but a
   cable is more reliable). Trust the Mac if asked.
3. **First deploy**: macOS asks for the login keychain password when the app is signed. Choose
   **Always Allow**; every later deploy signs silently. This is the only prompt, and the
   certificate's private key is never read, exported or printed by the scripts.
4. **First launch on the phone**: iOS requires trusting the developer once: Settings > General >
   VPN & Device Management > Developer App > the team > **Trust**. If the app was installed but
   could not launch, the deploy prints this hint.

If Xcode cannot create the provisioning profile automatically (the account is signed out, or the
portal is unreachable), the deploy stops with instructions: create the profile once in Xcode
(File > New > Project > iOS App, bundle id `app.splice.ios.dev`, your team, Run on the phone
once). The next deploy finds that profile under
`~/Library/Developer/Xcode/UserData/Provisioning Profiles` and installs without rebuilding.

### What to expect on failure

The installer checks the phone before touching the keychain and reports the specific fix: no
iPhone visible (connect and unlock), a locked phone (unlock it), Developer Mode off (the Settings
path above), an expired or incomplete profile (it refreshes it, or says to Run once from Xcode),
a locked keychain (unlock the Mac and choose **Always Allow**), or a rejected signature (the
profile and certificate must belong to the same team, which the deploy verifies).

## What differs from release

| | Release | Splice Dev |
| --- | --- | --- |
| App / bundle name (Mac) | `Splice.app` | `Splice Dev.app` |
| Bundle identifier (Mac) | `app.splice.desktop` | `app.splice.desktop.dev` |
| Data directory | `~/Library/Application Support/Splice` | `~/Library/Application Support/Splice Dev` |
| Icon | graphite slab | the same glyph on `#F86815` orange |
| Window title / About / What's New | `Splice` | `Splice Dev`, plus the branch and short commit |
| Updater | GitHub Releases feed | none: no feed in the bundle, no checks, no palette row |
| What's New on launch | opens after an update | only from ⌘K |
| App / bundle name (iOS) | `Splice.app` | `Splice Dev.app` |
| Bundle identifier (iOS) | `app.splice.ios` | `app.splice.ios.dev` |
| iOS Profile > About | version | version, plus `branch@commit` |
| iOS provisioning | App Store / TestFlight | development profile for the paired phone |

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
SPLICE_EDITION=dev scripts/ios.sh --target device   # Splice Dev.app for the phone
```

With no `SPLICE_EDITION`, both scripts produce the normal release bundle exactly as before, and
`.github/workflows/release.yml` never sets it: releases are unaffected and never upload a dev
build. For iOS the dev flavour reuses `macos/AppIcon-dev-1024.png` and generates its Info.plist
from `ios/Info.plist`, so purpose strings, background-audio modes and ATS exceptions added for
release are inherited automatically. `SPLICE_IOS_TREE=<worktree>` points `scripts/ios.sh` at
another checkout, which is how the deploy script packages any branch.

## Timings

Measured on `santa-monica-mini` (Apple silicon, `CARGO_BUILD_JOBS=4` for macOS and 3 for iOS,
rustup 1.99.1):

| Stage | Time |
| --- | --- |
| First release build of a tree whose `target/` was seeded from the main checkout | 5m 23s |
| Rebuild after a source change (incremental, app crate only) | 15s |
| Bundle + dylibbundler + ad-hoc sign | 17s |
| `ditto` archive (105 MB app → 46 MB zip) | 3s |
| Transfer, install and launch over the mesh | a few seconds |
| First iOS release build (`aarch64-apple-ios`, seeded `target/`, `CARGO_BUILD_JOBS=3`) | about 7–8 min |
| iOS rebuild after a source change + bundle + ad-hoc sign (incremental) | ~17s |
| iOS `ditto` archive (49 MB app → 19 MB zip) | 1.4s |
| Signing and installing on the phone | a few seconds, plus the first `xcodebuild` profile run |

The build uses Cargo's release profile (no LTO, exactly what a release ships for realistic
performance) with `CARGO_INCREMENTAL=1`; Rune's dependency tree dominates the first build, and
incremental rebuilds stay in seconds. A tree with no seeded `target/` pays the full dependency
build once.

