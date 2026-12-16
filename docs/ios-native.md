# Splice for iOS (native UIKit app)

`apple/SpliceApp` is the brand-new native **UIKit** iOS client for Splice on top of the shared Rust
core (`crates/splice-core` + `crates/splice-ffi` UniFFI facade, exposed through the
`apple/SpliceCore` Swift package). It is independent from the legacy Rune iOS edition in
`src/ios/` / `scripts/ios*.sh`, which is untouched and keeps its own bundle id.

- **Bundle id:** `app.splice.native` (the Rune iOS edition uses `app.splice.ios` / `.dev`).
- **Minimum OS:** iOS 17.0 (UIKit, Swift 5 language mode to match the generated bindings).
- **Devices:** iPhone + iPad, portrait UI; the player supports landscape.
- **No downloads** in v1.

## Project layout

```
apple/SpliceApp/
  SpliceApp.xcodeproj/            checked-in Xcode project (plain `xcodebuild`, no generator)
  Config/iOS-Info.plist           ATS media/local-network keys, background audio, dark style
  SpliceApp/
    Shared/                       iOS/tvOS-reusable code (no UIKit-only imports except theme/views)
      Models.swift                Codable mirrors of the core's JSON DTOs + image URL helper
      CoreService.swift           off-main FFI wrappers (SpliceAPI) + AppState (session/profiles)
      ImagePipeline.swift         BlurHash cache + fetch + ImageIO downsample + memory cache
      PlaybackEngine.swift        PlaybackHandle polling (tick/stop/skip) off the main thread
      Theme.swift                 palette/typography tokens, FadeImageView, small views
      MediaFormat.swift           formatting + card/grid layout metrics
    iOS/                          UIKit screens
      AppDelegate.swift, SceneDelegate.swift, MainTabBarController.swift
      SignInViewController.swift  first-run sign-in + saved profiles
      HomeViewController.swift    core home rows as horizontal shelves
      LibraryGridViewController.swift  Movies / Shows paged poster grid + sort menu
      SearchViewController.swift  debounced search (movies, shows, episodes)
      DetailViewController.swift  backdrop/poster, metadata, Play/Resume, seasons + episodes
      ZoomTransition.swift        shared-element poster animator + interactive back driver
      PlayerViewController.swift  AVPlayerViewController + skip pill / Up Next card
      Views.swift                 MediaCardCell, ShelfHeaderView, StatusView
  SpliceAppUITests/               XCUITest helpers for screenshots, transitions, playback, scrolling
```

A future tvOS target can reuse `Shared/` (models, API wrappers, image pipeline, playback engine,
theme tokens, formatting) and add its own `tvOS/` folder of focus-driven views: the target is a
synchronized-folder Xcode project, so a tvOS target only needs to include the `Shared` group.

## Build and run

```sh
scripts/ios-native.sh                 # builds XCFramework (debug) + app for iOS Simulator
scripts/ios-native.sh device          # builds release XCFramework + development-signed device app
```

The script runs `scripts/build-apple-core.sh` (requires the Rust 1.99.1 toolchain with the Apple
targets and Xcode with the iOS SDK), then `xcodebuild` with `-derivedDataPath
apple/SpliceApp/build` (gitignored). `SpliceCoreFFI.xcframework` is gitignored and must be built
by the script before opening the project.

Simulator:

```sh
xcrun simctl boot 'iPhone 17' && open -a Simulator
xcrun simctl install booted apple/SpliceApp/build/Build/Products/Debug-iphonesimulator/SpliceApp.app
xcrun simctl launch booted app.splice.native
```

