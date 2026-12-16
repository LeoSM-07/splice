# Updates for Splice (Desktop)

How the app should keep itself current from GitHub Releases, what the neighbouring apps do, and
what this branch implements. The updater fetches and authenticates a signed manifest, compares
versions, downloads the archive, checks its size and SHA-256, verifies the unpacked bundle's code
signature, stages it beside the install, and replaces the running `.app` from a small detached
helper that relaunches it. Automatic updates (Settings › Updates, default off) run the same check
and staging in the background on every launch and apply the staged copy on the next launch before
any window appears. Rollback remains a design note below.

## Recommendation in one page

- **Host**: GitHub Releases. Tag `vX.Y.Z`; assets `Splice-X.Y.Z-macos-arm64.zip` (the updater
  archive, and a fresh-install download), `Splice-X.Y.Z-macos-arm64.dmg` (the human download),
  `latest.json`, `latest.json.sig`, `appcast.xml`, and `SHA256SUMS`. The stable feed is
  `https://github.com/LeoSM-07/splice/releases/latest/download/latest.json`.
- **Trust**: a detached **Ed25519 signature over the exact bytes of `latest.json`**, using the same
  curve as Sparkle and Tauri. The public key ships in `Info.plist` (`SpliceUpdatePublicKey`); the
  private key exists only in the protected `release` GitHub environment and never reaches a build
  job. The signed manifest carries the archive's size and SHA-256. Before the swap, the downloaded
  bundle must additionally pass `codesign --verify --deep --strict`, a TeamIdentifier rule (the
  same team as the running app, or this ad-hoc build moving once to the expected Developer ID team
  `YMN3MW57X2`), a Gatekeeper (`spctl`) assessment for every Developer ID update, and its bundle
  id/version must match the manifest. This is defence in depth: a compromised GitHub account can
  replace assets but still cannot mint an update that runs.
- **Check**: manually from **⌘K → Check for Updates…** or Settings › Updates ("Check Now"), or
  automatically on launch when **Update automatically** is on (Settings › Updates, off by
  default). Automatic checks run on a worker thread after the first frame, download and verify in
  the background, and never prompt or block; a failure only leaves a quiet status line on the
  Updates page. The manual flow shares the same worker and a staged update is never downloaded
  twice: a manual check after an automatic stage shows "Ready to install". Picking the manual row
  checks, downloads and installs in one pass, then relaunches ("Restarting…") unless a video is
  playing or a download (including Smart Downloads) is writing.
- **Apply**: download to a private cache, verify, stage a dot-named bundle beside the install when
  that directory is writable (normally `~/Applications`, and `/Applications` for an admin user),
  then have a detached helper move the old bundle aside, move the new one in, and `open -n` it.
  A staged update is applied on the next app launch before any window is created (the app starts
  the helper and exits immediately) or from the ready toast's Restart button. A read-only,
  translocated, or otherwise unownable copy (e.g. launched from `~/Downloads` or a mounted DMG) is
  refused with a message saying to move the app to Applications. The helper removes the old
  bundle after the relaunch, and restores it if the swap or launch fails.
- **Not now**: binary deltas, a Sparkle framework dependency, a self-hosted release service, and a
  universal binary. The app is arm64 today because Homebrew's libmpv and its dependency tree are
  arm64; a "universal" zip would contain an arm64-only mpv. Ship per-arch (`macos-arm64` now,
  `macos-x64` if an Intel runner/Homebrew tree is added) and let the manifest's `targets` map grow.
- **Sparkle**: not embedded. Rune is a Rust UI over `NSApplication`; Sparkle would add an
  Objective-C framework, XPC services, and a second updater lifecycle for little gain at this size.
  We keep Sparkle's proven ideas (EdDSA, appcast, deltas, phased groups) and publish an
  `appcast.xml` mirror so a future Sparkle-based build, or an external tool, can consume the same
  release.

## What was verified

### Locally installed bundles

| App | What the bundle says | What it means |
| --- | --- | --- |
| **Rex** 1.0.0 (2275) | `Contents/Frameworks/Sparkle.framework/Versions/B` is **Sparkle 2.10.1**; `SUFeedURL=https://blob.superlogical.com/public/rex-app/stable-arm64/appcast.xml`; `SUPublicEDKey=jG2oqfrStpD6pfzWIBAHHbER3yTLaZWToni8eZiBzxE=`; `SURequireSignedFeed=true`; `SUVerifyUpdateBeforeExtraction=true`; `codesign` flags `0x10000(runtime)` | A signed Sparkle appcast with an EdDSA key, a signed feed, and hardened runtime. Its fetched appcast has one item (`1.0.0`, build `2275`, `arm64`) whose `.dmg` enclosure carries `sparkle:edSignature`, and ends with a `sparkle-signatures` block signing the feed itself. |
| **T3 Code (Alpha)** 0.0.36 | `Contents/Resources/app-update.yml` says `provider: github`, `owner: pingdotgg`, `repo: t3code`, `releaseType: release`; `releases/latest/download/latest-mac.yml` returned version `0.1.16` with arm64/x64 `.zip` and `.dmg` files, each with `sha512` and `size` | Electron's `electron-updater` against GitHub Releases: metadata and binaries are separate assets, checks are SHA-512, and the app's code signature/notarization is the OS-level gate. |
| **Crypt** 0.1.0 (23) | `ly.anoma.inbox`, arm64, Developer ID hardened runtime (`flags=0x10000(runtime)`), `InboxGitCommit`; **no** Sparkle framework, no appcast, no updater binary artefacts in the bundle | Crypt ships a custom updater. In its source (`apps/desktop/src/native/update/`), a release feed is authenticated by a **detached Ed25519 signature over the exact JSON bytes** (`ring::signature`), then the target's size and SHA-256 are checked while streaming, the staged bundle's OS code signature is checked, and a writable non-translocated `.app` is replaced; otherwise it opens the DMG. It also carries a `rollout_percent` bucket and immutable content-addressed file URLs. |
| **Hex** | Not installed in `/Applications`, so nothing was inspected locally. Its repository documents a release workflow that builds, signs, notarizes, publishes to the Anoma release service, mirrors files and tags to GitHub Releases, and keeps a Sparkle appcast for old clients. The older `kitlangton/Hex` app used Sparkle with `https://hex-updates.s3.amazonaws.com/appcast.xml`. | A native app that moved from Sparkle to a custom service, while keeping an appcast for clients that will never update otherwise. Its current manifests are **not** signed: clients check HTTPS, size, SHA-256, and the Developer ID signature. |
| **OpenCode** | No desktop bundle in `/Applications` (only the CLI at `~/.opencode/bin/opencode`). The official Electron desktop and **OpenCode (Rune)** both publish their release workflow and updater design in the repo. | Two updaters: Electron's (DMG/ZIP, Developer ID + notarization, `opencode.ai/update`, `dev`/`beta`/`latest`) and Rune's Rust one (10 s after launch and every 10 minutes, SHA-256 + code-signature/Gatekeeper verification, `macOS` staging under `~/Library/Caches/<bundle id>/Updates`, atomic swap, `ocpatch-v1` binary deltas, GitHub release mirror). |

