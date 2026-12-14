# Shipping Splice (Web)

Investigation for Splice (Web), a browser build of the same app (Rust + Rune UI + libmpv local
rendering). App pinned to Rune `d81a070` (`Cargo.toml`); Rune `dev` HEAD was `64fbbd4` (42 commits
later) when this was written (2026-12-13).

**Verdict:** the UI layer is essentially portable — the same view, layout, text, theme and
in-app menus run in Rune's web target — but the *video path is a rewrite*, the HTTP/thread/file
layer needs a web backend, and offline downloads are effectively a separate project. A
reasonable first release (browse + play + subtitles + quality, no downloads) is ~4–6 engineer
weeks plus spike time. Full parity, downloads included: 2–3 months, with the video/HLS work as
the critical path.

What carries over unchanged: `src/view.rs`, `src/player_view.rs` (mostly), `src/profiles.rs`
UI, `src/servers.rs` UI, `src/menu.rs`, `src/popover.rs`, `src/card_menu.rs`, `src/toast.rs`,
`src/icons.rs`, the blurhash placeholders, and Rune's accessibility mirror.

---

## 1. What Rune's web target is

Rune's own statement of scope is `WEB.md` (pinned:
[line 3](https://github.com/anomalyco/rune/blob/d81a070ccbb97d4352779c2a7dce3fdb587ee5d2/WEB.md#L3))
— "Rune's **experimental** web target renders the app through WebGPU (or WebGL2) on one canvas".

- **Rendering:** one `<canvas data-rune-canvas>`, same element tree, Taffy layout, glyph atlas
  and shaders as native. wgpu's WebGPU backend by default; opt-in `webgl` feature adds the
  GLES/WebGL2 backend, and `scripts/web-build.sh --dual-gpu` emits a WebGPU wasm plus a WebGL2
  wasm with a `loader.js` that probes `navigator.gpu` first (needed: Firefox has no WebGPU on
  Linux). A CPU 2D canvas draws the first frames (and stands in if the GPU is lost) — `CpuFirst`.
- **DOM / accessibility:** Rune projects the scene into a `[data-rune-a11y]` DOM mirror
  (landmarks, headings, links, buttons, `aria-*` state, text really selectable) and a hidden
  textarea proxy for IME/text input. Keyboard focus, selection, clipboard, pointer lock, touch
  scroll/momentum and the on-screen-keyboard viewport handling are all wired.
- **Fonts:** Inter Regular/Medium/SemiBold (subset) + IBM Plex Mono embedded (~0.89 MB raw,
  0.35 MB Brotli per `CHANGELOG.md`); `App::font_url` / `font_url_later` / `font_url_on_demand`
  fetch more; un-covered scripts fall back to browser faces.
- **Window model:** one app per page. `App::window` / `App::overlay` become *in-canvas* windows
  with Rune-drawn title bars. There are no native menus, no drag-out, no low-level
  `AudioOutput`/`Recorder`/`Thumbnails` on web (`WEB.md`, "Scope and verification").
- **Platform APIs that do exist on web:** `Tx::set_full_screen` / `toggle_full_screen` and
  `Cx::is_full_screen` (browser Fullscreen API —
  [`fullscreen.rs:21`](https://github.com/anomalyco/rune/blob/d81a070ccbb97d4352779c2a7dce3fdb587ee5d2/crates/rune/src/platform/web/fullscreen.rs#L21)),
  browser clipboard, `open_url`, history (`push_url`/`replace_url`, `Cx::current_url`),
  online/offline events, notifications, `Prefs` backed by `localStorage`
  (`rune-core/src/prefs/store.rs`), `App::on_quit` for `pagehide` flushes, file drop/pickers,
  panic reporting (`runepanic`), and `App::on_gpu_fallback`.
- **Threads and blocking work:** `rune::task::spawn` / `spawn_after` take the same closures as
  native (`rune-core/src/task.rs:161`), running on the main thread after the event loop on web.
  With JSPI (`rune::task::start_runners()` from a `#[wasm_bindgen(jspi)]` entry point),
  blocking code can *wait* on a fetch/timer via `rune::task::wait` without stopping frames —
  so a synchronous HTTP client is feasible on the web.
- **Media:** default `web-video` feature gives `Player` on wasm: a detached `<video>`/`<audio>`
  element, frames copied into a pooled RGBA texture via
  `copy_external_image_to_texture` (`crates/rune-media/src/video/web.rs`), `El::video` /
  `El::native_surface` drawing, PiP, fullscreen and WebVTT text tracks
  (`player.rs:388` `js_element`, `:414` `add_text_track`, `:505` `active_text_cues`).
  Custom HTTP headers are impossible; same-origin or CORS URLs only (`WEB.md` "Media playback").
- **Escape hatches:** `Player::js_element()` returns the backing `HTMLVideoElement`;
  `globalThis.rune.surface(id).push(frame)` accepts a `VideoFrame`, `ImageBitmap`,
  `HTMLCanvasElement`, `OffscreenCanvas` or **`HTMLVideoElement`** straight into a
  `NativeSurface` (`platform/web/native_surfaces.rs`). `El::web_image(url)` puts a display-only
  `<img>` layer over the canvas for CORS-less images. There is *no* general HTML/iframe host:
  `El::native_view` is unbacked on web (issue #6216).

**Readiness evidence (mixed):**

- Rune's own public site is a Rune web app in production: `www/` is one Rune app built to wasm
  and deployed to Cloudflare Workers (`www/README.md`, `.github/workflows/www.yml`).
- An external media-server client already ships Rune-on-web with `Player` + HLS through a
  MediaSource object URL, WebVTT subtitles and PiP (issue
  [#4045](https://github.com/anomalyco/rune/issues/4045), verified live in Chrome).
- But it is still called experimental; PR CI checks native Linux/Windows **only** — wasm is
  compiled by the `www` deploy, not per PR (issue
  [#4031](https://github.com/anomalyco/rune/issues/4031), still open). Expect to be the first
  user of some paths.

---

## 2. What breaks in this app

| Area | Today | On web |
|---|---|---|
| Playback | libmpv decodes into an IOSurface via CGL, zero-copy into `NativeSurface` (`src/mpv/mod.rs:1-10`) | No CGL/IOSurface/threads. Replace with Rune's web `Player` (browser decode → GPU texture → same `NativeSurface`) or a JS `<video>` pushed into the surface. |
| HLS | mpv plays `.m3u8` natively | Chrome/Firefox can't; needs hls.js → MediaSource, or a progressive transcode URL. |
| Audio track menu | mpv `aid` cycles in-file tracks | No web API for audio track selection in Rune's `Player`; Jellyfin HLS carries one audio track → restart the transcode with another `AudioStreamIndex` (the app already does this on quality change). |
| Subtitles | mpv renders SRT/ASS/PGS into the video surface, honors `sub-scale`/`sub-pos` | Text subs → WebVTT + `add_text_track`, then draw `active_text_cue()` in Rune (new code for style/position). Bitmap subs (PGS/VobSub) need server burn-in, which needs a transcode. |
| Quality menu | `Auto (original)` = direct play; caps → HLS transcode (`src/api.rs:468-501`, `src/playback.rs:118`) | Browser codec support is narrow (mp4/h264/aac, webm/vp9/opus, Safari HEVC); the device profile must become browser-aware and default to transcode. Menu/restart machinery already exists (`set_quality`, `src/playback.rs:234`). |
| HTTP | `ureq` blocking, called from OS threads (`src/api.rs:140`, 12 call sites) | No sockets. Needs a fetch-backed client (JSPI `wait` to keep the sync API, or async refactor). |
| Threads | `std::thread::spawn` everywhere: scene work `src/main.rs:327`, image pool `:504`, probe `src/downloads.rs`, mpv threads | `std::thread::spawn` panics at runtime on wasm; `Condvar::wait` too. Use `rune::task::*`; delete the image pool (browser decodes asynchronously). |
| Time | `std::time::Instant` (~30 uses) | Panics at runtime on wasm; `rune::time::Instant` is the page clock and is API-compatible. Mechanical swap. |
| Session/profiles | JSON files in `~/Library/Application Support/Splice` (`src/api.rs:680`, `src/profiles.rs:83`), 0600 perms via `std::os::unix` | `std::fs` returns errors; `std::os::unix` doesn't compile. Move to `Prefs`/localStorage (tokens!) or IndexedDB. |
| Cache | API JSON + image bytes on disk (`src/cache.rs`) | IndexedDB/OPFS, or drop the image disk cache and lean on HTTP cache + `ImageCache::url`. |
| Downloads | Two threads, `ureq`, HTTP `Range` resume, `.part` files (`src/downloads.rs:9,30,516`) | Needs OPFS + streaming fetch + resume bookkeeping; playing an OPFS file needs a `blob:`/service-worker URL. Large. |
| Images | Pool of 11 threads fetch bytes → `ImageCache::load` (`src/main.rs:472-504`) | Use `ImageCache::url` (browser fetch/decode off-thread, CORS required) or `El::web_image` (CORS-less, but the `<img>` sits above the canvas so blurhash crossfades can't composite). |
| Keyboard | ⌘K, ⌘F, ⌘1–4, ⌘[, player keys (`src/main.rs:1459`) | Mostly works, but browser-reserved chords can't be intercepted (⌘/Ctrl+1–4 switch tabs). Remap page tabs; test ⌘K/⌘F/⌘[ in Safari/Chrome. Hints are hardcoded "⌘F" (`src/view.rs:458`). |
| Titlebar | `App::titlebar` + traffic-light clearance via `Cx::chrome_insets().leading` (`src/main.rs:1642`, `src/view.rs:168`), `.window_drag()` bands (`:323`, `:362`) | Insets are 0 on web and drag is a no-op; layout degrades gracefully, but the top bar needs its own web padding and the "close/minimise" affordances hide. |
| Mobile | none | `Cx::safe_area()` is unused → notch/status bar overlap; 1100×760 window, narrow mode at <860 px exists. |

---

## 3. Video: the actual decision

libmpv cannot run in a browser (no CGL, no IOSurface, no threads, no arbitrary codecs). The
browser is the decoder. Three viable shapes:

1. **Rune `Player` + MSE (recommended):** app JS attaches hls.js to a MediaSource for the
   Jellyfin HLS URL, passes the `blob:` URL to `rune::Player::url(...)`, and draws
   `Player::surface()` with the existing `El::native_surface` call (`src/player_view.rs:83`).
   This is the pattern a real media-server Rune app uses (#4045). Rune's web player sets
   `media.src` itself (`video/web.rs:201`), so the exact hls.js attach order needs a spike;
   `Player::js_element()` is the escape hatch if hls.js must own the element.
2. **JS element pushed into the surface:** `<video>` + hls.js entirely in page JS, frames
   pushed with `rune.surface(id).push(videoEl)` (`native_surfaces.rs`), state polled back over
   wasm-bindgen. Most control (audio tracks, addSourceBuffers, ABR), most glue code.
3. **Progressive transcode:** ask Jellyfin for a single progressive MP4 transcode instead of
   HLS and hand the URL straight to `Player` — no hls.js at all, seeks via `StartTimeTicks`/
   Range (semantics need verifying). Fewer moving parts, worse startup/seek behaviour.

Details either way:

- **Quality:** the six existing rows map to `MaxStreamingBitrate` + h264 height caps; keep the
  menu, make `Auto` mean "browser profile" instead of "original", and restart the stream on
  change (already implemented).
- **Subtitles:** prefer sidecar WebVTT (`/Videos/{id}/{ms}/Subtitles/{index}/Stream.vtt`) and
  draw cues in Rust so `sub-scale`/`sub-pos` still work. Bitmap subs: burn in via the transcode
  (`SubtitleStreamIndex` is already sent in `PlaybackInfo`); unavailable on direct play.
- **Audio:** restart with `AudioStreamIndex` (existing `picks()` logic), or hls.js alternate
  audio renditions if the server emits them.
- **DRM:** Jellyfin serves your own files; it has no DRM. If a library item were DRM'd
  (Widevine/FairPlay), the web app could not play it — out of scope, and EME would be a
  per-platform licensing project, not a Rune feature.
- **Autoplay:** audible `play()` needs prior user interaction; the app opens the player from a
  click, so in practice fine, but a "tap to play" fallback is worth having.
- **Fullscreen/PiP:** `Tx::set_full_screen` is wired on web and `Player::js_element()` gives
  `requestPictureInPicture()`. The custom controls stay over the canvas — unlike the
  DOM-`<video>`-over-canvas workaround that hides them.

**CORS and hosting are part of the video story:** a hosted page on `https://` cannot fetch or
play `http://192.168.x.x:8096` (mixed content), and Chrome's Local Network Access permission
now gates public→private requests. Jellyfin must be HTTPS and the app's origin added to
Jellyfin's CORS hosts. This is a support/docs problem as much as code.

---

## 4. The rest of the surface, concretely

- **HTTP:** `src/api.rs` is a thin, uniform layer (`agent().get/post`, `.send_json`,
  `.into_json`, `bytes`). A `web_fetch` module with the same three entry points plus
  `ureq`-like error mapping (`describe`) is enough; keep signatures and call sites, suspend on
  the fetch promise with `rune::task::wait` under JSPI. Current JSPI support (Dec 2026):
  Chrome 137+, Firefox 153+ (Jul 2026), Safari 27+ (Sep 2026) — modern browsers are fine, older
  ones need the `spawn_local` + `AppHandle::update` async path. `Web-video`/image fetches stay
  browser-native.
- **Threads:** replace `std::thread::spawn` with `rune::task::spawn` (same closure); replace
  the `Jobs`/`Condvar` image queue with `ImageCache::url`; replace the 4 s download probe with
  `rune::task::spawn_after`; use `#[wasm_bindgen(jspi)]` on the app entry and call
  `rune::task::start_runners()`.
- **Storage:** profiles/session/prefs are small JSON — `rune::prefs::Prefs::open("splice")` maps
  to `localStorage` with corrupt-entry quarantine. Tokens in localStorage are the usual
  web trade-off (XSS-readable); no better option without a server-side session. API JSON cache:
  IndexedDB (or none for v1). Images: keep HTTP cache semantics instead of a disk LRU.
- **Offline / downloads:** a PWA service worker (cache the app shell) + OPFS for media +
  a Range-serving shim (or `blob:` per download) + resume metadata. iOS Safari can evict
  non-installed-site storage and quotas are opaque; "downloads" on iPhone is best-effort. This
  is the single biggest scope item and can be cut for v1.
- **Multi-server / profiles:** unchanged model, different persistence. Sign-out/switch flows
  call the server; nothing desktop-specific.
- **Keyboard:** `Key::Command(c)` is Cmd on Apple, Ctrl elsewhere — behavior carries over, but
  Chrome/Safari reserve Ctrl/Cmd+1–4 (tabs) so the page shortcuts need an alternative
  (e.g. Alt+1–4 or g-then-digit) and the hint text must follow the platform.
- **Window chrome:** `App::titlebar` compiles and is ignored (insets 0, drag no-op). Hide the
  traffic-light clearance and drop `.window_drag()` in the web layout; Rune's fullscreen API
  replaces the native green button.
- **Accessibility:** the DOM mirror gives screen-reader text, roles, focus and selectable text
  for free; verify the custom menu keyboard loop against the mirror and add `aria-live` for
  the toast if desired.

---

## 5. Packaging and deploy

- **Build:** add `[lib] crate-type = ["cdylib","rlib"]` and a `#[cfg(target_arch = "wasm32")]
  #[wasm_bindgen(start)]` entry (call `rune::task::start_runners()` first, then
  `App::new(spec).run()`); move `main()`'s body into a `run()` function. Gate `build.rs`'s
  libmpv link and the `ureq` dependency behind non-wasm targets, and turn off `rune` features
  that only cost bytes on web (`pdf-preview`, `hunspell`, unused codecs) with
  `default-features = false` plus an explicit list (`media`, `web-video`, `png`, `jpeg`,
  `webp`, `svg`, `icc`, `embedded-fonts`, `accessibility`, `webgl`).
- **Output:** `scripts/web-build.sh splice --out dist --size` produces a static folder:
  `index.html`, `app.js`, `app_bg.wasm`, Inter faces, and (with `--dual-gpu`) a second
  `app-webgl*` pair + `loader.js`. `.wasm` must be served as `application/wasm`; no COOP/COEP,
  no SharedArrayBuffer, no app server. `--size-report` prints raw/gzip/Brotli and per-crate
  bytes.
- **Size:** a "mid-sized app" wasm is **6.2 MB raw / 1.66 MB Brotli** after Rune's release
  trimming (`CHANGELOG.md`, "Web release builds drop the wasm's function-name section");
  Rune's site gets ~10% more from `opt-level=z` + fat LTO. Expect this app in the same 6–8 MB
  raw / ~1.7–2 MB Brotli range before optimisation; the dual-GPU build doubles the artifacts
  but each visitor downloads one. Add hls.js (~150 KB gzip) if chosen.
- **Hosting:** any static host. Rune's own site is Cloudflare Workers static assets via
  `cf deploy --prebuilt` with a Worker for cache headers and Brotli (`www/README.md`,
  `www/cloudflare.config.ts`); Cloudflare Pages/Workers Assets serves `.wasm` correctly and
  compresses it. Use content-hashed filenames + long cache for the wasm/JS and short cache for
  `index.html`; the raw `web-build.sh` output isn't hashed.
- **PWA / offline:** not provided by Rune. Add `manifest.webmanifest`, icons, a service worker
  for the app shell (and later OPFS range serving). `App::on_quit` covers `pagehide` flushes.
- **Testing:** native `--scene --snap` doesn't run in a browser. Use Rune's Playwright harness
  (`scripts/web-smoke.mjs`, or your own against `canvas[data-rune-canvas]`); set
  `globalThis.RUNE_AUTOMATION = true` from `page.addInitScript` (or `App::web_automation(true)`)
  so the a11y mirror answers normal `click()`/`fill()` queries.

---

## 6. Effort

S = ≤3 days, M = 1–2 weeks, L = 3+ weeks (one engineer who knows this codebase).

| Work | Size | Notes |
|---|---|---|
| Build plumbing: cdylib entry, cfg-gate mpv/ureq/build.rs, feature trim, build script, deploy | S–M | Mostly mechanical; first useful artifact fast. |
| Time + task port (`rune::time`, `rune::task`, drop Condvar pool) | M | ~30 `Instant` uses, ~16 spawn sites, one job queue. |
| HTTP backend (fetch + JSPI wait, error mapping, auth/device id) | M | 12 call sites; JSPI is the only real unknown. |
| Storage (profiles/session/prefs/cache; tokens; image cache strategy) | M | localStorage/IndexedDB; 0600-perms code must go. |
| Images via `ImageCache::url` + CORS + placeholder parity | S–M | Deletes the 11-thread pool on web. |
| Player backend: `rune::Player` state mapping, quality/device profile, seek/rate/volume, fullscreen/PiP | M–L | The mpv event surface (`Snapshot`, tracks, buffering, HDR) has no 1:1 web equivalent. |
| HLS/MSE integration (hls.js, attach order, recovery, audio/index selection) | L | Highest risk; spike first. |
| Subtitles: WebVTT fetch/attach, app-drawn cues with size/position, bitmap burn-in | M | New rendering path. |
| Offline downloads: OPFS, resume, SW range shim, offline shell | L | Cut for v1 if needed. |
| UI/platform polish: web titlebar padding, shortcut remap/hints, safe areas, touch, error states | M | Also the a11y pass. |
| CI: wasm build + Playwright smoke on PRs | S–M | Cheap insurance given Rune's own wasm CI gap. |

**Critical path:** HLS spike → player backend → subtitles/audio → downloads.

---

## 7. Biggest unknowns

1. **hls.js × Rune `Player` attach order.** Rune sets `src` itself; the known-working pattern
   is a `blob:`/MediaSource URL from app JS (#4045), but Jellyfin's TS HLS + hls.js + Rune's
   state machine need a live test (seeks, quality restarts, error recovery).
2. **Audio-track switching.** No Rune API; relies on restarting the Jellyfin transcode, which
   costs a stall and a new play session each time.
3. **CORS / HTTPS / Local Network Access.** Without user-side Jellyfin configuration, a hosted
   web client cannot talk to a typical LAN server; this may dominate support load.
4. **JSPI on the user's browser.** Works on current Chrome/Firefox/Safari versions (late 2026),
   but a fallback async HTTP path is still needed for older Safari/Firefox.
5. **Bitmap subtitles** (PGS) and ASS styling: burn-in only when transcoding, and styling is
   lost when drawing WebVTT ourselves.
6. **Mobile Safari**: WebGL2 fallback performance/battery, memory limits with a ~6 MB wasm +
   video textures, storage eviction for downloads.
7. **Rune's web target maturity**: experimental label, no PR wasm CI, occasional web-only
   fixes landing (HEAD is 42 commits ahead; pinning means cherry-picking or moving the rev).

---

## 8. Recommended first spike (3–5 days, throwaway branch)

Ship nothing; answer the four questions that decide the schedule:

1. **Compile + boot:** minimal `wasm32` build of this app's *chrome* (sign-in screen + Home grid
   hitting a real Jellyfin through a throwaway fetch/JSPI client), images via `ImageCache::url`.
   Measure wasm size (`--size-report`) and time-to-first-frame. This proves the Rune half and
   surfaces the CORS/HTTPS reality immediately.
2. **Play one transcode:** Jellyfin HLS URL → hls.js → MediaSource → `rune::Player` → existing
   `native_surface` in `player_view`. Check: start, seek, pause, quality restart, fullscreen,
   VTT subtitle cue text.
3. **Play one direct-play:** browser-friendly mp4 (`static=true`) through `Player` to confirm
   the no-transcode path and compare startup.
4. **Audio switch:** restart with a different `AudioStreamIndex` and confirm the Jellyfin
   session/progress reports still line up (`Sessions/Playing*`).

If (2) works on both Chrome and Safari, the rest is scheduled engineering. If not, fall back
to option 2 in §3 (JS element pushed into the surface) and re-estimate.

---

## References

- Rune web guide: [`WEB.md` @ d81a070](https://github.com/anomalyco/rune/blob/d81a070ccbb97d4352779c2a7dce3fdb587ee5d2/WEB.md)
  (media playback L718, HTTP fetch L656, a11y mirror, sizes, smoke tests)
- Web player: [`crates/rune-media/src/video/web.rs`](https://github.com/anomalyco/rune/blob/d81a070ccbb97d4352779c2a7dce3fdb587ee5d2/crates/rune-media/src/video/web.rs#L201),
  `Player` web APIs `player.rs:388/414/505`
- Surface bridge: [`platform/web/native_surfaces.rs`](https://github.com/anomalyco/rune/blob/d81a070ccbb97d4352779c2a7dce3fdb587ee5d2/crates/rune/src/platform/web/native_surfaces.rs)
- Tasks/JSPI: [`rune-core/src/task.rs`](https://github.com/anomalyco/rune/blob/d81a070ccbb97d4352779c2a7dce3fdb587ee5d2/crates/rune-core/src/task.rs#L161), `rune::time` (`rune-core/src/time.rs`)
- Prefs/localStorage: `rune-core/src/prefs/store.rs`
- Fullscreen: [`platform/web/fullscreen.rs`](https://github.com/anomalyco/rune/blob/d81a070ccbb97d4352779c2a7dce3fdb587ee5d2/crates/rune/src/platform/web/fullscreen.rs#L21)
- Production Rune web app: `www/README.md`, `.github/workflows/www.yml`, https://anoma.ly/rune
- HLS-in-Rune evidence: [issue #4045](https://github.com/anomalyco/rune/issues/4045);
  missing wasm PR CI: [#4031](https://github.com/anomalyco/rune/issues/4031);
  no HTML host on web: [#6216](https://github.com/anomalyco/rune/issues/6216)
- This app: `src/mpv/mod.rs` (libmpv/IOSurface), `src/api.rs:468` (device profile),
  `src/playback.rs:118` (quality rows), `src/downloads.rs` (Range resume),
  `src/cache.rs`, `src/profiles.rs:211` (unix perms), `src/main.rs:327/504/1506/1642`,
  `src/view.rs:168/323/362/458`
- Browser support (as of late 2026): WebGPU — Chrome/Edge 113+, Safari 26+ (Sep 2025),
  Firefox 141+ on Windows and 145+/147+ on Apple-silicon macOS, **Linux still nightly/pref**
  (so ship the WebGL2 fallback); JSPI — Chrome 137+, Firefox 153+ (Jul 2026), Safari 27+
  (Sep 2026) (<https://web-platform-dx.github.io/web-features-explorer/features/wasm-jspi>).
