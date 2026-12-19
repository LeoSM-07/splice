# Splice (Web) — MVP

A browser build of Splice: the Desktop edition's Rune UI (same views, theme, menus, player chrome,
springs and keyboard handling) compiled to `wasm32-unknown-unknown`, talking to Jellyfin over
`fetch`. The browser's own media stack decodes video, Rune draws it in the canvas through a
`NativeSurface`, and the desktop player screen draws over it. Downloads are a desktop feature the
web build doesn't ship at all (see below).

This started as the compile-and-run spike described in [`web-port.md`](web-port.md) §8. The
critical-path questions (bundle size, JSPI fetch, images via the browser, the player and the
hosting/CORS story) are now answered for a lean client; it is still an MVP, not a store build.

## What works in the browser

- Server address → sign in → profile/server state, persisted in `localStorage` (profiles,
  tokens, active profile, the server list), with the same multi-profile and multi-server model.
- Home: Continue Watching, Next Up, Recently Added as full-bleed rows; opening a card flies its
  poster into the detail page and back.
- Movies and Shows: library picker, poster grids, paging on scroll (100 per page), refresh.
- Search: titled search field and the ⌘K palette, with the same fuzzy (subsequence, accent- and
  typo-tolerant) ranking as Desktop: local index first, then server search (debounced, latest
  wins). Profiles, navigation rows and commands rank the same way.
- Detail page: hero/backdrop (browser-decoded), overview, seasons, episode lists, cast, More
  Like This.
- Account menu (switch profile, sign out), "Who's watching?", the server picker and the Servers
  page (multi-server add/rename/remove, reachability).
- Forced dark appearance (`APPEARANCE` in `lib.rs`, as on Desktop), so the canvas and the browser
  chrome agree; the light-theme code is still compiled but not reached.
- Toasts (offline/back online), keyboard shortcuts, springs, overlays.
- Images: `ImageCache::url` — the browser fetches and decodes, including WebP/AVIF; BlurHash
  placeholders draw until they arrive.
- **Video**, with the desktop player screen: Play/Resume, seek bar with buffered range, play/pause,
  skip 10/30, speed pill (S/D/R), volume/mute, audio and subtitle menus, queue, quality menu,
  favourite, full screen, the `Space` / `←` `→` / `↑` `↓` / `F` / `M` / `S` `D` / `R` / `Q` /
  `Shift+N` / `Shift+P` / `Escape` keys, resume points and the Playing / Progress / Stopped
  reports that keep Continue Watching in sync. Direct play when the browser supports the file;
  otherwise Jellyfin's HLS transcode through hls.js (Safari plays it natively). Subtitles are
  burned into that transcode by the server; the browser has no separate subtitle overlay.

### How video works

- **Decode + present.** `playback_web.js` creates one detached `<video>` per play, direct-plays
  the original file or attaches hls.js / native HLS, and pushes every decoded frame into the
  player's Rune `NativeSurface` from
  `requestVideoFrameCallback`. `El::native_surface` draws it in the canvas, so the same
  `player_view` chrome from the Desktop sits over the picture, full screen is the browser
  Fullscreen API (`Tx::set_full_screen`), and the accessibility mirror keeps working. Nothing is
  layered in the DOM over the canvas.
- **Negotiation.** `api::playback_browser` sends a browser DeviceProfile: MP4/H.264/AAC direct
  play, WebM and (when the browser reports them) AV1/HEVC, and an HLS transcode profile
  (MPEG-TS, H.264/AAC stereo) for everything else. Quality caps map to `MaxStreamingBitrate` and
  an H.264 height profile; changing one restarts at the current position. Text subtitles select
  `SubtitleStreamIndex` and the profile asks the server to encode them into the transcode.
- **Auth.** A media element cannot send an `Authorization` header, so stream URLs carry
  `api_key=` (transcodes also `DeviceId=`) as query parameters, as Jellyfin expects. The token is
  never put in a header that a `<video>` request would drop.
- **Reports.** The ticker reads the element's snapshot (time, duration, pause, volume,
  `video.buffered`, errors) into the shared `player_state::Snapshot` and sends the same
  `Sessions/Playing`, `/Progress` (every 10 s, and on pause/unpause/seek) and `/Stopped` bodies as
  the desktop. Resuming uses `StartTimeTicks` and seeks the element to the resume point.
- **Failures.** Mixed content (an https page and a non-loopback http Jellyfin server) is caught
  before the stream is requested and shown in the player with a Back button; a blocked autoplay
  simply leaves the chrome on Play (the click is a user gesture); a missing vendored hls.js,
  CORS failure or unsupported codec lands as a readable player error instead of a silent black
  screen. API calls have a 10-second `AbortController` deadline: a LAN address Chrome's Local
  Network Access holds (or a black-holed route) resolves to “Couldn't reach … your browser may be
  blocking it” instead of an endless “Connecting…”. Media itself is not subject to that deadline.
