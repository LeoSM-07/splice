# Splice (Web) — MVP

A first browser build of Splice: the Desktop edition's Rune UI (same views, theme, menus, springs
and keyboard handling) compiled to `wasm32-unknown-unknown`, talking to Jellyfin over `fetch`.
Video playback is deliberately not part of this pass, and downloads are a desktop feature that
the web build doesn't ship at all (see below).

This is the compile-and-run spike described in [`web-port.md`](web-port.md) §8, not a shippable
client yet. The critical-path questions (bundle size, JSPI fetch, images via the browser) are
answered; the player and the hosting/CORS story are not.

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
- Toasts (including the two web notices below), keyboard shortcuts, springs, overlays.
- Images: `ImageCache::url` — the browser fetches and decodes, including WebP/AVIF; BlurHash
  placeholders draw until they arrive.

## What is stubbed

- **Video.** Play / Resume / any player control shows a toast: “Video playback isn't available
  in the web build yet.” The native player (`mpv/`, `playback.rs`, `player_view.rs`,
  `player_api.rs`, `player_icons.rs`) is compiled out of the wasm; the code is untouched for
  macOS.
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
faces, writes `dist/index.html`, and prints the serve command. Any static server works as long
as `.wasm` is served as `application/wasm` (Python's `http.server` does).

The app pins Rune `d81a070`, whose dependency set needs Rust **1.96+**. The script prefers the
`1.99.1` toolchain Rune uses (`SPLICE_WEB_TOOLCHAIN` overrides it); a plain `cargo build
--target wasm32-unknown-unknown` works when the active toolchain is new enough.

### A server to try it against

Two options:

1. **A real Jellyfin 10.11 server.** Enter its address and sign in. Because the page is a
   cross-origin browser client, the server must send CORS headers. Jellyfin answers
   `Access-Control-Allow-Origin: *` and allows the `Authorization` header on loopback, which is
   what this MVP was tested against. A page served over HTTPS cannot call an `http://` LAN
   server (mixed content); use HTTPS for both or run the page locally.
2. **The fixture**, for UI work with no media:

   ```sh
   python3 scripts/dev-jellyfin.py --port 18097
   ```

   Enter `http://127.0.0.1:18097` and any username/password. It serves sample movies, series,
   episodes, people and a 1×1 image; posters fall back to the app's placeholders. It is a test
   double, not Jellyfin.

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
- **Portability.** `mpv`, `player_api`, `player_icons`, `player_view` are `not(wasm32)`, and so
  are `downloads` and `downloads_view`. `playback` switches to `playback_web.rs` on wasm;
  `update` switches to `update_web.rs`. `std::thread::spawn` in app code goes through
  `task::spawn` (`rune::task::spawn` on the web). `std::time::Instant` is `rune::time::Instant`
  in the app's clocks.
- **HTTP.** `http.rs` wraps `ureq` natively; `http_web.rs` is the same three entry points over
  `fetch`, awaited on the current JSPI fiber with `rune::task::wait`. `api.rs` is therefore still
  blocking `Result<_, String>` and unchanged at its call sites. A 4xx/5xx maps to the same
  `Error::Status` shape as native `ureq`, so `describe` and `unreachable` behave identically.
- **Storage.** `store.rs` writes small blobs to the support directory natively and to
  `localStorage` (`splice:<name>`) on the web. `cache::Store` uses it for API JSON;
  `profiles.rs` keeps its native 0600 atomic write and uses `store` on wasm.
- **Images.** `State::want_urls` has a wasm arm using `ImageCache::url`; the native image pool
  (`Jobs`, `Condvar`, worker threads) is not started on the web.

## Remaining path to video

The investigation's recommendation still holds: browser decode → GPU texture → the existing
`El::native_surface`, with Jellyfin HLS through hls.js/MediaSource.

1. Re-enable a web player backend (`rune::Player` or a JS `<video>` pushed into
   `rune::surface(id)`), mapping the current `Playing` state and controls onto it.
2. Fetch `PlaybackInfo` with a browser-aware device profile (default to HLS transcode; the
   native profile's direct-play codec list is too broad for browsers).
3. Attach hls.js to a `MediaSource` object URL and hand that to the player; verify start, seek,
   pause, quality restart and fullscreen on Chrome and Safari.
4. Subtitles: fetch sidecar WebVTT and draw `active_text_cue` in Rust, or burn in via the
   transcode for bitmap subs. Audio switching restarts the transcode with `AudioStreamIndex`.
5. Downloads/offline (OPFS + Range shim) remains a separate project if it is ever wanted on the
   web; the API cache and session already survive reloads.

Hosting is part of that story: HTTPS, CORS, and Chrome's Local Network Access permission decide
whether a hosted page can reach a typical LAN Jellyfin at all.

## Size

`dist/app_bg.wasm` is **~28 MB raw / ~8 MB gzip** with Rune's default feature set (the release
profile uses `opt-level=s`, thin LTO, `codegen-units=1`, stripped debug info). That is larger
than the 6–8 MB a trimmed Rune app reaches: the next size step is turning off Rune's default
features this app doesn't use (`pdf-preview`, `hunspell`, `metal-backend`, native media,
unused codecs) and building with `[lib]` features `accessibility`, `embedded-fonts`, `png`,
`jpeg`, `webp`, `svg`, `icc`, `webgl` (`rune/webgl` only when the WebGL2 fallback is wanted).
It was left on for the MVP so the compile surface matched the native app.

## Verification done for this pass

- `cargo check` on macOS (Rust 1.99.1) — native build unchanged.
- `cargo build --target wasm32-unknown-unknown` (dev, lib + bin, plain command) — builds.
- `cargo build --target wasm32-unknown-unknown --lib --release` — builds.
- `scripts/web-build.sh` — produces `dist/` with `index.html`, `app.js`, `app_bg.wasm` and fonts.
- No downloads on the web: `downloads` and `downloads_view` are `not(wasm32)`, the `State`
  downloads field and its offline hooks are gated out, and a grep of the wasm-reachable UI finds
  no download control, Downloads page/nav segment, palette command, shortcut or offline badge.
- Chrome (via the browser tool), against `scripts/dev-jellyfin.py`: the Rune canvas and
  accessibility mirror boot in the forced-dark palette; server screen, server discovery, sign-in,
  profiles, Home (full-bleed rows), Movies and Shows grids, movie and series detail (hero,
  overview, seasons, episodes, cast, More Like This), palette search and ⌘K (a typo, “sevrance”,
  finds Severance), account menu, “Who's watching?”, the server picker and the Servers page,
  and the player notice toast all render and respond; a reload
  restores the profile and Home from `localStorage`.
- Against a real Jellyfin 10.11 server: `/System/Info/Public` discovery works cross-origin and
  a bad password maps to “Wrong username or password.” (the fetch client preserves `ureq`'s
  4xx/5xx error shape). Successful sign-in against the user's server needs their credentials.
