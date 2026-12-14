# playa-rune

A minimal Jellyfin browser built with [Rune](https://github.com/anomalyco/rune), a Rust-native UI
framework.

- Server setup (`/System/Info/Public`), sign in (`/Users/AuthenticateByName`), sign out.
- Home (Continue Watching, Next Up, Recently Added), Movies and Shows poster grids with paging.
- The servers this Mac knows and the profiles signed in on each are saved to
  `~/Library/Application Support/playa-rune/profiles.json` (`PLAYA_RUNE_HOME` overrides the
  directory). The old single-server `session.json` is migrated on first launch. `PLAYA_PAGE`
  overrides the grid page size.

```sh
cargo run                         # open the window
cargo run --release
# headless (debug builds): scenes sign in to the test server inline
cargo run -- --list-scenes
cargo run -- --scene home --snap home.png --settle
cargo run -- --realtime --script flow.json --snap out.png --at 5   # real async path
```

Toolchain: Rust (via rustup; Rune pins 1.99.x upstream, stable 1.100 works).

Releases and the in-app updater: [docs/updates.md](docs/updates.md).

Web MVP (browse + sign-in, no video yet): [docs/web-mvp.md](docs/web-mvp.md) — build with
`scripts/web-build.sh`.
