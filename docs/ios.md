# Splice (iOS)

A native iOS shell for Splice: the same Jellyfin data layer as Desktop and Web, with a phone UI
built for touch. Scope matches the [Web MVP](web-mvp.md): server setup, sign-in/out, profiles,
home rows, library browsing, detail pages and search. **No video playback and no downloads** in
this pass.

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
  Show More/Less, season chips and episode rows for series, Cast & Crew, More Like This. Radio
  and review buttons that would play video show the shared "not available on iOS" notice.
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
| Video | Not implemented. `playback_web.rs` is compiled for iOS, so Play/Resume and episode taps show "Video playback isn't available on iOS yet". A real port needs the EAGL/GLES → `NativeSurface` work described in [ios-port.md](ios-port.md). |
| Downloads | Not implemented. No download module or UI is compiled for iOS: `DOWNLOADS` is false there and `downloads`/`downloads_view` are macOS-only. There is no Downloads tab. |
| Keychain | Profile tokens still live in `profiles.json` in Application Support (0600 on desktop). Move them to `rune::credentials` / Keychain before shipping. |
| Cache location | Images still cache under Application Support, not `NSCachesDirectory`; iOS may back them up. Move before release. |
| Lifecycle | `on_focus` refreshes Home; there is no background refresh, state restoration or memory-warning cache trim beyond Rune's own. |
| iPad | The layout is phone-first. It works on iPad (wider grids), but there is no sidebar/split view. |
| Pull to refresh | A Refresh button in the Movies/Shows header stands in for it. |
| Deep links / Handoff | Not wired. |
| Packaging | A simulator `.app` is produced; device signing, TestFlight, App Store review, privacy manifest audit and a demo Jellyfin server are still to do. |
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
the bundle, installs it and launches `dev.splice.ios`. It defaults to the simulator; pass
`--release`, `--target device`, `--sign`, `--ipa` etc. through to the Rune bundler.

Useful environment variables:

- `SPLICE_IOS_TOOLCHAIN` (default `1.99.1`) — rustup toolchain to use. The script prepends that
  toolchain's `bin` because a Homebrew `cargo` can otherwise win over rustup's shims.
- `SPLICE_IOS_BUNDLE_ID` (default `dev.splice.ios`) — used only when the custom Info.plist is not
  pinning it; `ios/Info.plist` currently fixes `dev.splice.ios`.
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
SIMCTL_CHILD_SPLICE_IOS_START=detail-show xcrun simctl launch booted dev.splice.ios
```

Values: `movies`, `shows`, `search`, `profile`, `account`, `servers`, `add-server`, `notice`,
`who`, `actions`, `detail-movie`, `detail-show`. It is compiled under
`#[cfg(debug_assertions)]` only, and is a screenshot/manual-test aid, not product behaviour.
Release builds ignore it.

Screenshots from this pass live in `docs/`:

- `ios-setup.png` — first run
- `ios-home.png`, `ios-movies.png`, `ios-shows.png`
- `ios-detail-show.png` — series detail with seasons and episodes
- `ios-actions.png` — long-press/••• action sheet
- `ios-search.png`, `ios-profile.png`, `ios-account.png`, `ios-servers.png`
- `ios-notice.png` — the no-video notice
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
  - `account.rs` — "Who's watching?", the Profile tab, Servers.
  - `sheet.rs` — item actions, account, server picker and server forms.
- `src/lib.rs`:
  - `APP_NAME = "Splice (iOS)"`, `#[cfg(target_os = "ios")] pub ios: ios::Ui` on `State`.
  - `run_app()` calls `ios::run()` on iOS and leaves the desktop spec compiled only off iOS.
  - `playback` and `downloads` switch to their web stubs on iOS; `mpv`, `player_api`,
    `player_icons` and `player_view` are compiled out.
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

## Next steps

1. **Video** (separate project): EAGL/GLES libmpv render into a `CVPixelBuffer`/`NativeSurface`
   (or AVPlayer for compatible media), then a compact player UI. See
   [ios-port.md](ios-port.md) §3 for the options and the zero-copy gap in Rune.
2. **Downloads** if desired: foreground-only first (`Range` resume on foreground), then
   `URLSession` background tasks and ATS/privacy work.
3. **Credentials**: migrate profile tokens to Keychain with a stable team identity; keep only
   non-secret profile metadata in JSON.
4. **Storage**: move images to Caches, exclude downloads from backup, handle memory warnings.
5. **Polish**: pull-to-refresh, iPad split view/sidebar, native share sheet, VoiceOver pass,
   Dynamic Type audit, haptics on long-press, a real empty/loading skeleton for every page. Tab
   bar shrink-on-scroll needs Rune to expose a scroll-offset signal the host can drive (a
   standalone `UITabBar` has no public compact-state API).
6. **Packaging**: device signing, TestFlight, a demo server/credentials for review, privacy
   manifest audit, licence/acknowledgements, and a CI job that builds the simulator `.app`.
