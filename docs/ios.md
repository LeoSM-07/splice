# Splice (iOS)

A native iOS shell for Splice: the same Jellyfin data layer as Desktop and Web, with a phone UI
built for touch. Scope matches the [Web MVP](web-mvp.md) (server setup, sign-in/out, profiles,
home rows, library browsing, detail pages and search) plus **video playback in the system player**
(AVKit; see [Video playback](#video-playback)). **No downloads** in this pass.

This is the first port, not a shippable App Store client. It builds and runs on the iOS
Simulator and uses Rune's UIKit shell; the remaining work is listed at the end.

## What works

- **Server setup**: Jellyfin address (`/System/Info/Public`), sign-in (`/Users/AuthenticateByName`),
  wrong-password and unreachable-server messages, change server, sign out.
- **Profiles**: multi-profile and multi-server state from the shared `profiles.rs`. The iOS
  "Who's watching?" screen, account sheet, profile switch, manage mode, add profile and sign out
  are all native sheets/screens, not desktop popovers.
- **Home**: Continue Watching, Next Up and Recently Added as horizontally scrolling poster
  shelves with progress bars and watched marks.
- **Movies / Shows**: phone grids (three across on a 390 pt phone, more on wider screens),
  library picker chips, pull-to-end paging (the tail fetches the next page), refresh.
- **Search**: the shared local-index + debounced server search, shown as a grouped list with
  poster thumbnails. Tapping a result pushes its detail page.
- **Detail**: backdrop hero, poster, title, year/rating/runtime/score, genres, overview with
  Show More/Less, season chips and episode rows for series, Cast & Crew, More Like This.
- **Playback**: Play/Resume, episode rows and the action sheet's Play / Resume / Play from
  beginning open a full-screen `AVPlayerViewController` at the resume point. Jellyfin hears
  Playing, Progress (pause/unpause, seeks, every 10 s) and Stopped, so Continue Watching, Next Up
  and watched state follow along; closing the player returns to the page it was opened from,
  refreshed. An episode that plays to its end goes straight on to the next one.
- **Servers**: list every known server with reachability, switch, add, rename, remove with a
  confirmation sheet.
- **Platform behaviour**: a native UIKit bottom tab bar (Home / Movies / Shows / Search /
  Profile) — on iOS 26+ the floating Liquid Glass capsule, with UIKit's selection animation and
  haptics, SF Symbols and Dynamic Type — over Rune content that scrolls behind it; safe areas top
  and bottom, software-keyboard padding on forms and sheets, light/dark following the system,
  44 pt controls, long-press for item actions, bottom sheets with a scrim and grabber, and a
  left-edge swipe (or Back chevron) to pop a detail page.
- **Shared layers unchanged**: API, HTTP (`ureq`), cache, store, profiles, servers and search are
  the same modules as macOS and web. Only the UI is iOS-specific.

## What is stubbed or missing

| Area | State |
|---|---|
| Video | Works through AVKit (below). Not yet: a quality/bitrate menu, an "Up Next" countdown, chapters/trickplay in the scrubber, a custom Rune player, and playback of formats outside AVFoundation without a server that can transcode. |
| Downloads | Not implemented. No download module or UI is compiled for iOS: `DOWNLOADS` is false there and `downloads`/`downloads_view` are macOS-only. There is no Downloads tab. |
| Keychain | Profile tokens still live in `profiles.json` in Application Support (0600 on desktop). Move them to `rune::credentials` / Keychain before shipping. |
| Cache location | Images still cache under Application Support, not `NSCachesDirectory`; iOS may back them up. Move before release. |
| Lifecycle | `on_focus` refreshes Home; there is no background refresh, state restoration or memory-warning cache trim beyond Rune's own. |
| iPad | The layout is phone-first. It works on iPad (wider grids), but there is no sidebar/split view. |
| Pull to refresh | A Refresh button in the Movies/Shows header stands in for it. |
| Deep links / Handoff | Not wired. |
| Packaging | A simulator `.app` is produced, and `scripts/dev-deploy.sh --ios` installs Splice Dev on the paired iPhone; TestFlight, App Store review, privacy manifest audit and a demo Jellyfin server are still to do. |
| Tests | None for iOS beyond `cargo check` and simulator screenshots. The app's Rust unit tests still run on the host. |

## Build and run

Requirements:

- Full Xcode (not just Command Line Tools) with an iOS SDK. On a machine where `xcode-select`
  points at CLT, either select Xcode or let the script set `DEVELOPER_DIR`:
  `sudo xcode-select -s /Applications/Xcode.app`.
- Rust with the iOS targets:
  ```sh
  rustup target add aarch64-apple-ios-sim aarch64-apple-ios
  ```
  The app pins Rune at a rev that needs Rust 1.96+ (Rune's own CI uses 1.99.1).
- A booted simulator:
  ```sh
  xcrun simctl list devices available
  xcrun simctl boot "iPhone 17e"   # or any iPhone
  open -a Simulator                 # optional; simctl works headless
  ```

Build, install and launch:

```sh
scripts/ios.sh --install
```

The script finds Rune's own `scripts/ios-app` bundler through the pinned dependency, builds
`--bin splice` for `aarch64-apple-ios-sim`, adds the app icon and `ios/Info.plist`, ad-hoc signs
the bundle, installs it and launches `app.splice.ios`. It defaults to the simulator; pass
`--release`, `--target device`, `--sign`, `--ipa` etc. through to the Rune bundler.

`SPLICE_EDITION=dev scripts/ios.sh` builds the internal **Splice Dev** flavour instead: bundle
id `app.splice.ios.dev`, display name `Splice Dev`, the orange dev icon and `branch@commit` in
Profile > About. Installing that build on a real iPhone is one command from a worktree, with
signing done on the laptop that owns the Apple account:

```sh
scripts/dev-deploy.sh --ios
```

See [dev-builds.md](dev-builds.md#deploying-to-the-iphone) for the flags, the one-time setup
(Developer Mode, trusting the developer, one keychain **Always Allow**) and what the script does
when the phone is locked, has no profile, or is not connected.

Useful environment variables:

- `SPLICE_IOS_TOOLCHAIN` (default `1.99.1`) — rustup toolchain to use. The script prepends that
  toolchain's `bin` because a Homebrew `cargo` can otherwise win over rustup's shims.
- `SPLICE_IOS_BUNDLE_ID` (default `app.splice.ios`, or `app.splice.ios.dev` in the dev flavour)
  — used only when the custom Info.plist is not pinning it; `ios/Info.plist` fixes
  `app.splice.ios`, and the dev flavour generates its plist from it.
- `SPLICE_IOS_TREE` (default the repository this script lives in) — build and bundle another
  worktree with this checkout's packaging code; `scripts/dev-deploy.sh --ios <worktree>` uses it.
- `CARGO_TARGET_DIR` — honored; `scripts/ios.sh` defaults it to this repository's `target/`.

Manual build (what the script wraps):

```sh
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
cargo build --target aarch64-apple-ios-sim
# then bundle target/aarch64-apple-ios-sim/debug/splice with Rune's scripts/ios-app
```

### Trying it against a server

Use a real Jellyfin 10.11 server, or the same fixture the web MVP uses:

```sh
/usr/bin/python3 scripts/dev-jellyfin.py --port 18097
```

Enter `http://127.0.0.1:18097` and any username/password. The macOS `python3` (Homebrew 3.15 in
this environment) can hang in `socket.getfqdn` while binding; the system Python works. On a
device, use your Mac's LAN IP instead of `127.0.0.1` and accept the local-network prompt (the
purpose string is in `ios/Info.plist`).

### Simulator screenshots without tapping

The simulator in this environment is headless (no `Simulator.app` window and no touch driver),
so debug builds accept `SPLICE_IOS_START` to open a screen at launch:

```sh
SIMCTL_CHILD_SPLICE_IOS_START=detail-show xcrun simctl launch booted app.splice.ios
```

Values: `movies`, `shows`, `search`, `profile`, `account`, `servers`, `add-server`, `notice`,
`who`, `actions`, `detail-movie`, `detail-show`, and `play:<movie or series id>` (opens the page
and presses Play/Resume; see [Testing playback](#testing-playback)). It is compiled under
`#[cfg(debug_assertions)]` only, and is a screenshot/manual-test aid, not product behaviour.
Release builds ignore it.

Screenshots from this pass live in `docs/`:

- `ios-setup.png` — first run
- `ios-home.png`, `ios-movies.png`, `ios-shows.png`
- `ios-detail-show.png` — series detail with seasons and episodes
- `ios-actions.png` — long-press/••• action sheet
- `ios-search.png`, `ios-profile.png`, `ios-account.png`, `ios-servers.png`
- `ios-notice.png` — the playback error notice (a stream the server couldn't serve)
- `ios-player.png` — the system player, resumed, with its Liquid Glass controls
- `ios-player-subtitles.png` — an HLS transcode with Jellyfin's WebVTT subtitles selected
- `ios-dark-home.png` — dark mode

## How the port is wired

- `src/ios/` exists only for `cfg(target_os = "ios")`:
  - `mod.rs` — iOS `Ui` state (tab, detail trail, sheet), tab selection, detail push/pop,
    edge-swipe back, toast placement, debug start positions, `AppSpec`/hooks.
  - `host.rs` — the one place that reaches into Rune's UIKit host: the root view controller, the
    clear container between `RuneIosViewController` and `RuneView`, and `present` for UIKit
    controllers (video playback). Keeping native chrome beside the Metal view, rather than inside
    it, is what keeps it in the VoiceOver tree and under a UIKit presentation.
  - `tab_bar.rs` — the standalone `UITabBar`: SF Symbol items, the `UITabBarDelegate` → Rune app
    handle bridge, two-way selection/visibility sync, and the measured height used by the layout.
  - `ui.rs` — iOS type scale, nav bars, 44 pt buttons, poster/avatar/BlurHash widgets, status and
    list rows.
  - `setup.rs` — server and sign-in forms.
  - `browse.rs` — Home shelves, Movies/Shows grids and search.
  - `detail.rs` — the detail page.
  - `player.rs` — the AVKit bridge: presents `AVPlayerViewController`, the audio session,
    item metadata, track selection, Picture in Picture and end-of-item delegate, GCD helpers.
  - `account.rs` — "Who's watching?", the Profile tab, Servers.
  - `sheet.rs` — item actions, account, server picker and server forms.
- `src/lib.rs`:
  - `APP_NAME = "Splice (iOS)"`, `#[cfg(target_os = "ios")] pub ios: ios::Ui` on `State`.
  - `run_app()` calls `ios::run()` on iOS and leaves the desktop spec compiled only off iOS.
  - `playback` is `playback_ios.rs` on iOS (AVKit), `playback_web.rs` on the web and
    `playback.rs` (libmpv) on macOS. `downloads`, `mpv`, `player_icons` and `player_view` are
    compiled out on iOS; `player_api` (item meta, series episodes) is shared.
- `build.rs` no longer links Homebrew libmpv for iOS.
- `ios/Info.plist` and `scripts/ios.sh` are the packaging pieces (scene delegate, local-network
  purpose string, icon, bundle id, signing).
- Images use the existing native image pool (`ImageCache::load`) and `s.images`; the web-only
  `ImageCache::url` path is not used.

### The native tab bar

The bottom bar is a real `UITabBar`, not a Rune-drawn strip. UIKit owns the Liquid Glass material
and floating capsule (iOS 26+), the selection capsule's animation and haptic, hit testing, the SF
Symbol artwork, Dynamic Type and the accessibility labels.

- **Why a standalone `UITabBar` and not a `UITabBarController`.** A tab bar controller wants to
  own the view controllers, and all five tabs would have to share or swap the single `RuneView`.
  Reparenting the Metal view on every tab change would break Rune's display link, safe-area
  accounting and the `RuneIosViewController` that owns system chrome. A standalone bar is the
  supported seam for exactly this: UIKit draws and handles the control, the app owns routing.
- **Why a sibling of `RuneView` and not a subview.** `RuneView` overrides
  `accessibilityElements` with its AccessKit tree; VoiceOver does not descend into subviews of a
  view that publishes its own element list. `host.rs` therefore puts a clear `UIView` between
  `RuneIosViewController` and `RuneView` and hosts the bar there alongside it. The bar is a
  normal UIKit view in the container's accessibility tree, and a UIKit presentation (the future
  player) covers it like a system tab bar. The reparenting leaves Rune's bounds, safe area,
  `CAMetalLayer` and responder chain to `RuneIosViewController` intact. Upstream, a scene-delegate
  hook for app-owned sibling views would remove even this reparenting; the pinned Rune revision
  has none, and the container is the smallest seam that preserves Rune's window, scene and chrome
  controller.
- **Two-way selection.** Taps arrive in `tabBar:didSelectItem:`, are converted to an `ios::Tab`
  and pushed through the Rune `AppHandle` into `ios::select_tab`. Every frame calls `tab_bar::sync`
  so state changes made in Rust (a profile switch resets Home, sign-out, the debug launch
  positions) move the bar's selected item too. Programmatic `selectedItem` changes do not fire the
  delegate, so this does not echo.
- **Height and content behind the glass.** The bar's height is measured from
  `-[UITabBar sizeThatFits:]` (83 pt including the 34 pt home indicator on a 390 pt iPhone under
  iOS 26) and held in an Auto Layout constraint. The page container is full-height, so Rune's
  content paints behind the glass; `ui::Frame::bottom` carries the measured height and pages add
  it as trailing content padding, which lets the last row scroll clear of the bar. The bar is
  hidden on detail pages and while a sheet is open, as before.
- **Not available.** Shrink-on-scroll (`tabBarMinimizeBehavior`) is a `UITabBarController`
  feature that watches a `UIScrollView` in the selected controller; Rune scrolls its own content,
  so there is nothing UIKit can observe and no public API to drive the compact state on a
  standalone bar. The iOS 26 search-tab role (`UITab`'s `.search`) is likewise controller-only,
  so Search stays a normal tab. Both are noted in `tab_bar.rs`.
- **Older iOS.** The same control is a standard translucent tab bar on iOS 15–18; there is no
  Rune-drawn fallback and no `UIDesignRequiresCompatibility` opt-out.

## Video playback

### Why AVKit, not libmpv

The desktop plays through libmpv into a Rune `NativeSurface`. On iOS that path
([ios-port.md](ios-port.md) §3) needs an LGPL MPVKit/FFmpeg build linked statically (with the
relinking obligations that brings to App Store builds), OpenGL ES (deprecated) through EAGL into
a `CVPixelBuffer`, a per-frame copy until Rune's `PixelBuffer` import is widened to iOS, 10-bit
colour that GLES can't sample, and a touch player UI written from scratch.

`AVPlayer` in a full-screen `AVPlayerViewController` instead gives, for free: the system
transport controls (Liquid Glass on iOS 26+), hardware decode of H.264/HEVC including HDR10,
HLG and Dolby Vision, Picture in Picture, AirPlay, Now Playing and lock-screen/remote commands,
audio-route and interruption handling, and the subtitle/audio menus. What AVFoundation can't
play (MKV, AVI, DTS, TrueHD, VC-1, PGS…) is Jellyfin's job: the iOS `DeviceProfile` makes the
server remux or transcode it to HLS. That is the design Swiftfin's native player and
jellyfin-web on Safari use. The trade-off is that playback needs a server that can transcode
for those formats, and the player looks like iOS rather than like Splice's desktop player.

### How it works

- **`PlaybackInfo`** (`api::playback`, shared with the desktop) with the iOS device profile in
  `api::device_profile` (`cfg(target_os = "ios")`):
  - direct play: MP4/M4V/MOV with H.264 (8-bit, level ≤ 5.2) or HEVC (`hvc1`/`dvh1`, ≤ 10-bit)
    and AAC/AC-3/E-AC-3/ALAC/FLAC/MP3, as `…/Videos/{id}/stream.mp4?static=true` (the extension
    helps AVFoundation);
  - everything else: HLS in fragmented MP4 (`h264,hevc` video so HEVC is copied rather than
    re-encoded, `aac,ac3,eac3` audio, up to 6 channels);
  - subtitles: text tracks as WebVTT renditions in the HLS playlist, `mov_text` embedded,
    bitmap ones burned in by the server.
- **The player** (`src/ios/player.rs`): `AVURLAsset` → `AVPlayerItem` (title and episode line as
  `externalMetadata`, the poster as artwork) → `AVPlayer` in an `AVPlayerViewController`,
  presented `UIModalPresentationFullScreen` over the key window's top controller. The audio
  session is `Playback`/`MoviePlayback` while it's up (sound with the silent switch on) and is
  deactivated with "notify others" afterwards. `Info.plist` adds `UIBackgroundModes: audio`
  (background audio, PiP) and `NSAllowsArbitraryLoadsForMedia` (AVPlayer goes through ATS, and
  Jellyfin servers are often plain HTTP on a LAN address or home hostname).
- **The session** (`src/playback_ios.rs`): the player appears at once (black, AVKit's spinner)
  while `PlaybackInfo` runs; when the item is ready it selects the server's
  `DefaultAudioStreamIndex`/`DefaultSubtitleStreamIndex` (the user's Jellyfin language
  preferences) among AVFoundation's media options, seeks to the resume point and plays. A
  main-queue tick every 0.5 s reads the player and sends the desktop's reports: Playing once at
  the resume point, Progress on pause/unpause, on seeks and every 10 s, Stopped with the
  position when the player closes (Done/X, swipe down, end of item, error), plus
  `DELETE /Videos/ActiveEncodings` for a transcode. At the end of an episode the next one in
  the series loads into the same controller.
- **Rune and threads.** Rune's iOS driver drains `Handle::update`s from its display link, which
  stops while Rune's view is out of the window: under a full-screen controller, and in the
  background. So the playback session lives in a main-thread thread-local driven by GCD
  (`player::every`, `player::on_main`), not in `State`. `State::playing` is only a marker (the
  shell skips Home refreshes under it); clearing it, the error notice and the refresh of resume
  points go through `Handle::update` and land when Rune's view is back. This is also what keeps
  reports flowing from the background (verified: pause and timeupdate reports arrived while the
  simulator had another app in front).

### Rune gaps

Things done in this repo that belong upstream in Rune:

1. **Presenting a `UIViewController`.** Rune has no public hook for it (its own pickers walk the
   responder chain privately: `platform/ios/files.rs::presenting_view_controller`). `host.rs`
   finds the key window's root/top controller through `UIApplication.connectedScenes` and
   presents from it. A `rune::ios::present(vc)` / `Tx::present_view_controller`, or a public
   `presenting_view_controller()`, would replace that.
2. **`Handle::update` while the view is off screen.** Its docs say updates run "even while no
   window shows", but on iOS they wait for the display link, which stops under a full-screen
   modal and in the background. Draining the queue on a main-queue wake when the display link is
   paused would let apps keep their state in `State`.
3. **A vertical `.scroll()` on a row never scrolls auto-height content.** `el()` is
   `base(FlexDirection::Row)` (`el.rs`), and `El::scroll` (`el/scroll.rs`) only sets
   `overflow-y: scroll`. A `col()` child is then on the row's cross axis and is stretched
   (`align-items: stretch`) to exactly the viewport's height, and its rows overflow that box.
   `RuntimeCore::scroll_overflow` (`runtime/motion/tracks/scrolling.rs`) measures content as the
   furthest bottom of the viewport's *direct* children's boxes (`scroll_children`), so the
   overflow is 0, `ScrollState::max` stays 0, and `scroll_in_chain` (`runtime/input/pointer/wheel.rs`)
   skips the viewport as having no room. A touch pan then has no viewport, so the finger turns
   into a plain drag (`Mode::Drag`), and wheels pass the viewport by too. There is no warning
   (the debug check only covers viewports that resolve to 0 pt tall). A browser scrolls the same tree, because CSS
   scrollable overflow includes descendants. A fixed-height child (`el().h(1000.0)`) and a
   `col().scroll()` viewport both work, which is why a simple headless test passes. Minimal repro
   against the pinned revision (a 150 pt upward touch drag, then a few frames):
   ```rust
   let content = || (0..10).fold(col().w_full(), |c, _| c.child(el().w_full().h(100.0)));
   el().key("row_vp").size(300.0, 300.0).scroll(ScrollSpec::default()).child(content())  // offset 0, max 0
   col().key("col_vp").size(300.0, 300.0).scroll(ScrollSpec::default()).child(content())  // scrolls, max 700
   ```
   This is what broke drag-to-scroll on every iOS page on the phone (touches reached Rune
   fine). Splice now builds every vertical viewport with `ui::vscroll`, a `col()`. The upstream
   fix is to lay out a vertical viewport's content at its natural height on the scroll axis
   whatever the viewport's direction, as `scroll_x` already does for width
   (`max-content; min-width: 100%`). For a row viewport, that means not stretching it, with a
   minimum of the viewport's height. Alternatively, `scroll_overflow` could measure the
   content's descendant extent. At the least, the debug warning should fire when a viewport's
   child is stretched to the viewport while its own children overflow it.

### Testing playback

`scripts/dev-jellyfin.py` now serves media: with ffmpeg on `PATH` it generates a five-minute test
clip (a seconds counter and a beep) and an HLS copy with a WebVTT subtitle rendition on first
start (under `~/Library/Caches/splice-dev-jellyfin`, or `--media DIR`). The MP4 items direct
play with HTTP ranges; Blade Runner 2049 and every Andor episode are "MKV", so the iOS profile
gets a `TranscodingUrl` to the HLS copy with English subtitles selected; The Zone of Interest's
stream 404s (the error path). Reports are logged and move resume points, so Continue Watching
follows along. Use `--bind 0.0.0.0` to reach it from a phone.

Debug builds take, besides `SPLICE_IOS_START=play:<id>`:

- `SPLICE_DEBUG=1` — log the profile decision, the stream URL, player state changes and reports;
- `SPLICE_IOS_SEEK=<secs>` — once playback starts, seek there (negative counts from the end, to
  reach the next episode);
- `SPLICE_IOS_CLOSE_AFTER=<secs>` — dismiss the player as its Done button would.

```sh
/usr/bin/python3 scripts/dev-jellyfin.py --port 18097 &
SIMCTL_CHILD_SPLICE_DEBUG=1 SIMCTL_CHILD_SPLICE_IOS_START=play:m2 \
  SIMCTL_CHILD_SPLICE_IOS_CLOSE_AFTER=20 xcrun simctl launch --console-pty booted app.splice.ios
```

Verified on the iOS 27 simulator: direct play with resume, HLS with selected WebVTT subtitles,
Progress every 10 s and on seeks, Stopped and the transcode stop on close, the detail page and
Continue Watching refreshed afterwards, next-episode autoplay, the error notice, and reports
from the background. The simulator can't show Picture in Picture
(`isPictureInPictureSupported` is false there) and has no touch input here, so the Done button
was exercised through `SPLICE_IOS_CLOSE_AFTER`, which dismisses the controller the same way.

### Check on a real iPhone

- Sound with the silent switch on; other apps' audio resumes after closing the player.
- Picture in Picture: the PiP button, swiping home while playing (auto-PiP), reports while in
  PiP, the "back to app" button restoring the player, closing PiP stopping the session.
- Rotation to landscape in the player, and back to a portrait detail page.
- Lock screen / Control Center Now Playing: title, episode line, artwork, scrubbing.
- AirPlay to an Apple TV.
- A real Jellyfin 10.11 server: an MP4/H.264 file (direct play), an MKV/HEVC file (remux, HEVC
  kept), an MKV with DTS/TrueHD (audio transcode), PGS subtitles (burn-in), SRT/ASS subtitles
  (WebVTT rendition) and a user with a preferred subtitle language; Dashboard → Activity should
  show the right play method, and Continue Watching the right position.
- Plain-HTTP servers by hostname (ATS media exception) and by LAN IP (local-network prompt).
- A phone call or Siri during playback (interruption), headphones unplugged (route change).

## Next steps

1. **Video, next round**: on-device checks (below), a quality menu (the shared
   `StreamOpts::max_bitrate`/`max_height` are already wired into the iOS profile), an Up Next
   prompt, Now Playing artwork checks, and the two Rune hooks listed under
   [Rune gaps](#rune-gaps).
2. **Downloads** if desired: foreground-only first (`Range` resume on foreground), then
   `URLSession` background tasks and ATS/privacy work.
3. **Credentials**: migrate profile tokens to Keychain with a stable team identity; keep only
   non-secret profile metadata in JSON.
4. **Storage**: move images to Caches, exclude downloads from backup, handle memory warnings.
5. **Polish**: pull-to-refresh, iPad split view/sidebar, native share sheet, VoiceOver pass,
   Dynamic Type audit, haptics on long-press, a real empty/loading skeleton for every page. Tab
   bar shrink-on-scroll needs Rune to expose a scroll-offset signal the host can drive (a
   standalone `UITabBar` has no public compact-state API).
6. **Packaging**: TestFlight, a demo server/credentials for review, privacy
   manifest audit, licence/acknowledgements, and a CI job that builds the simulator `.app`.