On first run, enter the Jellyfin server URL (http://host:8096), username and password. Saved
profiles and the active session are persisted by the core in the app's
`Application Support/Splice` directory (tokens are currently plaintext JSON, 0600, same as the
other editions).

### Device install (development signing)

`scripts/ios-native.sh device` builds with the existing Apple Development team
(`YMN3MW57X2`, override with `SPLICE_TEAM_ID`) using automatic signing and
`-allowProvisioningUpdates`. The bundle id `app.splice.native` needs its own App ID / development
profile (Xcode creates it automatically when an account for the team is signed in):

```sh
scripts/ios-native.sh device
APP=apple/SpliceApp/build/Build/Products/Release-iphoneos/SpliceApp.app
xcrun devicectl device install app --device <UDID> "$APP"
xcrun devicectl device process launch --device <UDID> app.splice.native
```

The device must be unlocked, trusted and have Developer Mode enabled; no distribution
certificates, TestFlight/App Store or keychain changes are involved. To reach a Jellyfin server
on the LAN, the phone must be on the same network (e.g. `http://<mac-hostname>:8096`);
`NSAllowsLocalNetworking` and `NSAllowsArbitraryLoadsForMedia` are set for plain-HTTP media.

### Test hooks (launch environment only; no credentials in the repo)

The app reads optional environment variables for automated runs (XCUITest / scripts):

- `SPLICE_E2E_AUTO_SIGNIN=1` + `SPLICE_E2E_SERVER`, `SPLICE_E2E_USER`, `SPLICE_E2E_PASS`: sign in
  on launch (dev fixture `scripts/dev-jellyfin.py --port 18142 --real-images`).
- `SPLICE_E2E_SERVER` / `SPLICE_E2E_USER` / `SPLICE_E2E_PASS` (without auto sign-in): prefill the
  sign-in form.
- `SPLICE_E2E_SLOW_ZOOM=<seconds>`: slow the poster zoom transition for frame capture.
- `SPLICE_E2E_REDUCE_MOTION=1`: exercise the Reduce Motion cross-fade fallback.
- `SPLICE_E2E_LABS=up-next,watch-stats`: enable those native labs before signing in.

Never point playback tests at a real Jellyfin library: playback sends `Playing` /
`Playing/Progress` / `Stopped` reports (they move resume points / watched flags). Use the loopback
fixture server for playback and only read from real servers.

## Architecture

- **Core access.** Every FFI call and JSON decode runs on a concurrent background queue
  (`CoreRunner`); `@MainActor AppState` only holds the decoded `Session`, saved profiles and
  library list. `SpliceAPI` wraps `home`, `libraries`, `itemInfo`, `seasons`, `episodes`,
  `searchMedia`, `libraryQuery`, `setFavorite` and `defaultPlaybackOptions`.
- **Image pipeline.** Card image URLs are built directly (same formula as the core's
  `itemImageUrl`: `fillWidth`/`fillHeight`/`quality`/`tag`) so no FFI is needed per cell. The
  core's `blurhashDecode` produces a small cached RGBA image shown immediately (`FadeImageView`);
  a separate utility queue decodes real bytes via `imageFetch` (core disk cache + HTTP) and
  downsamples them with ImageIO (`CGImageSourceCreateThumbnailAtIndex`) to the cell's pixel size,
  then `NSCache` keeps them (cost-capped 96 MB). In-flight requests coalesce; visible loads use
  up to 6 concurrent slots, prefetched ones 2. Memory hits are applied without animation; fresh
  images cross-fade in 0.24 s (reduced to a cut with Reduce Motion).
- **Home.** `home()` rows become orthogonal-scrolling shelves in a
  `UICollectionViewCompositionalLayout` (Continue Watching, Next Up, Recently Added), with
  poster cards (progress bar + two-line text), headers, pull-to-refresh, prefetching and a diffable
  data source. Episodes open their series detail page.
- **Movies / Shows.** `libraryQuery` paged 100 at a time, title ascending by default, with a sort
  menu (Title, Date added, Release date, Rating, Runtime, Random + Ascending/Descending). Layout
  uses fixed-size items computed from the container width (3 columns on a phone, more on iPad),
  no self-sizing cells, no layout on scroll; `UICollectionViewDataSourcePrefetching` warms images
  and triggers the next page; cells are configured with plain frame math.
- **Search.** `UISearchController` with a 300 ms debounce calling the new `searchMedia` core
  function (movies, series and episodes), grouped into Movies / Shows / Episodes grids with the
  same poster cards and transition.
- **Detail.** Backdrop (BlurHash → image) with gradient, poster, title, metadata (year, runtime,
  rating, score, genres), overview, Play/Resume + Start Over, and for series a season picker
  (pills) + episode list (16:9 still with progress, code/runtime, title, overview). Tapping an
  episode plays it; Play resumes the in-progress episode of the selected season or starts the
  first. Info is cached in memory per item for instant re-opens.
- **Shared-element transition.** `ZoomAnimator` (a `UIViewControllerAnimatedTransitioning`)
  snapshots the tapped card's image view and flies it from the card frame into the detail page's
  poster slot while the page fades in; pop reverses it. `ZoomTransitionCoordinator` is the
  navigation delegate and supplies a `UIPercentDrivenInteractiveTransition` for the detail page's
  left-edge `UIScreenEdgePanGestureRecognizer`, so the back gesture is interactive and
  reversible (cancel springs the poster home). Reduce Motion falls back to a cross-fade; if the
  source cell is no longer visible the transition cross-fades instead.
- **Playback.** `PlaybackEngine` wraps the core's `PlaybackHandle`: `playbackStart` with
  `defaultPlaybackOptions()` (saved player.json flags, labs, recap mode, skip settings),
  `tick` every 0.5 s on a background queue with the AVPlayer snapshot, `stop` once on close.
  `PlayerViewController` hosts `AVPlayerViewController` (direct MP4 or Jellyfin HLS transcode),
  applies returned actions (resume seek, play/pause, audio/subtitle selection by language/title,
  disable subtitles, clear ended, close), swaps items for next-episode autoplay, renders the skip
  pill ("Skip Intro/Recap/Credits · countdown") and the Up Next card ("Next episode in Ns" +
  "Watch credits") from `skipPrompt`, sets external metadata / Now Playing / remote commands,
  and activates a `.playback`/`.moviePlayback` audio session. Failed playback shows an alert and
  reports stop.
- **Sign-in / profiles.** Server URL + username/password through `Core.signIn`, with saved
  profiles listed on the first-run screen (tap to activate via `Core.activate`); the Home account
  menu switches profiles, adds an account, or signs out (`Core.signOut`).

## Core / FFI additions

- `splice_core::api::search_media(session, term)` and UniFFI `search_media(session_json, term)`
  return movies, series **and episodes** (limit 40) for the native Search tab. The existing
  `search()` (movies + series, limit 24) used by desktop/web is unchanged.
- Regenerate the Swift package with `scripts/build-apple-core.sh` after changing the facade.

## Accessibility

- Cards, episode rows, skip/Watch-credits buttons and profile rows are single VoiceOver elements
  with descriptive labels (title, subtitle, % watched, "episode", hints) and button traits.
- Body/label fonts are `UIFontMetrics`-scaled with `adjustsFontForContentSizeCategory`; card
  heights derive from the scaled line heights; buttons allow growing heights.
- Typography follows the Splice weight rule: regular body/labels/episode text, medium button
  labels only, semibold section headings/wordmark, bold page titles/detail hero. Selected chips
  change fill/ink only.
- Reduce Motion swaps the zoom for a cross-fade and skips image cross-fades.

## Known gaps / v1 limits

- Quick Connect is not implemented in the core yet; only URL + username/password sign-in.
- No settings/labs screen, watch stats, downloads, trickplay/chapters UI, PiP controls UI, or
  quality picker; default playback options come from the core's saved flags/labs.
- Sort only (no genre/year/rating filters) in Movies/Shows; search has no "see all" paging.
- `imageFetch` keeps its disk cache under the core storage root (Application Support) rather than
  Library/Caches for now; tokens are plaintext `profiles.json` 0600 (same as desktop).
- On-device smoothness/playback QA (HDR/Atmos, subtitle burn-in) has not been performed on a
  physical device beyond install; symbol/scroll profiling was not measured in this pass (see the
  scratchpad REPORT.md).
