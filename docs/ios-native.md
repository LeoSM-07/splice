# Splice for iOS (native UIKit app)

`apple/SpliceApp` is the native **UIKit** iOS client for Splice on top of the shared Rust core
(`crates/splice-core` + `crates/splice-ffi` UniFFI facade, exposed through the
`apple/SpliceCore` Swift package). It is independent from the legacy Rune iOS edition in
`src/ios/` / `scripts/ios*.sh`, which is untouched and keeps its own bundle id.

- **Bundle id:** `app.splice.native` (the Rune iOS edition uses `app.splice.ios` / `.dev`).
- **Minimum OS:** iOS 17.0 (UIKit, Swift 5 language mode to match the generated bindings).
- **Devices:** iPhone + iPad; the player supports landscape.
- **No downloads** in v1.
- **Platform primitives first:** system navigation bars, tab bar (UITab / UISearchTab), system
  zoom transition, AVPlayerViewController, semantic system colours and Dynamic Type text styles.
  No custom chrome or hand-rolled transition/popover/sheet code.

## Project layout

```
apple/SpliceApp/
  SpliceApp.xcodeproj/            checked-in Xcode project (plain `xcodebuild`, no generator)
  Config/iOS-Info.plist           ATS media/local-network keys, background audio, dark style
  SpliceApp/
    Shared/                       iOS/tvOS-reusable code
      Models.swift                Codable mirrors of the core's JSON DTOs + image URL helper
      CoreService.swift           off-main FFI wrappers (SpliceAPI) + AppState (session/profiles)
      ImagePipeline.swift         BlurHash cache + fetch + ImageIO downsample + memory cache
      PlaybackEngine.swift        PlaybackHandle polling (tick/stop/skip) off the main thread
      Theme.swift                 system semantic colours, Dynamic Type fonts, FadeImageView, PillButton
      MediaFormat.swift           formatting + card/grid layout metrics
    iOS/                          UIKit screens
      AppDelegate.swift, SceneDelegate.swift, MainTabBarController.swift
      SignInViewController.swift  first-run sign-in + saved profiles
      HomeViewController.swift    core home rows as horizontal shelves
      LibraryGridViewController.swift  Movies / Shows paged poster grid + sort menu
      SearchViewController.swift  UISearchController + debounced search (movies, shows, episodes)
      DetailViewController.swift  backdrop/poster, metadata, Play/Resume, seasons + episodes
      PlayerViewController.swift  SplicePlayerViewController: AVPlayerViewController + skip / Up Next overlay
      MediaActions.swift          context-menu actions + push/play helpers
      Views.swift                 MediaCardCell, ShelfHeaderView, StatusView
  SpliceAppUITests/               XCUITest helpers (screenshots, transitions, playback, scrolling)
```

`Shared/` has no iOS-only screen code, so a future tvOS target can include the same `Shared`
folder plus its own focus-driven views (the project uses synchronized folder groups).

## Build and run

```sh
scripts/ios-native.sh                 # builds XCFramework (debug) + app for iOS Simulator
scripts/ios-native.sh device          # builds release XCFramework + development-signed device app
```

The script runs `scripts/build-apple-core.sh` (Rust 1.99.1 toolchain with the Apple targets,
Xcode with the iOS SDK), then `xcodebuild` with `-derivedDataPath apple/SpliceApp/build`
(override with `SPLICE_IOS_DERIVED_DATA`; gitignored). `SpliceCoreFFI.xcframework` is
gitignored and must be built by the script before opening the project.

Simulator:

```sh
xcrun simctl boot 'iPhone 17' && open -a Simulator
xcrun simctl install booted apple/SpliceApp/build/Build/Products/Debug-iphonesimulator/SpliceApp.app
xcrun simctl launch booted app.splice.native
```