Commands used: `find`/`plutil -p` over `/Applications/*.app`, `codesign -dv --verbose=4`,
`curl` of Rex's appcast and T3 Code's `latest-mac.yml`, and the repositories' `docs/releasing.md`
and updater sources. The exact artefacts are cited below.

### What the designs have in common

1. **Two channels of release metadata.** Either a Sparkle appcast or a JSON/YAML manifest is
   fetched over HTTPS; the archive is a separate asset. Nobody in this group points a client at
   "the latest GitHub release API response" as the only source of truth.
2. **Integrity is layered.** Sparkle: EdDSA over the archive (and optionally over the feed) plus
   Apple code signing. Electron: SHA-512 plus Apple code signing/notarization. Crypt: Ed25519 over
   the manifest plus SHA-256 plus code signing. OpenCode (Rune): SHA-256 plus code signature and
   Gatekeeper. The strongest wall is always the OS code signature; the manifest signature protects
   the *choice* of archive and the rollout metadata.
3. **Staged, background download, explicit install.** Every one downloads ahead of time and
   installs on restart/quit or in place, not by blocking launch with a modal.
4. **Rollout and channels are metadata.** `sparkle:phasedRolloutInterval`, electron-builder's
   `stagingPercentage`, Crypt's `rollout_percent`, and OpenCode's `dev`/`beta`/`latest` feeds all
   change a pointer rather than build a new binary.
5. **In-place update requires ownership.** Crypt checks that the `.app` and its parent are
   writable and not translocated; OpenCode (Rune) only updates a writable, non-translocated team
   bundle and falls back to opening the download. Nothing asks for root.

### Sources

- Sparkle documentation: publishing/appcast, EdDSA, delta updates, phased rollouts —
  <https://sparkle-project.org/documentation/publishing/>, security settings —
  <https://sparkle-project.org/documentation/customization/#security-settings>.
- Tauri v2 updater (static `latest.json`, minisign/Ed25519 signature, GitHub endpoint) —
  <https://v2.tauri.app/plugin/updater/>.
- electron-builder auto-update and `stagingPercentage` —
  <https://www.electron.build/docs/features/auto-update>.
- GitHub Releases and the `releases/latest/download/<asset>` URL pattern —
  <https://docs.github.com/en/repositories/releasing-projects-on-github/about-releases>,
  <https://docs.github.com/en/repositories/releasing-projects-on-github/linking-to-releases>.
- Apple notarization and hardened runtime —
  <https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution>,
  <https://developer.apple.com/documentation/security/hardened-runtime>.
- OpenCode (Rune) release and updater design —
  <https://github.com/anomalyco/opencode-rune/blob/dev/docs/releasing.md>,
  <https://github.com/anomalyco/opencode-rune/tree/dev/features/updater/src> (feed/schedule/mac
  modules; the swap uses `renamex_np(RENAME_SWAP)` and stages under
  `~/Library/Caches/<bundle id>/Updates`).
- Hex release design — <https://github.com/anomalyco/hex/blob/dev/docs/releasing.md>; older
  Sparkle feed — <https://github.com/kitlangton/Hex/blob/main/CLAUDE.md>.
- Crypt updater — <https://github.com/anomalyco/crypt/tree/HEAD/apps/desktop/src/native/update>.

## The feed

### Release assets

A normal (stable) release is a GitHub Release whose tag is `vX.Y.Z`, marked **latest**:

| Asset | Purpose |
| --- | --- |
| `Splice-X.Y.Z-macos-arm64.zip` | The updater's archive. A `.app` at the zip root (no enclosing folder surprises), signed, notarized, stapled. |
| `Splice-X.Y.Z-macos-arm64.dmg` | The human download. Same `.app`, notarized and stapled; a drag-to-Applications layout. |
| `latest.json` | The signed manifest (below). |
| `latest.json.sig` | Base64 Ed25519 signature over the exact bytes of `latest.json`. |
| `appcast.xml` | The same item in Sparkle's RSS format with `sparkle:edSignature` over the zip. |
| `SHA256SUMS` | Every asset's SHA-256, for humans and for the release job's own checks. |

GitHub limits a release to 1000 assets and each asset to 2 GiB; the app's bundle is far below that,
but it rules out "one asset per commit" patterns. Uploading each asset is a separate API call; the
release should be created as a **draft**, all assets uploaded, then published, so
`releases/latest/download/latest.json` never points at a half-populated release. Pre-releases are
excluded from "latest" by GitHub, which gives the beta channel for free.

### The manifest (`latest.json`)

```json
{
  "schema": 1,
  "app": "app.splice.desktop",
  "channel": "stable",
  "version": "0.2.0",
  "build": "184",
  "minimum_system": "12.0",
  "notes_url": "https://github.com/LeoSM-07/splice/releases/tag/v0.2.0",
  "rollout": { "percent": 10 },
  "targets": {
    "macos-arm64": {
      "url": "https://github.com/LeoSM-07/splice/releases/download/v0.2.0/Splice-0.2.0-macos-arm64.zip",
      "size": 73400320,
      "sha256": "…64 hex…",
      "dmg_url": "https://github.com/.../Splice-0.2.0-macos-arm64.dmg",
      "dmg_size": 74800000,
      "dmg_sha256": "…64 hex…"
    }
  }
}
```

Rules:

- `schema` is bumped only for incompatible field changes; a client refuses unknown schemas.
- `app` must be `app.splice.desktop`; a manifest for another app is refused even if signed.
- `channel` must match the build's channel (`stable`/`beta`). A beta build rejects a stable
  manifest pointing at an older version and vice versa; channels are not merged.
- `version` is the display/comparison version (`X.Y.Z`, optional `-beta.N`). `build` is a numeric,
  monotonically increasing build stamp (the workflow's `github.run_number`) and travels with the
  bundle's `CFBundleVersion`.
- `targets` is keyed by OS/arch. The client picks `macos-arm64`, then `macos-universal`, then
  fails closed. A target with a non-HTTPS URL, zero/absurd size, or a malformed SHA-256 is refused.
- `rollout.percent` is a stable percentage 0–100. A client keeps a random bucket (0–99) in its
  Application Support directory, keyed by install, and only updates if `bucket < percent`. The
  bucket must be persisted *before* the first rollout check, or a user can re-roll into an early
  cohort by restarting.
- The manifest is signed as bytes. It must be written once, signed, and uploaded without being
  pretty-printed again — a JSON formatter changes the bytes and invalidates the signature.

The spike's parser ignores unknown fields (`dmg_*`, `rollout`, release notes are tolerated),
which lets the feed grow before the download/apply half exists. `minimum_system` is advisory in
the spike and enforced before install later.

### Why a signed manifest rather than only HTTPS + hashes

Hex and OpenCode (Rune) are comfortable with unsigned manifests because the OS code signature is
the real gate: a malicious hash still cannot produce a bundle signed by the team. That is a
reasonable choice when the release service is under the same organisational control as the signing
key. GitHub Releases are different in one important way: a compromised maintainer account or a
misconfigured token can replace *both* the manifest and the archive, and the GitHub "latest"
pointer is mutable. A detached signature lets the app say "this is not the manifest my key signed"
before it spends bandwidth, and it protects rollout/channel decisions that are not covered by the
archive signature. The cost is small (one key, one signature step in the release job), so this app
should keep it.

The Ed25519 public key is not a secret and can live in `Info.plist` and a repository variable. The
private key must be an **environment secret** available only to the sign/publish job, protected by
GitHub environment reviewers, and ideally generated in an offline ceremony rather than on a
laptop. Sparkle's `generate_keys` stores its key in the login Keychain; for CI the equivalent is a
PKCS#8 PEM in the secret store. Keep the public key in the repository's `UPDATE_PUBKEY` variable so
the bundle script and the sign job derive/compare the same value.

Rotation: a single key is a single point of failure. For v1, add a `key_id` field to the manifest
and have the app accept a small `plist` array of public keys (current + next), signing with one.
Publish the next public key in a release before using it. Losing the key is survivable only if the
old public key is still accepted, so the array is worth doing before the first external user.

### Channels

- **stable** — normal GitHub release marked latest. Feed:
  `https://github.com/LeoSM-07/splice/releases/latest/download/latest.json`.
- **beta** — a pre-release (`vX.Y.Z-beta.N`) whose `latest.json` is also maintained at a stable
  URL. Two workable shapes:
  1. A rolling pre-release named `beta` whose `latest.json`/assets are replaced each build; beta
     builds fetch `releases/download/beta/latest.json`. GitHub does not treat it as `latest`.
  2. A branch feed (`raw.githubusercontent.com/<org>/<repo>/beta/latest.json`) pointing at tagged
     assets. This adds a non-release host; prefer (1) if the release asset can be replaced
     atomically enough.
  Beta clients are explicitly opted in (a build-time `SpliceUpdateChannel=beta`); stable clients
  must never see a beta manifest. The manifest's `channel` field is the enforcement point.
- **dev/nightly** — not needed for this app. If added, use a separate rolling pre-release and a
  separate bundle identity or channel; never let a dev build update a stable install.

### Staged rollout

`rollout.percent` is read from the signed manifest and checked against the persisted bucket. A
10 % rollout is a release with the same binaries and a re-signed `latest.json` at 10 %; a day later
re-sign at 50 %, then 100 %. This mirrors Sparkle's `phasedRolloutInterval` and electron-builder's
`stagingPercentage` without changing the app.

Two caveats specific to GitHub:

- **Old clients ignore the field.** A client that does not implement `rollout` will install a 10 %
  manifest immediately. The first release that introduces rollout must therefore also be the
  floor: either ship rollout support before the first staged release, or accept that older builds
  are not staged. This is the same "minimum update version" problem Sparkle solves with
  `minimumAutoupdateVersion`.
- **GitHub is not a purgeable CDN.** Replacing an asset does not guarantee every edge sees the new
  bytes immediately; the manifest fetch should send `Cache-Control: no-cache` (and the client can
  add a harmless query string). Test the actual TTL before promising a same-minute rollout change.
  If that is not good enough, a 100-byte pointer file on GitHub Pages or a Worker is the escape
  hatch; it can be signed the same way.

### Versions and build stamps

Today `CFBundleVersion` is the git short commit and `CFBundleShortVersionString` comes from
`Cargo.toml` (`0.1.0`). Both need to become release-shaped:

- `CFBundleShortVersionString`: `X.Y.Z` from the tag, numeric only (Apple rejects `-beta` in a
  bundle's short version). The manifest's `version` may include a pre-release for ordering.
- `CFBundleVersion`: a **numeric, monotonically increasing** build stamp (`BUILD=$GITHUB_RUN_NUMBER`
  in the workflow; commit count is a local fallback). Sparkle compares this field, and even with a
  custom updater a stable numeric build helps support and crash reports.
- `SpliceGitCommit`: the exact commit (the current stamp, kept as metadata). The bundle script
  writes it; `cargo run` gets it from `build.rs`.
- The app compares `version` (semver) by default. If two releases share a version, the numeric
  `build` breaks the tie; the manifest's `build` is the authority, not the GitHub tag.

## Check, download, verify, swap

### When the app checks

| Trigger | Stable | Beta |
| --- | --- | --- |
| Launch | 10 s after first frame, ±30 s jitter | same |
| Periodic | every 6 h | every 1 h |
| Focus | if last check > 1 h ago | if > 15 min |
| Manual | ⌘K → Check for Updates… | same |
| After a failed check | back off 15 min → 1 h → 6 h, reset on success | same |

The check is a `ureq` GET of the manifest plus its `.sig`, both capped (128 KiB / 4 KiB) and
time-limited. It runs on a worker thread and wakes the UI through `AppHandle::update`, exactly like
downloads and image fetches already do. A check never blocks the frame, never runs while the app is
headless, and is suppressed while the player is in the foreground or a release is already staged.
The spike implements the manual trigger and the worker; the schedule belongs in the same `poll`/
`on_ready` place as Home refresh.

### Download and verification

1. Re-read the signed manifest (do not trust an in-memory copy from hours ago), pick the target,
   and check `size` and SHA-256 are well-formed.
2. Create `~/Library/Caches/app.splice.desktop/Updates/<version>-<build>/` with mode `0700` on the
   same volume as the install (APFS; the app and `~/Applications` normally are). Paths are
   derived from the manifest, never from a server-supplied filename.
3. Stream the archive to a `.part` file, hashing as it goes, with a hard cap at the declared
   `size` (and an absolute cap). On any mismatch, truncate, delete, and fail closed.
4. Unpack with `ditto -x -k` (preserves xattrs/resource forks and code signatures) into a private
   staging directory. Refuse any bundle whose root is not exactly `Splice.app` and whose bundle
   id is not `app.splice.desktop`.
5. Verify:
   - `codesign --verify --deep --strict --verbose=2 Splice.app` (all nested code);
   - `codesign -dv --verbose=4` and match `TeamIdentifier` to the running app's team (or a
     compile-time expected team);
   - `/usr/sbin/spctl --assess --type execute --verbose=4 Splice.app` (Gatekeeper; `spctl` is
     in `/usr/sbin`, not `/usr/bin`);
   - `Info.plist` `CFBundleIdentifier == app.splice.desktop` and
     `CFBundleShortVersionString == manifest.version`;
   - optionally re-hash the bundled executable.
   Ad-hoc/dev builds fail the team/Gatekeeper checks; the updater must be off for them, not
   relaxed.
6. Stage the verified bundle beside the install (same volume), free of quarantine (it was written
   by the app), and remember the old bundle. The final swap is `renamex_np(RENAME_SWAP)` on the
   two directory fds — atomic and O(1) on APFS — with a `rename` + backup fallback. Do not copy
   over the running bundle file by file.

If any step fails, remove the staging directory, keep the running app, and surface a short error
("Couldn't verify the update") with the detail in logs. Never leave a half-swapped bundle.

### Permissions and the install location

- `~/Applications/Splice.app`: owned by the user; swap normally succeeds.
- `/Applications/Splice.app`: `/Applications` is usually group `admin` with group write; an
  admin user can swap, a standard user cannot. Check `access(W_OK)` on the bundle and its parent;
  do not assume. There is no privilege escalation in v1: if the user cannot write, download and
  open the notarized DMG, and let Finder install it.
- `~/Downloads/Splice.app` opened from a quarantined DMG: Gatekeeper **app translocation** runs
  it from a random read-only path. It cannot and must not update itself. Detect a path containing
  `AppTranslocation`, or a read-only parent, and show "Move Splice to Applications to enable
  updates" with a button that opens the DMG/Finder.
- A DMG-mounted copy or a read-only volume: never update in place.
- A sandboxed build cannot replace its own bundle without an XPC helper (Sparkle's model). This app
  is not sandboxed (libmpv needs filesystem/network access); keep it that way, or the updater
  becomes a separate privileged helper.

### Relaunch, prompts, and rollback

- **Prompt**: the palette row and Settings › Updates are the status surface. They show
  `Downloading… · n%` and then either `Restarting…` (the manual path) or `Ready to install`
  (the deferred path / automatic stage). Automatic stages also offer the ready toast with Restart
  once the player is closed.
- **While busy**: defer the restart while the player is open or a download (Downloads or Smart
  Downloads) is queued/writing; the toast shows a short explanation. The verified update stays
  staged beside the app and applies on the next launch; a normal quit also leaves it for the next
  launch to apply before UI.
- **Relaunch**: the app starts `scripts/install-update.sh` (written to its cache) with its pid and
  exits after a short "Restarting…" frame. The helper waits for the pid to disappear, moves the
  old `.app` aside, moves the verified bundle in, clears quarantine, `open -n`s it, then removes
  the old copy. If `open` fails, the helper puts the old bundle back and reopens it.
- **Rollback**: the helper restores a failed swap/launch; the current build does not yet write a
  `last-good.json` or offer "Revert to <previous>" on startup. A launch agent or helper with a
  marker is still the only way to recover from a build that crashes before it can run any app
  code; that is a deliberate v2 item. At the release level,
  rollback is: yank/delete the bad release, publish a new signed `latest.json` pointing at the
  previous version with a **higher** version number (clients only move forward), or set
  `rollout.percent` to 0 and tell affected users to reinstall. Keep the previous 2–3 releases'
  assets for this.
- **Data compatibility**: the profile/session JSON and download files must remain readable by the
  previous release. A schema change needs a migration and a documented minimum-version floor.

## Changes to `scripts/bundle-macos.sh`

The spike makes the script release-ready without changing local behaviour:

- `VERSION` can come from the environment (`VERSION=0.2.0 scripts/bundle-macos.sh`), defaulting to
  `Cargo.toml`. `BUILD` defaults to the short commit; the workflow passes a numeric run number.
- `SpliceGitCommit`, `SpliceUpdateFeed`, `SpliceUpdatePublicKey`, and `SpliceUpdateChannel` are added
  to `Info.plist` when set, overriding the defaults checked into `macos/Info.plist`. The checked-in
  defaults point at this repository's latest release, so any bundle made by the script can check
  for updates; a bare `cargo run` has no bundle and stays off unless the `SPLICE_UPDATE_*`
  environment variables are set.
- `CODESIGN_IDENTITY` switches from ad-hoc to a Developer ID: every Mach-O in the bundle (the
  executable and each dylib `dylibbundler` copied, including LuaJIT) is signed first with the
  identity, `--options runtime` and `--timestamp`, then the bundle itself. The main executable and
  the bundle carry `macos/Splice.entitlements` (JIT + unsigned executable memory for LuaJIT); no
  library-validation exception is needed because every nested Mach-O is signed by the same team.
  The default (`-`) preserves the ad-hoc path without entitlements. `--deep` is kept only for
  verification.
- Still to add: a `PACKAGE=1` mode that emits the zip/DMG, and a `--version`/`--build` check that
  fails if `Info.plist` and the manifest differ. The workflow currently does the zip/DMG/notarize
  steps, which keeps the local script fast.

A release build must be done on an **arm64** macOS runner for the arm64 asset: `dylibbundler`
copies `/opt/homebrew` dylibs, and those are arm64. A universal app would require universal
libmpv/ffmpeg (and every transitive dylib) before `lipo`; until then the manifest should not claim
`macos-universal`.

## The GitHub Actions workflow

`.github/workflows/release.yml` publishes on a `v*` tag with three jobs:

1. **build** (no secrets, `macos-15`): checkout the tag, install Rust 1.99.1, `brew install mpv
   dylibbundler`, run `scripts/bundle-macos.sh` with `VERSION`, `BUILD=$GITHUB_RUN_NUMBER`, the
   feed URL, and the public key, assert the bundle carries both, then zip the ad-hoc bundle and
   upload it. The feed URL is
   `https://github.com/LeoSM-07/splice/releases/latest/download/latest.json`; `UPDATE_PUBKEY` is
   a repository variable, but the checked-in `Info.plist` value is the fallback, so a missing
   variable cannot silently produce an unupdatable app. The bundle's name, executable and
   identifier are discovered from the built `.app`, so renaming the product never touches the
   release plumbing; `ASSET` only prefixes the published files (`Splice-…`).
2. **sign** (`environment: release`): download the artifact and unpack it. If the Developer ID
   secrets are present, import the `.p12` into a throwaway keychain, discover the identity from
   its team id, and re-sign every Mach-O and the bundle inside-out with hardened runtime,
   timestamps, and the LuaJIT entitlements. Then zip and submit the app to `notarytool`, staple
   it, **repack the updater zip from the stapled app** (`ditto -c -k --keepParent`, so its root is
   exactly `Splice.app` and `scripts/install-update.sh` can swap it in), build the DMG, and
   sign/notarize/staple the DMG too. The temporary keychain is deleted with `if: always()`. If the
   secrets are absent, the step logs an ad-hoc notice and the build job's signature is kept
   as-is. Either way it writes `latest.json` with the zip/DMG size and SHA-256 (version and build
   read back from the stamped bundle), signs `latest.json` with the Ed25519 key to
   `latest.json.sig`, signs the zip for `appcast.xml`, writes `SHA256SUMS`, and verifies that the
   signing key matches the key embedded in the app. It checks out no repository code: it only
   handles files produced by the build job and the workflow's own commands.
3. **publish** (`contents: write`): download the artifact and `gh release create --draft`, upload
   all assets, then `gh release edit --draft=false --latest` (or `--prerelease` for a tag with a
   `-tail`). Re-running is idempotent: an existing release is updated with `--clobber` instead of
   failing. Draft-then-publish keeps `releases/latest/download/latest.json` from moving to an
   incomplete release. A final step re-fetches `latest.json` and `latest.json.sig` from the
   published feed, rebuilds the Ed25519 SPKI from the app's public key, and runs
   `openssl pkeyutl -verify`, so a bad release fails the workflow instead of reaching clients.

Required setup:

| Kind | Name | Notes |
| --- | --- | --- |
| variable | `UPDATE_PUBKEY` | Base64 32-byte Ed25519 public key; mirrors the value in `Info.plist`. |
| secret | `UPDATE_SIGNING_KEY` | PKCS#8 Ed25519 private key. Generate offline; never commit. |
| secret (optional) | `MACOS_CERT_P12_BASE64`, `MACOS_CERT_PASSWORD`, `APPLE_TEAM_ID` | Developer ID Application certificate (`.p12`, base64) and its password; `APPLE_TEAM_ID` selects the identity from the certificate. Omit all three for an ad-hoc release. |
| secret (optional) | `NOTARY_KEY_P8_BASE64`, `NOTARY_KEY_ID`, `NOTARY_ISSUER_ID` | App Store Connect API key (base64 `.p8`), its key id, and the issuer UUID; avoids an Apple ID password and 2FA in CI. Omit all three for an ad-hoc release. |
| environment | `release` | Created with no protection rules; add reviewers/tag restrictions when Developer ID secrets are added. |

Generate the key pair once (OpenSSL 3+):

```sh
openssl genpkey -algorithm ed25519 -out update-key.pem
openssl pkey -in update-key.pem -pubout -outform DER | tail -c 32 | base64   # UPDATE_PUBKEY
openssl pkey -in update-key.pem -pubout -outform DER | shasum -a 256        # fingerprint
gh secret set UPDATE_SIGNING_KEY --repo <owner>/<repo> < update-key.pem
gh variable set UPDATE_PUBKEY --repo <owner>/<repo> --body "<base64 key>"
rm update-key.pem                                                          # keep only the secret
```

The public key is also checked into `macos/Info.plist` (`SpliceUpdatePublicKey`) so the app embeds
it, and the feed (`SpliceUpdateFeed`) points at `releases/latest/download/latest.json`; both can be
overridden at runtime with `SPLICE_UPDATE_*` for testing.

The workflow uses OpenSSL 3 (`brew --prefix openssl@3`) for `pkeyutl -sign -rawin`; macOS's
LibreSSL cannot sign Ed25519. In a hardened pipeline, install/pin that tool before secrets are in
the environment, or replace it with a small statically linked signer. Actions should be pinned to
commit SHAs rather than a movable major tag (`@v7`) in the real repository; the skeleton keeps tags
for readability.

Without a Developer ID certificate in the `release` environment the sign job still writes and signs
`latest.json`, but it skips the keychain, the notarization submissions, and the DMG's signature; the
journal carries a warning. Signing without the notarization secrets keeps the signed app, zip and
DMG but skips `notarytool`, with a warning. That keeps a first public release possible before the
certificate exists. Users of an ad-hoc build see Gatekeeper's "unidentified developer" prompt, so
treat it as a development release and add the Apple secrets before pointing anyone at the feed.

### Verify a published feed

After a tag has run, check the live feed the way a client would (the signature covers the exact
bytes, so never re-format the file):

```sh
BASE=https://github.com/LeoSM-07/splice/releases/latest/download
curl -fsSL "$BASE/latest.json" -o latest.json
curl -fsSL "$BASE/latest.json.sig" | base64 -d > latest.sig
URL=$(python3 -c 'import json;print(json.load(open("latest.json"))["targets"]["macos-arm64"]["url"])')
curl -fsSL "$URL" -o "$(basename "$URL")"
# UPDATE_PUBKEY is base64 of the raw 32-byte key; MCowBQYDK2VwAyEA is the SPKI header
# (302a300506032b6570032100) in base64, so the pair is the public key as PEM.
{ echo '-----BEGIN PUBLIC KEY-----'; printf 'MCowBQYDK2VwAyEA';
  gh variable get UPDATE_PUBKEY --repo LeoSM-07/splice | tr -d '\n'; echo;
  echo '-----END PUBLIC KEY-----'; } > update-key.pub
openssl pkeyutl -verify -rawin -pubin -inkey update-key.pub -in latest.json -sigfile latest.sig
shasum -a 256 "$(basename "$URL")"   # must equal .targets["macos-arm64"].sha256
```

The last hash must equal the manifest's `sha256`, and the download's byte length must equal `size`.

### What the workflow deliberately does not do (yet)

- **x64 / universal**: add `macos-15-intel` (or a matrix) and a `macos-x64` target; do not merge
  arm64 Homebrew dylibs into a universal bundle.
- **Delta updates**: Sparkle's `generate_appcast` can produce `.delta` files from previous
  archives; OpenCode (Rune) uses its own `ocpatch-v1`. Full zips first; deltas once the bundle is
  big enough to matter and the previous 2–3 releases are retained.
- **Signed Sparkle feed**: the appcast's per-item `sparkle:edSignature` is enough for a client with
  `SURequireSignedFeed=false`; Rex-style `SURequireSignedFeed=true` needs Sparkle's feed signature
  block, which `generate_appcast` can produce. If the appcast is only a compatibility mirror, add
  it when a Sparkle client is actually supported.
- **Rollout automation**: signing a 10 % manifest is a manual `workflow_dispatch` until the rollout
  state machine exists. Do not edit a release's manifest without re-signing it.
- **Notarization retries/observability**: `notarytool --wait` can time out; add a retry and keep
  the submission id in the job summary.
- **Artifact provenance between jobs**: the skeleton uploads/downloads GitHub Actions artifacts;
  the real pipeline should carry a `SHA256SUMS` digest as a job output and verify every file before
  signing, as Hex/OpenCode do.

## The updater in this branch

Files:

- `src/update.rs` — config from env/`Info.plist`, `Version` parsing/ordering, `latest.json` schema,
  HTTPS/file fetch with caps, detached Ed25519 verification (`ring`), target selection, asset
  validation, the download/verify/stage worker, the install-location checks, and the palette's
  state machine (`Checking`, `Downloading`, `Ready`, `Restarting`, `Failed`).
- `scripts/install-update.sh` — the detached helper embedded in the binary. It waits for the app's
  pid to exit, moves the old `.app` aside, moves the verified bundle in, clears quarantine,
  `open -n`s it, and removes the old copy; any failure restores the old bundle.
- `src/lib.rs` — `mod update`, `State::updates`, `Row::enabled`, `Pick::CheckUpdates`, the
  "Check for Updates…" row, and a pick that keeps the palette open so its row can show
  `Checking…`, a download percentage, `Restart to update`, `Restarting…`, or the failure text.
- `src/downloads.rs` — `Downloads::working()`, so an install waits while a download is queued or
  writing.
- `src/view.rs` — a disabled palette row dims and does not hover/pick.
- `Cargo.toml` — direct `base64` and `ring` (both already in the dependency graph).
- `build.rs` — bakes `SPLICE_GIT_COMMIT` for `cargo run`; a bundled app reads `SpliceGitCommit`.
- `scripts/bundle-macos.sh` — version/build env, update metadata, inside-out Developer ID signing path.
- `macos/Splice.entitlements` — hardened-runtime JIT entitlements for Homebrew's LuaJIT-backed libmpv.
- `.github/workflows/release.yml` — the skeleton above.

### Automatic updates (Settings › Updates)

`Update automatically` is off by default and persisted as `updates.json` in the support directory.
When on, every launch checks the feed in the background after the first frame (`on_ready`, no
blocking, no prompt). A newer release is downloaded and fully verified exactly like the manual
flow: SHA-256 and size, Ed25519 manifest signature, `codesign --verify --deep --strict`, the
team-id rule, Gatekeeper for Developer ID updates, bundle identity/version, and minimum macOS.
Failures stay silent except for a quiet line on the Updates page (`settings/updates/auto-note`);
manual checks still report `Update failed · …` in the palette row and Updates page.

A staged update is remembered in `pending-update.json` beside the support files. On the next
launch, before Rune creates a window, `update::apply_staged_on_launch` starts the same detached
helper (`scripts/install-update.sh`) and exits; the helper waits for the pid, swaps the bundle,
and reopens it. The new app clears the marker once the staged `.app.update` is gone. Applying at
launch before UI is safe because the helper already waits for the old process and restores the old
bundle if the swap or launch fails; applying at quit would miss a force-quit or crash.

Once staged, the app shows a bottom-right toast "Splice X.Y.Z is ready" with a large, keyboard
focusable, VoiceOver-labelled Restart button and a Dismiss button (stable keys
`toast/update-ready`, `toast/update-ready/restart`, `toast/update-ready/dismiss`). It never shows
while the player is open: if the update becomes ready during playback, it waits until the player
is closed. Restart checks the same guard as the manual flow and refuses while a video is playing,
a Downloads download is queued/writing, or Smart Downloads is syncing, showing a short explanation
inside the toast (`toast/update-ready/note`). Dismissing hides it for the rest of the session and
never re-offers it; the staged update still applies at the next launch. Manual checks share the
same staging code and show "Ready to install" when one is already staged.

Splice Dev keeps the updater disabled and hides the Updates page (so no toggle appears); web and
iOS hide the page too. The feature was exercised end to end against a local loopback HTTP feed
with a throwaway Ed25519 key, a debug-built release-edition bundle in a temp directory, and an
isolated `SPLICE_HOME`: background check → download → verify → stage, no toast while in the
player, toast after leaving the player, Restart applying and relaunching, dismissal not
reappearing, and next-launch apply before UI. Debug builds accept `http://127.0.0.1` /
`localhost` / `[::1]` feed and archive URLs for this local testing only (release builds require
HTTPS or `file://`).

The flow when the palette row is picked:

1. Fetch and verify `latest.json` + `.sig`, compare versions, pick this Mac's target.
2. Refuse early (with a message naming the fix) if the app is translocated or on `/Volumes`, or if
   a write probe in the install folder fails.
3. Stream the archive to `~/Library/Caches/Splice/Updates/<version>-<build>/update.zip`, hashing
   as it goes, with a hard cap at the manifest's size; mismatch fails closed.
4. `release.yml` builds the archive as `Splice-X.Y.Z-macos-arm64.zip` (when signing is
   configured, the build job's ad-hoc copy is replaced by one repacked from the stapled
   Developer ID app), always with `ditto -c -k --keepParent` so the only root entry is the
   `.app`; the updater downloads to its own filename and never uses the URL's name. Then
   `ditto -x -k` it, require exactly the expected `<Bundle>.app` at the root, and check its
   `CFBundleIdentifier`, `CFBundleShortVersionString`/`CFBundleVersion`, executable,
   `codesign --verify --deep --strict`, the signing-team rule, and `spctl` for any Developer ID
   update. The team must equal the running app's, or — only when the running app is ad-hoc — be
   the expected Developer ID team (`YMN3MW57X2`, overridable at build time with
   `SPLICE_TEAM_ID`). Team-signed → ad-hoc is never accepted.
5. Move the verified bundle to `.<Bundle>.app.update` beside the install (rename on the same
   volume, `ditto` across volumes), clear `com.apple.quarantine`, then either restart immediately
   or, if a video is playing or a download is writing, show "Restart to update" and wait.
6. Write the helper to the cache, start it detached, show "Restarting…" for ~0.65 s, and exit;
   the helper swaps and relaunches. A failed swap or launch restores the old app.

Configuration:

```sh
# A normal bundle reads the feed and key from Info.plist and can update out of the box.
scripts/bundle-macos.sh && open target/bundle/Splice.app

# `cargo run` has no bundle to read, so it stays off unless told where the feed is.
cargo run

# A local, signed feed (file:// is accepted for development only).
SPLICE_UPDATE_FEED=file://$PWD/dist/latest.json \
SPLICE_UPDATE_PUBKEY=prR11AAZ1N2fKDUGkE50IuI9NDwO7ir8d19OX2nazTg= \
cargo run
```

The signature asset is fetched from `<feed>.sig`; it may be base64 (with or without padding) or
hex. `SPLICE_UPDATE_CHANNEL` defaults to `stable`. In a release, the same values come from
`SpliceUpdateFeed`, `SpliceUpdatePublicKey`, and `SpliceUpdateChannel` in `Info.plist`.
`SPLICE_UPDATE_CACHE` overrides the staging/helper cache for a local smoke test, and the
build-time `SPLICE_TEAM_ID` overrides the expected Developer ID team (default `YMN3MW57X2`).

A `file://` feed accepts a `file://` archive only, so a local test can serve a signed manifest and
a zipped build from disk. The updater refuses to swap a bundle that does not pass the checks
above; for a local ad-hoc build the check is "valid ad-hoc signature, same (absent) team", which
is how the swap was exercised against two scratch bundles.

Checks run:

```sh
RUSTC=$HOME/.rustup/toolchains/1.99.1-aarch64-apple-darwin/bin/rustc cargo check
RUSTC=$HOME/.rustup/toolchains/1.99.1-aarch64-apple-darwin/bin/rustc cargo test --lib update::
```

Tests cover semver ordering (including pre-releases), the RFC 8032 Ed25519 vector, target
selection/validation, and a fixture manifest signed with an OpenSSL-generated key (including a
tampered-bytes rejection). `a_published_feed_verifies` is a network-gated end-to-end check: point
`SPLICE_UPDATE_TEST_FEED` and `SPLICE_UPDATE_TEST_PUBKEY` at a real release and it fetches
`latest.json` + `.sig` and runs the same `ring` verification the app does.

The download/verify/swap path was smoke-tested locally without a release: two ad-hoc-signed
scratch bundles (`0.2.0` and `0.3.0`), a `file://` feed signed with a throwaway Ed25519 key, and
an old bundle launched in a scratch `Applications` folder. The updater downloaded the zipped
archive, verified it, staged it beside the old bundle, the old process exited, the helper swapped
the bundles and opened the new one, and the installed `Info.plist` read `0.3.0` with the old copy
removed. The helper was also run by itself against scratch bundles. Rollout bucketing, install on
quit, and automatic rollback after a bad launch (beyond the helper restoring a failed swap) are
still design notes below.

## Risks and open questions

### Signing identities

- A Developer ID Application certificate and Apple Developer Program membership are required;
  ad-hoc builds cannot pass `spctl`, and changing the signing identity changes TCC/authorization
  state. Existing ad-hoc installs can still take the first notarized release: the updater accepts
  ad-hoc → Developer ID team `YMN3MW57X2` when the new bundle passes `spctl`. It never accepts
  team-signed → ad-hoc, so a signed install cannot be downgraded to unsigned code. Test one such
  update from the current ad-hoc build (TCC state may reset) before announcing it.
- `TeamIdentifier` must be baked into or verified against the running app; checking only "some
  valid signature" is weaker. The update's bundle id and short version must match the signed
  manifest, and the manifest's Ed25519 signature is the root of trust in every case.
- Certificate expiry/revocation: keep the cert and its password in the protected environment, renew
  before expiry, and test a dummy notarization monthly.

### Notarization credentials

- The App Store Connect API key (`.p8` + key id + issuer id) is long-lived and can submit software
  under the team's name. Store it only in the `release` environment, restrict the environment to a
  protected tag/branch, and rotate it if a runner is compromised. An Apple ID app-specific password
  is a fallback but is easier to phish and harder to scope.
- Notarization is asynchronous and can reject an app for an unsigned nested dylib, missing
  timestamp, or hardened-runtime violation. Run `codesign --verify --deep --strict`, `spctl`, and a
  clean-VM launch before publishing.

### The update signing key

- A single Ed25519 key is a single point of failure: lose it and you cannot ship updates (only a
  manual reinstall with a new public key); leak it and an attacker can sign manifests, though they
  still need the Developer ID to produce a runnable bundle. Keep it offline, use an environment
  with required reviewers, and plan a two-key rotation (`key_id` + accepted-keys list).
- Never let the build job see the key. The skeleton signs in the `release` environment after
  downloading the build artifact; verify the artifact's SHA-256 before signing.

### Quarantine, translocation, and permissions

- An app launched from `~/Downloads` or a mounted DMG is translocated/read-only and cannot replace
  itself. Detect it and offer the DMG; do not prompt for admin credentials or use deprecated
  privileged helpers.
- `/Applications` is not always writable by the user. `~/Applications` is the reliable per-user
  location; document it. A failed swap must leave the old app untouched.
- Files the app writes itself are not quarantined, but Gatekeeper still assesses the staged bundle;
  the code-signature and TeamIdentifier checks are the real defence, not the xattr.
- Updating while a download is writing or a video is playing can corrupt state. Defer the swap;
  expose "Install on quit" only for people who want it.

### GitHub as the update host

- Release assets and the "latest" pointer are mutable by anyone with write access; tags can be
  force-pushed. The manifest signature and Apple code signature are what make this safe, not
  GitHub's immutability.
- `releases/latest/download/...` follows a redirect to a CDN URL. Clients must follow redirects,
  enforce HTTPS, and not cache the manifest forever. GitHub rate-limits unauthenticated API calls,
  but direct asset downloads are not the API; do not use the REST "latest release" endpoint as the
  feed.
- Release drafts are invisible to the feed until published; that is the desired atomicity. A
  deleted release or a repository rename breaks the feed URL: keep a stable feed URL (a domain or
  Pages redirect) if the repository is ever likely to move.
- Asset size (2 GiB) and count (1000) are ample now but rule out accumulating every historical
  binary in one release. GitHub availability/outages are outside our control; a mirror or a second
  feed URL is the escape hatch.

### Staged rollout and rollback

- `rollout.percent` only protects clients that implement it; a first rollout-capable release cannot
  retroactively stage older clients. Make it part of the first notarized release or accept the
  caveat.
- Manifest caching can make a percentage change lag; test the CDN TTL before relying on
  hour-level control.
- A build that crashes before writing "last good" cannot self-recover without a helper. Keep the
  previous bundle and offer a manual revert; do not silently downgrade data.
- Rollback by publishing an older version does not work for clients that only move forward. Use a
  new patch version with the old code, or a manifest flag that explicitly permits downgrade for a
  critical fix. Keep at least two previous releases' assets.

### Universal builds, libmpv, and bundle size

- Homebrew's mpv/libmpv and its dependency tree are arm64 on this machine; a universal `.app`
  would need universal dylibs and a `lipo` step, or a different mpv build. Ship `macos-arm64` and
  add `macos-x64` when there is an Intel build; the manifest already supports per-target keys.
- The bundle carries libmpv and its dylibs, so it is tens of megabytes. Deltas (Sparkle
  `generate_appcast`, or an `ocpatch`-style patcher) are a later optimisation; full-zip updates are
  simpler and easier to verify.
- Every Mach-O in `Contents/Frameworks` must be signed with the team identity, hardened runtime and
  a timestamp for notarization; `dylibbundler` output is not automatically timestamped. The sign
  job re-signs every Mach-O inside-out (no `--deep` to sign), and `--deep` is used only for
  verification. Homebrew's libmpv links LuaJIT, so the hardened runtime needs the JIT entitlements
  in `macos/Splice.entitlements`; library validation stays enabled because every nested Mach-O is
  signed by this team.

### Behaviour and UX

- Auto-update must not interrupt playback or a download; stage silently, prompt at a safe moment,
  and let the palette show progress/status.
- Users who launch from a read-only location need a clear path to a writable install, not a failed
  "update" dialog.
- The app has no native menu bar integration today; the palette is the command surface. Add a real
  "Check for Updates…" menu item later if Rune exposes an `NSMenu`, and keep the same command.
- Launch checks are implemented behind the `Update automatically` setting, which defaults off to
  match the explicit-prompt design. Periodic/focus checks with a persisted `last_check` and
  jittered deadline remain future work.

## Decision log

| Decision | Why | Rejected alternative |
| --- | --- | --- |
| Custom Rust updater | The app is a Rune/Rust binary with no Objective-C app delegate; the bundle already has a hand-rolled packaging script. | Embedding Sparkle (extra framework, XPC services, ObjC bridge, numeric build requirements); Tauri's updater (not a Tauri app). |
| GitHub Releases as host | No infrastructure, familiar download page, tags/notes/releases already fit the workflow, and GitHub's "latest" excludes pre-releases. | A self-hosted release service (Hex/OpenCode style) — more moving parts to run and secure. |
| Signed `latest.json` + appcast mirror | Protects the manifest and rollout metadata even if the repo is compromised, while keeping Sparkle interoperability. | Unsigned manifest + HTTPS/hashes only (Hex/OpenCode style); appcast-only (ties us to Sparkle's lifecycle). |
| `.zip` for the updater, `.dmg` for humans | `ditto`-created zips preserve code signatures and are what Sparkle/electron-updater/Tauri use; DMGs are the Finder-friendly download. | DMG-only (mounting/notarizing a DMG for every update is slower and more fragile). |
| Per-arch now, universal later | Homebrew libmpv is arm64; a universal bundle would be a lie until every dylib is universal. | Shipping a mislabeled "universal" zip; static-linking mpv now. |
| Prompt, not silent | A media app can be playing; restarting under the user is hostile. Background download keeps the wait short. | Fully silent relaunch; forced update on launch. |
| No deltas in v1 | Full zips are simple to verify and the app is small enough; deltas add a second format and failure mode. | Immediate `ocpatch`/Sparkle delta work. |
| Numeric `CFBundleVersion` | Sparkle and support tooling expect an increasing build number; the commit is preserved separately. | Keeping the commit as the build version (works for our own compare, not for Sparkle or future tooling). |
