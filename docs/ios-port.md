# Bringing Splice (Mobile) to iOS

*Investigation, 2026-12-13. Rune is pinned at `d81a070` (2026-12-14 +10:00), 42 commits behind `dev` HEAD `64fbbd4`. No app code was changed; this is a report only.*

> **Update, same day:** an initial browse-only native port now exists on `agent/ios`: bottom
> tabs, Home/Movies/Shows/Search, detail pages, profiles and servers, with no video or downloads.
> See [ios.md](ios.md) for the build/run instructions and the done/not-done list. This document
> remains the investigation behind it, especially §3 (libmpv, rendering, packaging).
>
> **Update, video:** iOS playback went the AVKit route (§3.2's option C without the mpv half):
> `AVPlayerViewController` fed by `PlaybackInfo` with an AVFoundation device profile, the server
> remuxing/transcoding to HLS whatever AVFoundation can't play. No libmpv, GLES or `NativeSurface`
> on iOS. The reasoning, what was verified and what's left are in
> [ios.md → Video playback](ios.md#video-playback). The libmpv analysis below still applies if a
> Splice-drawn player with mpv's format coverage is wanted later.

## Verdict

Rune already has a first-class iOS backend **at the pinned rev**. The port is not blocked by the UI framework: the UIKit shell, SwiftUI/UIKit embedding, text input, accessibility, safe areas, keyboard insets, lifecycle, context menus and Keychain are all there. The real work is:

1. **libmpv on iOS** and the render path into Rune's `NativeSurface`. The app's current path (CGL/OpenGL 3.2 → IOSurface `CVPixelBuffer` → `NativeSurface::push`) is macOS-only; Rune's CVPixelBuffer import is gated `target_os = "macos"` even though the code is Apple-generic.
2. **UI and lifecycle adaptation** to a 393–430 pt touch screen with safe areas, a software keyboard and no window chrome.
3. **Packaging and App Store review** (Xcode, static MPVKit, signing, TestFlight, LGPL compliance, a demo server).

**Rough size:** 10–14 engineer-weeks for a shipping v1; 4–6 weeks for a TestFlight build without background downloads; **one day** for the spike in §5 that de-risks the video path.

---

## 1. Rune's iOS support

### What exists at the pin

| Area | Evidence |
|---|---|
| UIKit shell: `RuneView` (`UIView` subclass, `+layerClass` → `CAMetalLayer`), `CADisplayLink` pacing (120 Hz ProMotion), touch, safe areas, keyboard, lifecycle, memory warnings | [`IOS.md`](https://github.com/anomalyco/rune/blob/d81a070ccbb97d4352779c2a7dce3fdb587ee5d2/IOS.md), `crates/rune/src/platform/ios/view.rs`, `.../ios/view/uiview/display.rs` |
| Standalone launch (`rune::run` / `App::run` → `UIApplicationMain`) and embedding (`rune::ios::view` / `view_app`) | `crates/rune/src/platform/ios/view.rs:385`, `:390`; `platform/ios/host.rs` |
| Swift package `ios/RuneView` (iOS 15+): `RuneHostView` (SwiftUI), `RuneViewController` (UIKit), `RuneViewHandle`, keyboard inset forwarding, scenePhase pause/resume | `ios/RuneView/Package.swift`, `Sources/RuneView/*.swift` |
| Packaging: `scripts/ios-app` (`.app`, `.ipa`, signing, icon, Info.plist), `scripts/ios-lib` (`staticlib` → `RuneView.xcframework`), `scripts/ios-testflight` is **not** in Rune but exists in Pronto | [`scripts/ios-app`](https://github.com/anomalyco/rune/blob/d81a070ccbb97d4352779c2a7dce3fdb587ee5d2/scripts/ios-app), [`scripts/ios-lib`](https://github.com/anomalyco/rune/blob/d81a070ccbb97d4352779c2a7dce3fdb587ee5d2/scripts/ios-lib) |
| CI: device check (`aarch64-apple-ios`), Swift tests, simulator XCFramework, `.app`/`.ipa` | [`.github/workflows/ios.yml`](https://github.com/anomalyco/rune/blob/d81a070ccbb97d4352779c2a7dce3fdb587ee5d2/.github/workflows/ios.yml) |
| Example app | [`examples/ios-hello`](https://github.com/anomalyco/rune/tree/d81a070ccbb97d4352779c2a7dce3fdb587ee5d2/examples/ios-hello) |
| Text input: `UITextInput`, `UIKeyInput`, autocorrect, dictation, selection handles, edit menu, shake undo | `platform/ios/text/`, `field_touch.rs`, `edit_menu.rs` |
| VoiceOver (AccessKit → `UIAccessibilityElement`), Dynamic Type, dark mode, tint, reduce motion, bold text, smart invert | `platform/ios/accessibility.rs`, `tint.rs`, `lifecycle.rs` |
| Clipboard, drag/drop, haptics, document pickers, share sheet/drag-out, URL schemes/universal links | `IOS.md`; `native_view/ios`, `native_menu/ios`, `transfer/clipboard/ios.rs` |
| System chrome: orientation mask, status bar, home indicator, deferred edge gestures | `platform/ios/chrome.rs`; `window/system_chrome.rs:271` |
| Keychain credential store (`rune::credentials::Credentials::system()`) | `crates/rune/src/credentials.rs:1`, `:170` (Apple backend in `credentials/apple.rs`) |
| Context menu / `UIMenu` (`UIContextMenuInteraction`, `UIMenu`, `UIEditMenuInteraction`) | `platform/ios/context_menu.rs`, `edit_menu.rs`, `native_menu/ios/uikit.rs` |

### Which of this app's APIs exist on iOS

| API used by Splice (Desktop) | iOS at the pin | Notes |
|---|---|---|
| `NativeSurface` + `El::native_surface` | **Yes** | `rune-media`'s GPU pipeline compiles for iOS; `push_bytes(ByteFrame)` is the portable source |
| `NativeSurface::push(macos::PixelBuffer)` | **No** | `native_surface/mod.rs:42` gates `pub mod macos` to macOS; `:400` gates `push`; `types.rs:7,259` gate `Source::PixelBuffer`. `rune-media/Cargo.toml:32` says the feature is "macOS **and iOS** … zero-copy CVPixelBuffer import", but the code is not compiled for iOS. This is the one real Rune gap for this app. |
| `Cx::chrome_insets` | Compiles, **always zero** | No iOS code calls `set_chrome_insets`; `chrome_insets` defaults to zero (`runtime/input/titlebar/chrome.rs:17`). Use `Cx::safe_area()` instead. |
| `Cx::safe_area` | **Yes** | `UIView.safeAreaInsetsDidChange` → `Event::SafeAreaChanged` → `Runtime::set_safe_area` (`platform/ios/view/uiview/display.rs:324`; `platform/ios/machine.rs:362`; API at `runtime/input/api/surfaces.rs:109`). |
| `Cx::keyboard_inset` | **Yes** | Keyboard notifications → `set_keyboard_inset` (`platform/ios/driver.rs:213,378`; API at `surfaces.rs:128`). |
| `El::window_drag` / `.window_drag()` | Compiles, **inert** | The iOS shell has no window to drag. No compile or layout impact. |
| `Tx::set_full_screen` / `toggle_full_screen` | **No-op** | iOS doesn't handle `FullScreenRequest`; `set_full_screen` docs list macOS/Windows/Linux/web only (`el/tx/window.rs:143`). Use `SystemChrome`. |
| `PopupMenu` / native menus | **Yes**, but not needed | OS-drawn menus map to `UIMenu`; the app uses its own in-app popovers (`card_menu.rs:5`, `menu.rs`), which work on touch. |
| `Image` / `ImageCache` decoders | **Yes** | Pure-Rust PNG/JPEG/GIF/WebP/SVG; `rune-image` is checked on iOS in CI. AVIF is opt-in and not enabled. |
| `rune::credentials` | **Yes** | Keychain; move per-profile tokens here. |
| `App::on_focus` / on_visibility / on_rest / on_memory_warning / on_back_gesture | **Yes** | `IOS.md`; `app/hooks.rs:230` for back gesture. |
| `El::native_view` (host a `UIView`) | **Yes** | `native_view/ios/`; relevant only to the alternative render path in §3.2. |

### Pin freshness

The pin is 42 commits behind `dev`. Two post-pin commits already matter:

- `8de8c1c31 fix(ios): use strict GCD wake timer and draw immediately on rested wakes`
- `b9ee418c2 fix(render): request 16-bit norm feature for P010 media on wgpu` (relevant only if importing P010 CVPixelBuffers)

**Bump Rune before porting**; the iOS backend is changing daily.

---

## 2. Who ships Rune on iOS

**Verified**

- **Rune itself**: `examples/ios-hello`, the `ios/RuneView` Swift package, and CI that builds the simulator `.app` and `.ipa` on every core-crate PR. This proves the shell and packaging, not a production app.
- **Pronto / Zo Feed** (`eabnelson/pronto`, public): *"One Rust + Rune UI (`crates/feed-ui`) drives macOS, iOS/iPadOS, and the WebGPU canvas."* It ships on **TestFlight** ([join link](https://testflight.apple.com/join/MqxUvxr3)), has a working `scripts/ios-testflight` + `ios-testflight-publish.ts`, and its iOS app is a Rune `bin` launched with `App::run()` (`crates/feed-ui/src/lib.rs:3190,3276`). Its iOS video is **AVPlayer**, not libmpv: it copies `CVPixelBuffer` NV12 planes into `NativeSurface::push_bytes` (`apps/ios/src/video.rs:279,681`) and configures `AVAudioSessionCategoryPlayback` (`:252`).

**Not verified / negative**

- **Hex** (anomaly) has an iPhone app (`ios/`, TestFlight/App Store), but its iPhone UI is Swift (`ios/project.yml`, `ios/HEXMobile`), with no Rust/Rune in the iOS targets. Hex's Rune app is the macOS one. “Hex ships Rune on iOS” is **false**.
- **opencode desktop** uses Rune (`packages/desktop`), macOS/Windows/Linux only.
- **No public App Store app built with Rune** was found. The only public third-party iOS Rune app is Pronto, TestFlight-only.
- No public example of **libmpv → Rune `NativeSurface` on iOS**; Pronto uses AVPlayer. This is the unproven part.

---

## 3. The port's hard parts

### 3.1 libmpv on iOS

**Builds that exist**

| Source | What it gives you | Caveats |
|---|---|---|
| [MPVKit](https://github.com/NuvioMedia/MPVKit) (mpv 0.41, FFmpeg 8.1.1) | XCFrameworks for iOS/iPadOS/tvOS/visionOS/macOS; SwiftPM products; `MPVKit` (LGPL) and `MPVKit-GPL` | README: Metal is only a patch (#7857), “not officially supported”; the fork says it is “only suitable for learning libmpv and will not be maintained too frequently”. LGPL variant is labeled **LGPL v3.0**. |
| [media-kit/libmpv-darwin-build](https://github.com/media-kit/libmpv-darwin-build) | iOS arm64 + simulator, `video-default` flavor includes libass; LGPL 2.1 (`-Dgpl=false`), “compatible with commercial use” | Build via Nix; static XCFrameworks consumed with `-framework Mpv` (see `media_kit_video/ios/...podspec`). |
| [karelrooted/libmpv](https://github.com/karelrooted/libmpv) | Build scripts for macOS/iOS/iPadOS/tvOS | Build-it-yourself. |
| [edde746/mpv-build](https://github.com/edde746/mpv-build) | Per-commit, content-addressed XCFrameworks for Apple platforms | Newer/less proven. |

**Rendering API.** libmpv's `render_gl.h` explicitly supports iOS via **EAGL** (“iOS: EAGL is required”). Two working references:

- MPVKit `Demo-iOS`: `EAGLContext(api: .openGLES2)`, `hwdec=videotoolbox` (device) / `no` (simulator), `vo=libmpv`, `MPV_RENDER_API_TYPE_OPENGL` (`Demo/Demo-iOS/.../OpenGL/MPVViewController.swift`).
- media-kit `TextureHW.swift`: EAGL + `CVOpenGLESTextureCacheCreateTextureFromImage` into a **BGRA CVPixelBuffer**, triple-buffered, `mpv_render_context_render` into an FBO (`media_kit_video/ios/.../plugin/TextureHW.swift:130-190`, `gles/TextureGLESContext.swift`, `gles/OpenGLESHelpers.swift:27-66`). This is almost exactly the app's macOS render thread, with EAGL instead of CGL.

**Hardware decode.** `hwdec=videotoolbox` works on device (MPVKit demo). On iOS GLES there is **no 16-bit UNORM texture**, so P010/10-bit frames cannot be sampled correctly; `videotoolbox-copy` produces correct color but is slow for HEVC/HDR ([mpv #7846](https://github.com/mpv-player/mpv/issues/7846), comments 9–19). The app already targets an 8-bit SDR surface and tone-maps HDR, but **10-bit SDR content is the risk**. Mitigation: force Jellyfin transcode for 10-bit/HDR, or use mpv's MoltenVK/Metal path (§3.2 option B).

**Audio.** libmpv uses `ao_audiounit` on iOS. The app must configure `AVAudioSession` (`Playback`, activate/deactivate, interruption/route notifications); media-kit patches mpv to set `AVAudioSessionCategoryPlayback` itself, so verify stock behavior in the spike. Background audio needs `UIBackgroundModes: audio`; the video renderer must not run in the background (MPVKit's demo sets `vid=no` on background and `vid=auto` on foreground).

**Now Playing / remote commands.** There is no Rune or mpv API for this. Implement a small Swift (or `objc2`) shim: `MPNowPlayingInfoCenter` (title, duration, position, artwork) and `MPRemoteCommandCenter` (play/pause/seek/next/prev). Feed it from the existing mpv event thread (`src/mpv/mod.rs`, `Event::Changed`).

**Licensing.** The current macOS app links Homebrew mpv, which is GPL (x264 etc.). For iOS use an **LGPL** build: mpv `-Dgpl=false`, FFmpeg without `--enable-gpl`/`--enable-nonfree`. Static linking triggers LGPL §6(b): publish the exact source, configure flags, and **relinkable object files** every release (Playhead's [LICENSING.md](https://corvusdevs.github.io/Playhead/LICENSING.md) is a good template). Prefer an LGPL-2.1 stack (media-kit) over MPVKit's LGPLv3 label; LGPLv3's installation-information clause is awkward under App Store DRM. A GPL build would make the whole app GPL and conflict with App Store terms. In-app acknowledgements must list mpv, FFmpeg, libass, freetype, harfbuzz, etc.

### 3.2 The rendering path

**Today (macOS)** — `src/mpv/mod.rs`:

```
mpv GL render API ──FBO──▶ IOSurface-backed CVPixelBuffer ──push(PixelBuffer)──▶ Rune Metal pass
```

- CGL 3.2 context: `CGLChoosePixelFormat` / `CGLCreateContext` (`:314`)
- `CGLTexImageIOSurface2D` attaches the IOSurface to a rectangle texture (`:384`)
- `mpv_render_context_render` (`:396`), `glFinish`, then `rune::native_surface::macos::PixelBuffer::from_raw` + `surface.push` (`:405`)
- CGL/OpenGL FFI: `src/mpv/ffi.rs:99-123`; Homebrew link in `build.rs`.

**iOS** — Rune's `NativeSurface` is drawn in Rune's Metal pass and accepts portable `ByteFrame`s (BGRA/NV12/P010). It does **not** expose a `CAMetalLayer` for external renderers. Three options:

| Option | How | Pros | Cons |
|---|---|---|---|
| **A. GLES → CVPixelBuffer → `NativeSurface`** (recommended) | EAGLContext + `CVOpenGLESTextureCache` + FBO, as media-kit does; hand the BGRA buffer to Rune | Closest to today's code; controls/popovers stay in Rune; no native view z-order issues | Needs Rune's `PixelBuffer` gate widened for zero-copy; otherwise per-frame CPU copy. 10-bit/HDR limited on GLES. OpenGL ES deprecated. |
| **B. mpv → MoltenVK `CAMetalLayer` hosted as a Rune native view** | `vo=gpu-next`, `gpu-api=vulkan`, `gpu-context=moltenvk`, `wid` = `CAMetalLayer` (MPVKit Metal demo), hosted via `El::native_view`/`UIView` | Best 10-bit/HDR/4K quality; no copy | iOS only supports native views **above** Rune's canvas (`NativeView::under_supported()` is false on iOS), so Rune-drawn controls/popovers would be *behind* the video; the native view's `UIView` sits in Rune's hierarchy and clipping/queue animation is the hard part. Two renderers. MoltenVK/HDR has its own bugs. |
| **C. AVPlayer/VideoToolbox for compatible media, mpv for the rest** | `AVPlayerItemVideoOutput` → CVPixelBuffer (as Pronto does) | Apple-quality HDR, low power, no GPL for the common path | Splits the playback stack; no MKV/PGS; loses mpv's track/subtitle behavior. |

**Zero-copy gap (option A).** `crates/rune-media/src/native_surface/mod.rs:42` (`pub mod macos`), `:400` (`push`), `types.rs:7,259` (`Source::PixelBuffer`), plus importer/external-texture/frame gates in `pipeline/`. The code uses `objc2-core-video`/`objc2-metal` APIs available on iOS; `rune-media/Cargo.toml:32` says the feature is for macOS **and** iOS, and `:72` already has an iOS dependency block (voice audio today); the CoreVideo/Metal deps at `:79` are macOS-only and would need to widen too. Widening `macos` → `any(macos, ios)` is mechanical (~10 sites across `mod.rs`, `types.rs`, `importer.rs`, `frame.rs`, `imported.rs`, `external_texture.rs`, plus Cargo deps) but touches core media code; best as an upstream PR or a temporary fork/pin. Without it, `push_bytes(ByteFrame)` owns `Vec<u8>` (`types.rs:172`), so every frame is copied: 1080p60 BGRA is ~0.5 GB/s; 4K is not viable. Cap render size to the display, not 3840 (the current code caps at 4K width, `src/mpv/mod.rs:364`).

**Recommendation:** spike option A with `push_bytes` first, and simultaneously prepare the cfg-widening PR. If 10-bit quality is unacceptable after `videotoolbox-copy`, prototype option B behind a `cfg(target_os = "ios")` player view.

### 3.3 Build, packaging, signing, TestFlight

**Two shapes**

1. **Binary + `scripts/ios-app`** (fast; what `ios-hello` and Pronto do): keep `fn main()` → `rune::run`, build `--target aarch64-apple-ios-sim/ios`, bundle, sign, install. Good for the one-day spike and TestFlight.
2. **Static library + Xcode app** (recommended for shipping): add `[lib] crate-type = ["staticlib", "rlib"]` and a `src/lib.rs` exposing:
   ```rust
   #[unsafe(no_mangle)]
   pub extern "C" fn splice_create_view() -> *mut std::ffi::c_void {
       rune::ios::view_app(app())
   }
   ```
   Build `RuneView.xcframework` with `scripts/ios-lib`, add `ios/RuneView` (Swift package) and MPVKit/media-kit XCFrameworks to an Xcode project, host with `RuneHostView`/`RuneViewController`. Needed for extensions, capabilities, TestFlight tooling, and a clean Info.plist.

**Rust targets**

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
# + x86_64-apple-ios-sim only for Intel Macs / --universal-sim
```

**Linking.** MPVKit/media-kit are **static** XCFrameworks. Link them in Xcode (`-framework Mpv`, `-framework Avcodec`, …), not against Homebrew. Gate `build.rs` to macOS; keep `#[link(name = "mpv")]` for the final Xcode link, or remove it and add all `-l` flags in Xcode. Expect `libc++`, `VideoToolbox`, `AudioToolbox`, `CoreMedia`, `CoreVideo`, `Metal`, `OpenGLES`, `QuartzCore`, `Security` frameworks.

**App changes needed**

- Split `main.rs` into a `lib.rs` (`mod`s + `fn app() -> App<State>`) plus thin macOS `main.rs` and the iOS factory. `State::new`, `on_ready`, `on_focus`, `poll`, scenes stay shared.
- `#[cfg(target_os = "ios")]` around CGL/OpenGL code; a new `mpv/ios.rs` render thread.
- Gate `downloads::reveal_in_finder`'s `Command::new("open")` (`src/downloads.rs:149-153`) and any other desktop-only bits.
- Drop `App::titlebar`/`chrome_insets` assumptions on iOS; add safe-area padding.
- Tests: `cargo test` host-side (`Runtime::new`) still works; simulator smoke via `xcrun simctl`; no device `cargo test`.

**Info.plist / entitlements**

| Key | Why |
|---|---|
| `UIApplicationSceneManifest` (Rune's scene delegate), `CADisableMinimumFrameDurationOnPhone`, `UILaunchScreen`, orientations | Rune's `scripts/ios-app` generates these; keep them if using `--info-plist`. |
| `NSLocalNetworkUsageDescription` | Jellyfin servers on the LAN (iOS 14+ local-network privacy). No multicast entitlement needed because the app asks for a URL; add it only if you add discovery. |
| ATS exceptions (`NSAllowsArbitraryLoads` or scoped) | Only if you use `URLSession` (background downloads) against `http://` servers. `ureq`/mpv use raw sockets and are **not** subject to ATS. |
| `UIBackgroundModes: audio` | Background audio playback and remote controls. Do not render video in the background. |
| `ITSAppUsesNonExemptEncryption = NO` | Standard HTTPS only. |
| `UIFileSharingEnabled` / `LSSupportsOpeningDocumentsInPlace` | Optional: only if downloads should appear in Files (store them in Documents). |
| `PrivacyInfo.xcprivacy` | Rune's `scripts/ios-app` emits a default; audit for `stat`/file-timestamp and `UserDefaults` reasons used by the app. |
| Bundle ID, team, provisioning profile, entitlements | Stable team ID also makes Keychain practical. |

**TestFlight.** Use `xcodebuild archive` + `-exportArchive`, then `xcrun altool --validate-app/--upload-app` (or Transporter). Pronto's `scripts/ios-testflight` and `ios-testflight-publish.ts` are a working template, including build-number lookup and external-tester group. External TestFlight builds need App Review; internal testing does not.

**Deployment target:** iOS 15 (Rune's minimum; `IPHONEOS_DEPLOYMENT_TARGET=15.0` in Rune CI). Xcode + iOS SDK required; the current investigation host has only Command Line Tools, no iOS SDK.

### 3.4 Storage, Keychain, background downloads

**Paths.** `api::support_dir()` is `$HOME/Library/Application Support/Splice` (`src/api.rs:680`). On iOS `HOME` is the app container, so this happens to work, but use `NSApplicationSupportDirectory`/`NSFileManager` and create the directory. Two changes matter:

- The image cache is up to **400 MB** under Application Support (`src/cache.rs:13-15`); move it to `NSCachesDirectory` so iOS can purge it and iCloud does not back it up.
- `downloads/` (`src/downloads.rs:146`) holds full media files; set `NSURLIsExcludedFromBackupKey` on it. If users should see files, put them in Documents and enable file sharing.

**Keychain.** Tokens live in plaintext `profiles.json` (`src/profiles.rs:1-8,29`); the code explains it avoided the Keychain because ad-hoc macOS signing changes identity every build. On iOS with a stable team signature that reason disappears. Use `rune::credentials::Credentials::system()` (Keychain, `crates/rune/src/credentials.rs:1,170`) keyed by server+user; keep the non-secret profile metadata in JSON and migrate existing tokens on first launch.

**Downloads.** `src/downloads.rs` uses blocking `ureq` threads, `.part` files and HTTP `Range` (`:562-620`), two at a time, keyed by server+user (`:155`). iOS suspends threads when backgrounded. Options:

- **v1:** pause on `on_visibility(false)/on_rest`, resume with Range on foreground; keep the Downloads tab but call it foreground-only. Low effort, no new APIs.
- **v1.1:** `URLSessionConfiguration.background` download tasks + delegate, `handleEventsForBackgroundURLSession`, auth headers, same `.part`/index layout. This needs an ATS exception for `http://` servers and more testing.

Also replace “Reveal in Finder” with a share sheet/Files action (`src/downloads.rs:149`), and free the image cache on `on_memory_warning` (iOS jetsam).

### 3.5 Lifecycle, safe areas, gestures, keyboard

**Safe areas.** Rune reports them via `cx.safe_area()` (top/right/bottom/left). The app only reads `cx.chrome_insets().leading` (`src/view.rs:168`) and passes `lead` to the titlebar (`:362`) and the player top bar (`src/player_view.rs:108`). On iOS `chrome_insets` is zero, so the 52 pt titlebar (`BAR_H`) will sit under the Dynamic Island/notch. Add top/left/right padding from `safe_area`; use `bottom.max(cx.keyboard_inset())` for keyboards.

**Keyboard.** The setup/login screens and the search fields never read `keyboard_inset`; the card is centered in a full-height column, so the software keyboard can cover the URL/password fields. Make the setup screen scrollable and pad by the inset; `text_input` itself is fully native (`UITextInput`), including autocorrect/dictation/secure entry.

**Full screen.** `Tx::set_full_screen` is a no-op on iOS (`src/playback.rs:606`). The app's `full_screen` flag currently only changes the icon/label. Map it to `Tx::set_system_chrome(SystemChrome { status_bar_hidden: true, home_indicator_auto_hidden: true, deferred_system_gesture_edges: ScreenEdges::BOTTOM, orientations: Orientations::LANDSCAPE… })` (`window/system_chrome.rs:271`; iOS mapping `platform/ios/chrome.rs`). On iPhone the player is already full-window; “full screen” should mean hide chrome + rotate, not resize a window.

**Gestures / titlebar.** `window_drag` is inert on iOS, so the titlebar drag band is harmless. There is no traffic-light inset; the nav must be redesigned for touch: either a real iOS nav bar + bottom tab bar, or keep the top tabs but respect the safe area. Add `App::on_back_gesture` (`app/hooks.rs:230`) to close a detail page or leave the player; today only buttons and Esc do this.

**Context menus are already touch-ready.** A long press becomes a secondary press automatically: `TouchEffect::CommitHold` calls `secondary_down_touch` (`runtime/input/touch.rs:398`, `runtime/input/secondary.rs:292`), and the target search accepts elements with `on_secondary_press`. So the card/episode menus at `src/view.rs:762,1190` work by long-press without code changes. The popover is anchored at the press point.

**Layout.** The desktop assumptions need work: `AppSpec` 1100×760 and `min_size` 520×400 (`src/main.rs:1497,1638`), 150 pt posters + 24 pt padding, a right-side queue panel, and a player bottom bar with ~12 controls (prev/skip-back/play/skip-forward/next/favorite/CC/mute/volume/queue/settings/full). On a 393 pt iPhone the player bar overflows and the queue panel covers the screen; plan a compact player layout and a queue sheet.

**Hit targets.** Player round buttons are 40 pt (`src/player_view.rs:71`); iOS HIG is 44 pt. The titlebar buttons are smaller. Add padding or enlarge on touch.

**Lifecycle.** Rune calls `on_focus`, `on_visibility`, `on_rest`, `on_memory_warning` on iOS (`IOS.md`). The app only refreshes Home in `.on_focus` (`src/main.rs:1657`). Add:

- persist/report playback position on background (the app already reports periodically; force one on `on_rest`);
- pause the render thread / set `vid=no` on background if not doing background audio; restore on foreground (MPVKit demo's pattern);
- handle `AVAudioSession` interruptions (pause, optionally resume);
- trim image/decoder caches on memory warning;
- expect the player to be lost after jetsam; resume from the server position.

**Hardware keyboard/trackpad.** UIKit presses and pointer hover already work; the app's `on_key` shortcuts (space/arrows/F/Esc) work with an iPad keyboard. The iPhone needs every action reachable by touch (the player already has buttons; the card menu has long-press).

### 3.6 App Store risk

- **Category precedent:** Swiftfin, the official Jellyfin app, Infuse and Streamyfin are on the App Store. The official Jellyfin iOS **1.7.0 added downloads** ([Jellyfin blog](https://jellyfin.org/posts/ios-v1.7.0/)), so a downloads tab is not inherently disqualifying.
- **Guideline 5.2.3** prohibits saving/downloading media from third-party sources without authorization. Splice downloads from the user's own Jellyfin server at the user's request. Put that in onboarding and App Review notes; do not bundle media; give reviewers a demo server/account.
- **GPL/LGPL:** avoid a GPL mpv build; use LGPL with §6(b) relinking materials (source, flags, object files) and acknowledgements. Apple's review does not usually inspect licenses, but the App Store's DRM/terms are widely held to conflict with GPL; LGPL is the practical route used by other players. MPVKit's LGPLv3 label vs media-kit's LGPL2.1 matters.
- **2.5.2 public APIs:** OpenGL ES is public but deprecated; it still works, and media-kit/VLC rely on it, but it is a future risk. Option B (MoltenVK/Metal) is the escape hatch.
- **Background audio:** declare `UIBackgroundModes: audio` only for real audio playback; pause video rendering in the background.
- **Privacy:** local-network usage description, privacy manifest, no analytics/tracking, export-compliance answer.
- **Reviewability:** a self-hosted client with no server is hard to review; provide a demo Jellyfin instance and credentials in the review notes, and make the first-run screen explain “connect to your Jellyfin server”.
- **Size:** an LGPL mpv + FFmpeg + libass bundle (plus MoltenVK for option B) is large (~60–100 MB before thinning); acceptable, but budget for it.

---

## 4. Effort estimate

S ≈ 1–3 days, M ≈ 1–2 weeks, L ≈ 3–5 weeks (one experienced Rust/iOS engineer).

| Area | Size | Estimate | Notes |
|---|---|---|---|
| Rune iOS host, entrypoint, safe-area/keyboard plumbing | S | 2–3 d | Backend exists; mostly `lib.rs` split + factory + padding |
| Build/packaging/signing/TestFlight | M | 4–7 d | Xcode project, staticlib, MPVKit, provisioning, CI script |
| libmpv iOS build/link + licence packaging | M | 4–8 d | media-kit build, static frameworks, notices/object files |
| Render thread: EAGL/GLES → CVPixelBuffer | L | 2–4 wk | Port of `mpv/mod.rs`; hwdec/copy-back; performance; device testing |
| Rune `NativeSurface` iOS zero-copy gate | S–M | 2–5 d + review | ~10 sites across ~6 files; upstream PR preferred; otherwise `push_bytes` fallback |
| UI adaptation (nav/tab bar, player, queue, setup keyboard, hit targets, back gesture) | M | 2–3 wk | The desktop layout is the biggest visual change |
| Playback lifecycle, audio session, Now Playing/remote | M | 1 wk | Swift/objc2 shim; interruption/route handling |
| Keychain + storage paths + cache relocation | S | 2–3 d | `rune::credentials`; Caches/backup flags |
| Background downloads (optional for v1) | M–L | 1–2 wk | Background `URLSession`; ATS; delegate plumbing |
| App Store submission (demo server, notes, privacy, licences, screenshots) | M | 1–2 wk elapsed | Mostly waiting/review |

**Total:** 10–14 engineer-weeks for a complete v1; 4–6 weeks for a TestFlight build with foreground-only downloads and no background audio. The render path alone can be 2–4 weeks depending on the 10-bit decision.

**Biggest unknowns (ranked)**

1. **10-bit/HDR quality on GLES.** mpv #7846 says 16-bit UNORM is unavailable on iOS GLES; `videotoolbox-copy` fixes color but may be too slow for 4K HEVC. If unacceptable, option B (MoltenVK native layer) or server transcode becomes mandatory.
2. **Zero-copy into Rune.** Without widening the `PixelBuffer` gate, every frame is copied; 1080p may be fine, 4K is not. This is a small upstream change but a real coordination cost.
3. **libmpv build longevity.** MPVKit says it is lightly maintained; media-kit's build is tied to media_kit. Budget for owning the build (Nix/mpv-build) and LGPL compliance.
4. **App Review of a self-hosted client.** Needs a demo server and clear 5.2.3 answers.
5. **Background downloads/audio.** Foreground-only is a valid v1 cut; background URLSession is a meaningful project.

---

## 5. Recommended first spike (one day)

**Goal:** prove the UI shell and the mpv → Rune surface vertical slice on a real device, and decide option A vs B.

| Time | Work | Done when |
|---|---|---|
| 0:00–1:00 | Install Xcode + iOS SDK, `rustup target add aarch64-apple-ios aarch64-apple-ios-sim`. From a Rune checkout at the pin, run `scripts/ios-app examples/ios-hello --target sim --install`. | `ios-hello` launches in the simulator. |
| 1:00–3:00 | In Splice (Desktop): add `src/lib.rs` + iOS factory, stub `mpv` behind `cfg(target_os="ios")`, bundle with `scripts/ios-app --binary` (or a minimal `bin`). Add `safe_area` padding to the titlebar/setup and `keyboard_inset` to the login card. | The app's Home/Login/Downloads screens run on the simulator; long-press opens a card menu; keyboard does not cover the fields. |
| 3:00–7:00 | Build one minimal iOS mpv player: EAGLContext + `CVOpenGLESTextureCache` + BGRA `CVPixelBuffer` + FBO (copy media-kit's `TextureHW`/`MPVKit` demo), then `NativeSurface::push_bytes(ByteFrame::Bgra)` into a Rune view. Test a 1080p H.264 and a 10-bit HEVC file, `hwdec=videotoolbox` vs `videotoolbox-copy`. | Video plays inside Rune at a stable frame rate on a physical iPhone; note CPU/GPU, thermal behavior, and whether 10-bit color is acceptable. |
| 7:00–8:00 | Write up: measured frame rate/CPU, 10-bit verdict, whether `push_bytes` is enough or the `PixelBuffer` gate/option B is required. | Go/no-go on the render path. |

**Acceptance criteria for the day:** (a) the real UI runs on iOS with safe areas and keyboard; (b) libmpv renders into a Rune `NativeSurface` on a device; (c) a measured answer to “is GLES good enough for 10-bit/HDR, or do we need MoltenVK/transcode?”.

If the device test shows 10-bit is broken and copy-back is too slow, the next spike is option B: host a `CAMetalLayer` mpv view as a native view (above Rune's canvas on iOS) and see whether controls/popovers/queue can still compose acceptably — e.g. by drawing the controls in a second native overlay or by accepting a simplified player.

---

## References

- Rune iOS: <https://github.com/anomalyco/rune/blob/d81a070ccbb97d4352779c2a7dce3fdb587ee5d2/IOS.md>
- Rune iOS platform code: `crates/rune/src/platform/ios/`
- Rune iOS example: `examples/ios-hello`
- Rune iOS packaging: `scripts/ios-app`, `scripts/ios-lib`, `ios/RuneView`
- Rune iOS CI: `.github/workflows/ios.yml`
- Rune media surface: `crates/rune-media/src/native_surface/`, `crates/rune-media/Cargo.toml`
- Pronto (Rune iOS TestFlight app): <https://github.com/eabnelson/pronto> (iOS: `apps/ios/src/video.rs`, `scripts/ios-testflight`)
- mpv iOS render API: `libmpv/render_gl.h` (EAGL requirement), <https://github.com/mpv-player/mpv/blob/master/libmpv/render_gl.h>
- mpv 10-bit/HDR on iOS GLES: <https://github.com/mpv-player/mpv/issues/7846>
- MPVKit: <https://github.com/NuvioMedia/MPVKit> (Demo-iOS OpenGL/Metal)
- media-kit libmpv builds: <https://github.com/media-kit/libmpv-darwin-build>; iOS `TextureHW.swift` / `TextureGLESContext.swift` in <https://github.com/media-kit/media-kit>
- Jellyfin iOS downloads: <https://jellyfin.org/posts/ios-v1.7.0/>
- App Review Guidelines 5.2.3: <https://developer.apple.com/app-store/review/guidelines/>
- LGPL static-linking compliance on iOS: <https://corvusdevs.github.io/Playhead/LICENSING.md>, <https://loufranco.com/blog/lgpl-and-the-iphone>
- Apple local network privacy / ATS / background URLSession / AVAudioSession / MPNowPlayingInfoCenter docs (developer.apple.com)