On first run, enter the Jellyfin server URL (http://host:8096), username and password. Saved
profiles and the active session are persisted by the core in the app's
`Application Support/Splice` directory (tokens are plaintext JSON, 0600, same as the other
editions).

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
certificates, TestFlight/App Store or keychain changes are involved. For a LAN Jellyfin server
the phone must be on the same network (e.g. `http://<mac-hostname>:8096`);
`NSAllowsLocalNetworking` and `NSAllowsArbitraryLoadsForMedia` are set for plain-HTTP media.

### Test hooks (launch environment only; no credentials in the repo)

- `SPLICE_E2E_AUTO_SIGNIN=1` + `SPLICE_E2E_SERVER`, `SPLICE_E2E_USER`, `SPLICE_E2E_PASS`:
  sign in on launch (dev fixture `scripts/dev-jellyfin.py --port 18142 --real-images`).
- `SPLICE_E2E_SERVER` / `SPLICE_E2E_USER` / `SPLICE_E2E_PASS` (without auto sign-in): prefill
  the sign-in form.
- `SPLICE_E2E_REDUCE_MOTION=1`: exercise the Reduce Motion image-fade fallback.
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
  images cross-fade in 0.24 s (cut with Reduce Motion).
- **Home.** `home()` rows become orthogonal-scrolling shelves in a
  `UICollectionViewCompositionalLayout` (Continue Watching, Next Up, Recently Added), with
  poster cards (progress bar + two-line text), headers, pull-to-refresh, prefetching and a
  diffable data source. Episodes open their series detail page.
- **Movies / Shows.** `libraryQuery` paged 100 at a time, title ascending by default, with a
  sort menu (Title, Date added, Release date, Rating, Runtime, Random + Ascending/Descending).
  Layout uses fixed-size items computed from the container width (3 columns on a phone, more on
  iPad), no self-sizing cells, no layout on scroll; `UICollectionViewDataSourcePrefetching` warms
  images and triggers the next page; cells use manual frame math.
- **System navigation and chrome.** Standard `UINavigationController` per tab with the system
  bar appearance (no opaque/black appearance overrides; iOS 26 Liquid Glass scroll-edge effect,
  large→inline title collapse), `prefersLargeTitles` on tab roots with `.always` large titles,
  inline titles on pushed screens, automatic content inset adjustment so content scrolls under
  the bars, and a `UIBarButtonItem` (SF Symbol `person.fill` + `UIMenu`) for the account menu.
  Colours are semantic system colours (`.systemBackground`, `.label`, `.secondaryLabel`,
  `.separator`, `.tintColor`) and fonts are Dynamic Type fonts derived from system text styles.
- **Search.** On iOS 18+ the Search tab is the system `UISearchTab` in a `UITabBarController`
  using the `UITab` API (iOS 26: `automaticallyActivatesSearch`, search field integrated with
  the tab bar; cancelling restores the previous tab). iOS 17 falls back to `setViewControllers`
  with a `UITabBarItem`. `SearchViewController` uses a standard `UISearchController` in
  `navigationItem.searchController` with `searchResultsUpdater` and a 300 ms debounce calling
  the core's `searchMedia` (movies, series, episodes), grouped into Movies / Shows / Episodes
  poster grids.
- **Detail.** Backdrop (BlurHash → image) with gradient, poster, title, metadata (year, runtime,
  rating, score, genres), overview, Play/Resume + Start Over, and for series a season picker
  (pills) + episode list (16:9 still with progress, code/runtime, title, overview). Tapping an
  episode plays it; Play resumes the in-progress episode of the selected season or starts the
  first. Info is cached in memory per item for instant re-opens.
- **Poster→detail zoom.** Opening a title is a normal `pushViewController`. On iOS 18+ the
  detail controller sets `preferredTransition = .zoom(sourceViewProvider:)` and returns the
  tapped card's image view (`ZoomSourceProviding`), so both push and pop use the system zoom
  transition and the system interactive edge-swipe back gesture. iOS 17 uses the standard push.
  No custom animator or gesture recognizer is involved; Reduce Motion is the system's.
- **Context menus.** Long-press on a poster card shows the standard `UIContextMenuInteraction`
  menu (`collectionView(_:contextMenuConfigurationForItemAt:point:)`) with Play (movies and
  episodes), Go to Series (episodes) and View Details.
- **Sign-in / profiles.** Server URL + username/password through `Core.signIn`, with saved
  profiles listed on the first-run screen (tap to activate via `Core.activate`). The Home
  account menu switches profiles, adds an account, or signs out (`Core.signOut`). "Add Account"
  is a standard `.pageSheet` navigation controller with a system Cancel bar button and a large
  detent.
- **Playback.** `PlaybackEngine` wraps the core's `PlaybackHandle`: `playbackStart` with
  `defaultPlaybackOptions()` (saved player.json flags, labs, recap mode, skip settings), `tick`
  every 0.5 s on a background queue with the AVPlayer snapshot, `stop` once.
  `SplicePlayerViewController` is an `AVPlayerViewController` presented full screen with system
  transport controls, PiP/AirPlay and the system close button. It applies returned actions
  (resume seek, play/pause, audio/subtitle selection by language/title, disable subtitles, clear
  ended, close), swaps items for next-episode autoplay, and shows the skip pill / Up Next card in
  AVKit's `contentOverlayView` from `skipPrompt` ("Skip Intro/Recap/Credits · countdown", "Next
  episode in Ns" + "Watch credits"). It sets external metadata, Now Playing info + remote
  play/pause commands, and a `.playback`/`.moviePlayback` audio session; failures show a
  standard alert and report stop on dismissal.
- **Accessibility.** Cards, episode rows, skip/Watch-credits buttons and profile rows are single
  VoiceOver elements with descriptive labels/traits/hints. Body/label fonts use Dynamic Type
  with `adjustsFontForContentSizeCategory`; card heights derive from the scaled line heights.
  Typography follows Splice's weight rule (regular body/labels, medium button labels, semibold
  section headings/wordmark, bold page titles/detail hero). Reduce Motion skips image fades.

## Core / FFI additions

- `splice_core::api::search_media(session, term)` and UniFFI `search_media(session_json, term)`
  return movies, series **and episodes** (limit 40) for the native Search tab. The existing
  `search()` (movies + series, limit 24) used by desktop/web is unchanged.
- Regenerate the Swift package with `scripts/build-apple-core.sh` after changing the facade.

## Known gaps / v1 limits

- Quick Connect is not implemented in the core yet; only URL + username/password sign-in.
- No settings/labs screen, watch stats, downloads, trickplay/chapters UI, PiP controls UI, or
  quality picker; default playback options come from the core's saved flags/labs.
- Sort only (no genre/year/rating filters) in Movies/Shows; search has no "see all" paging.
- `imageFetch` keeps its disk cache under the core storage root (Application Support) rather
  than Library/Caches for now; tokens are plaintext `profiles.json` 0600 (same as desktop).
- On-device smoothness/playback QA has not been performed beyond install (the test phone was
  locked at launch time); scroll profiling numbers are not available in this pass (see the
  scratchpad REPORT.md).
