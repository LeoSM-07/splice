<p align="center">
  <img src="macos/AppIcon-1024.png" width="144" height="144" alt="Splice app icon">
</p>

<h1 align="center">Splice</h1>

<p align="center">A minimal Jellyfin client</p>

Splice ships as three editions: Desktop, Mobile and Web. This repository is Splice (Desktop).
Splice for macOS, built with [Rune](https://github.com/anomalyco/rune), a Rust-native UI framework,
is a minimal Jellyfin client.

- Server setup (`/System/Info/Public`), sign in (`/Users/AuthenticateByName`), sign out.
- Home (Continue Watching, Next Up, Recently Added), Movies and Shows poster grids with paging.
- The servers this Mac knows and the profiles signed in on each are saved to
  `~/Library/Application Support/Splice/profiles.json` (`SPLICE_HOME` overrides the directory).
  An install from before the rename has its data moved into that directory on first launch,
  and the old single-server `session.json` is migrated too. `SPLICE_PAGE` overrides the grid
  page size.

```sh
cargo run                         # open the window
cargo run --release
# headless (debug builds): scenes sign in to the test server inline
cargo run -- --list-scenes
cargo run -- --scene home --snap home.png --settle
cargo run -- --realtime --script flow.json --snap out.png --at 5   # real async path
```

Toolchain: Rust (via rustup; Rune pins 1.99.x upstream, stable 1.100 works).

Releases and the in-app updater: [docs/updates.md](docs/updates.md). Internal, unpublished dev
builds for trying a branch before merge: [docs/dev-builds.md](docs/dev-builds.md). User-facing
changes go in [CHANGELOG.md](CHANGELOG.md), which the app embeds for its "What's new" sheet and
the release job uses as the GitHub release body.

Splice (Web) MVP (browse + sign-in + video): [docs/web-mvp.md](docs/web-mvp.md) —
build with `scripts/web-build.sh`.

Splice (iOS) initial port (browse, sign-in and playback in the system player; no downloads yet):
[docs/ios.md](docs/ios.md) — build with `scripts/ios.sh --install`.