- **GPU.** The build enables Rune's `cpu-boot` and `web-browser` features: WebGPU where
  available, falling back to Rune's CPU canvas renderer in browsers without WebGPU (for example
  headless Firefox). Rune retired its WebGL2 GPU renderer (`rune/webgl` is now a no-op alias);
  the CPU fallback keeps the browse UI, text and images working without WebGPU.

## What is stubbed or limited

- **Playback limits.** No Picture-in-Picture button yet (the element supports it, the chrome
  doesn't expose it). Audio-track changes restart the stream instead of switching in place, and
  a direct-play file with several audio tracks may need a transcode before the server honours the
  pick. Subtitles are server-burned, so the subtitle size/position settings are desktop-only.
  Playback of an http:// server from the https:// deployment is blocked by the browser; the
  player says so. It is assumed the Jellyfin server sends CORS headers (it does by default).
- **Downloads.** Not in the web build at all: no Downloads page or nav segment, no download
  button on movies, seasons, episodes or card menus, no Downloads command or ⌘4, and no offline
  badges. `downloads.rs` (files, threads, `ureq`, `Range` resume) and `downloads_view.rs` are
  compiled out on wasm; `DOWNLOADS` in `lib.rs` is the one flag shared UI asks before offering
  any of it.
- **Offline mode.** Not reachable, and not a shell: offline mode exists to browse downloads and
  report what was watched offline, so the web build never enters it. A dropped connection
  surfaces as the normal retry states.
- **Update checks.** Disabled: `update_web.rs` reports “Not available on the web” and the palette
  row stays dimmed. The desktop release feed (`src/update.rs`, `SpliceUpdate*` in `Info.plist`
  and the release workflow) is compiled out; a page is updated by reloading it.
- **Disk caches.** API JSON lives in `localStorage`; there is no image disk cache (the browser's
  HTTP cache does that job).

## Run it

Requirements: Rust with the `wasm32-unknown-unknown` target, Python 3 for the static server, and
`wasm-bindgen-cli` matching `Cargo.lock` (`0.2.130` at the time of writing).

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked

scripts/web-build.sh            # release build into dist/
scripts/web-build.sh --serve    # build, then http://localhost:8080
scripts/web-build.sh --dev      # fast unoptimized iteration
```

The script builds the library target, runs `wasm-bindgen --target web`, copies Rune's full Inter
faces, writes `dist/index.html` (with the Open Graph / Twitter meta tags and favicon links filled
in from the `site_url` and `og_image` variables at the top of the script), copies the committed
share artwork from [`web/og/`](../web/og/README.md), and prints the serve command. Any static server
works as long as `.wasm` is served as `application/wasm` (Python's `http.server` does).

The app pins Rune `2d290c88`, whose dependency set needs Rust **1.96+**. The script prefers the
`1.99.1` toolchain Rune uses (`SPLICE_WEB_TOOLCHAIN` overrides it); a plain `cargo build
--target wasm32-unknown-unknown` works when the active toolchain is new enough.

### A server to try it against

Two options:

1. **A real Jellyfin 10.11 server.** Enter its address and sign in. Because the page is a
   cross-origin browser client, the server must send CORS headers. Jellyfin answers
   `Access-Control-Allow-Origin: *` and allows the `Authorization` header on loopback, which is
   what this MVP was tested against. A page served over HTTPS cannot call an `http://` LAN
   server (mixed content); use HTTPS for both or run the page locally.
2. **The fixture**, for UI and playback work with generated media:

   ```sh
   python3 scripts/dev-jellyfin.py --port 18097
   ```

   Enter `http://127.0.0.1:18097` and any username/password. It serves sample movies, series,
   episodes, people and a 1×1 image; posters fall back to the app's placeholders. It generates
   a five-minute H.264/AAC test clip with ffmpeg (cached under `--media`, by default
   `~/Library/Caches/splice-dev-jellyfin`) and serves it directly and as HLS with a WebVTT
   rendition. MP4 items direct play; the "MKV" ones (**Blade Runner 2049** and every Andor
   episode) ask the client's DeviceProfile and get the HLS transcode when the profile doesn't
   list Matroska — which is the browser path, so they exercise native HLS on Safari and hls.js
   on Chrome/Firefox. Progress reports update the fixture's resume points, so Continue Watching
   and the detail Play/Resume label follow along. It is a test double, not Jellyfin.

Open the page with `?automation` (e.g. `http://localhost:8080/?automation`) to set
`globalThis.RUNE_AUTOMATION = true` before boot, which forwards DOM clicks/fills through Rune's
accessibility mirror — useful for Playwright and the browser tooling used to verify this build.

## How the port is wired

- **Entry.** `src/lib.rs` owns the app (`run_app`, module gating, `APP_NAME = "Splice (Web)"`);
  `src/main.rs` is the native entry and calls `splice::start()`. On wasm the exported `start()`
  runs `rune::task::start_runners()` and then the app. The JSPI export is awaited/started from
  `dist/index.html`.
- **Build.** `[lib] crate-type = ["cdylib", "rlib"]`; `build.rs` skips the libmpv link for wasm;
  `ureq`, `ring` and `base64` are non-wasm dependencies; `wasm-bindgen`, `js-sys`, `web-sys` and
  `wasm-bindgen-futures` are wasm-only.
- **Portability.** `mpv` is native-only; `downloads` and `downloads_view` too. The player screen
  (`player_view`), its glyphs (`player_icons`), the Jellyfin extras (`player_api`) and the track/
  snapshot types (`player_state`) are compiled on both targets, and `playback` switches to
  `playback_web.rs` on wasm; `update` switches to `update_web.rs`. `std::thread::spawn` in app
  code goes through `task::spawn` (`rune::task::spawn` on the web). `std::time::Instant` is
  `rune::time::Instant` in the app's clocks.
- **HTTP.** `http.rs` wraps `ureq` natively; `http_web.rs` is the same three entry points over
  `fetch`, awaited on the current JSPI fiber with `rune::task::wait`. `api.rs` is therefore still
  blocking `Result<_, String>` and unchanged at its call sites. A 4xx/5xx maps to the same
  `Error::Status` shape as native `ureq`, so `describe` and `unreachable` behave identically.
- **Storage.** `store.rs` writes small blobs to the support directory natively and to
  `localStorage` (`splice:<name>`) on the web. `cache::Store` uses it for API JSON;
  `profiles.rs` keeps its native 0600 atomic write and uses `store` on wasm.
- **Images.** `State::want_urls` has a wasm arm using `ImageCache::url`; the native image pool
  (`Jobs`, `Condvar`, worker threads) is not started on the web.

## Testing playback

`scripts/dev-jellyfin.py` answers `PlaybackInfo` for every item and generates the test clip on
first start. Two paths are reachable from the UI:

- **Direct play** — the MP4 items (Arrival, Dune, most episodes). The `<video>` gets
  `/Videos/{id}/stream?static=true&…&api_key=…`.
- **HLS transcode** — **Blade Runner 2049** and every Andor episode are "MKV" in the fixture:
  a profile without Matroska (the browser's) gets a `TranscodingUrl` to `master.m3u8`. Safari's
  native HLS and Chrome/Firefox's hls.js both play it. To force the hls.js path in a browser that
  also has native HLS (Chrome on macOS does), override
  `HTMLVideoElement.prototype.canPlayType` for `mpegurl` in the page before boot.

The page is canvas-only, so Drive it through the accessibility mirror with `?automation`:
Playwright's `getByRole('button', { name: 'Play' })` works, and `globalThis.__spliceVideo` /
`__splicePlayer` are exposed in automation mode for the detached element and its HLS.js instance.
A typical check: sign in, Movies → a title → Play, move the pointer to bring the chrome up, then
click the seek bar, press Space and open Settings/Subtitles/queue/full screen. Progress reports
are printed by the fixture, and stopping then reopening the item shows the updated resume point.

The fixture's HLS copy advertises its subtitle as a separate WebVTT rendition, which this player
does not parse; selecting it still posts `SubtitleStreamIndex` (visible in the PlaybackInfo body),
and a real Jellyfin sees the browser profile's `Encode` method and burns the text into the
transcode. That burn-in was not exercised against a real server here, but it is the same
mechanism the desktop player uses when it asks for a subtitle with a transcode.

Hosting is part of the story: HTTPS, CORS, and Chrome's Local Network Access permission decide
whether a hosted page can reach a typical LAN Jellyfin at all. An https:// page blocks `http://`
LAN media (loopback addresses such as `http://localhost:8096` are exempt); use an HTTPS server
address or open the page over http://localhost. hls.js is vendored beside the app by
`scripts/web-build.sh` (the pinned `hls.light.min.js`, fetched once into a gitignored cache and
sha256-checked), so playback has no runtime CDN dependency and a strict CSP needs no third-party
`script-src` entry.

## What's next

- Picture-in-Picture on the player menu (`video.requestPictureInPicture()` is exposed).
- Optional WebVTT tracks with `active_text_cues` drawn in Rune, instead of relying on server
  burn-in, would restore subtitle size/position and avoid a transcode.
- Audio switching without restarting: hls.js alternate audio renditions, or a server-side
  `AudioStreamIndex` transcode for direct-play files with several tracks.
- Downloads/offline (OPFS + Range shim) remains a separate project if it is ever wanted on the
  web; the API cache and session already survive reloads.

## Size

`dist/app_bg.wasm` is **~21 MB raw / ~7.6 MB gzip** with Rune's default feature set plus
`webgl` (the release profile uses `opt-level=s`, thin LTO, `codegen-units=1`, stripped debug
info; the script also drops the wasm name section). That is larger than the 6–8 MB a trimmed
Rune app reaches: the next size step is turning off Rune's default features this app doesn't use
(`pdf-preview`, `hunspell`, `metal-backend`, native media, unused codecs) and building with
`[lib]` features `accessibility`, `embedded-fonts`, `media`, `web-video`, `png`, `jpeg`, `webp`,
`svg`, `icc`, `cpu-boot`, `web-browser`. `media`/`web-video` are required by the player (`NativeSurface` and
`rune::web::register_surface`), so they can't be trimmed away. It was left otherwise on for the
MVP so the compile surface matched the native app. The vendored `hls.light.min.js` adds ~346 KB
raw / ~106 KB gzip, and is fetched only when a stream actually needs HLS.

## Verification done for this pass

- `cargo check` on macOS (Rust 1.99.1) — native build unchanged.
- `cargo build --target wasm32-unknown-unknown` (dev, lib + bin, plain command) — builds.
- `cargo build --target wasm32-unknown-unknown --lib --release` — builds.
- `scripts/web-build.sh` — produces `dist/` with `index.html`, `app.js`, `app_bg.wasm`, fonts and the share artwork (og images, avatar, favicons).
- No downloads on the web: `downloads` and `downloads_view` are `not(wasm32)`, the `State`
  downloads field and its offline hooks are gated out, and a grep of the wasm-reachable UI finds
  no download control, Downloads page/nav segment, palette command, shortcut or offline badge.
- Chrome (via the browser tool), against `scripts/dev-jellyfin.py`: the Rune canvas and
  accessibility mirror boot in the forced-dark palette; server screen, server discovery, sign-in,
  profiles, Home (full-bleed rows), Movies and Shows grids, movie and series detail (hero,
  overview, seasons, episodes, cast, More Like This), palette search and ⌘K (a typo, “sevrance”,
  finds Severance), account menu, “Who's watching?”, the server picker and the Servers page all
  render and respond; a reload restores the profile and Home from `localStorage`.
- Playback, driven with Playwright (installed outside the repo) against the fixture, in Chrome,
  Firefox and Playwright WebKit:
  - direct-play MP4 in all three, and HLS through Chrome's native player, hls.js in Chrome and
    Firefox, and Safari's native HLS in WebKit — the picture, player chrome, seek bar with
    buffered range and `Transcoding` badge all draw;
  - clicking the seek bar seeks the element, Space pauses/resumes (the frame pump re-arms on
    resume), the settings and subtitle menus open, quality changes restart the stream with the
    new `MaxStreamingBitrate` at the current position, and full screen enters/leaves;
  - the resume flow: the fixture seeds Arrival at 1:00, the detail says “Resume from 1:00”, the
    fixture sees `StartTimeTicks=60`, pausing reports at the element's position, Back sends
    `Playing/Stopped` at 1:21 and the reopened detail says “Resume from 1:21” (Home's Continue
    Watching gains Arrival); the fixture's progress log shows `Playing`, `/Progress` (timeupdate,
    pause/unpause, seek) and `/Stopped`;
  - a synthetically forced hls.js path reports a `blob:` media URL and a live HLS.js instance,
    and the only HLS script request is same-origin `hls.light.min.js` (no jsDelivr call);
  - the fixture's deliberately broken item (The Zone of Interest) 404s its stream and the player
    shows the readable “not playable … format is unsupported, the server blocked the request,
    or the page is mixed content” state with a Back button rather than a black screen;
  - a black-holed server (`http://10.255.255.1`) aborts after ~10 s with “Couldn't reach
    http://10.255.255.1. If it's on your local network, your browser may be blocking it. Allow
    local network access for this site, or use an https address.”
- Against a real Jellyfin 10.11 server: `/System/Info/Public` discovery works cross-origin and
  a bad password maps to “Wrong username or password.” (the fetch client preserves `ureq`'s
  4xx/5xx error shape). Successful sign-in against the user's server needs their credentials;
  the browser PlaybackInfo profile follows the same `PlaybackInfo` paths as the fixture, but
  real-server transcode/burn-in behaviour was not exercised here.
