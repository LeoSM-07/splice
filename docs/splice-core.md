# splice-core: shared Rust core + UniFFI Swift package

`splice-core` is the UI-free Rust core that powers the Rune desktop/web/iOS editions and the
native Apple apps (iOS now, tvOS next). `splice-ffi` is a thin UniFFI 0.33 facade that exposes
browse, auth, image and playback APIs to Swift. The generated Swift package lives at
`apple/SpliceCore/`.

## Layout

```
crates/splice-core/          # rlib; no Rune UI dependency (rune-core only on wasm, for JSPI tasks)
  src/api.rs                 # Jellyfin client, DTOs, PlaybackInfo, device profiles (Desktop/Browser/AppleMobile/AppleTv)
  src/http.rs, http_web.rs   # ureq on native, fetched-on-rune-task fiber on wasm
  src/store.rs, cache.rs     # persisted blobs / API cache / image blob cache under an injected root
  src/config.rs, paths.rs    # host-injected app name + storage root
  src/profiles.rs            # profiles/servers model + profiles.json persistence
  src/labs.rs                # feature flags data model
  src/filters.rs             # library filter/sort model + query planner/executor
  src/hints.rs               # server-capability detection + cached hints (trickplay/skip/reporting/subtitles)
  src/images.rs              # image bytes cache + BlurHash -> RGBA decode
  src/watch_stats.rs         # local session recorder, Jellyfin history/plugin fetch, stats computation
  src/series_prefs.rs        # per-show audio/subtitle/speed/recap preferences
  src/player_api.rs          # meta (chapters/trickplay), series queue, favorite toggle, transcode labels
  src/player_state.rs        # shared player snapshot/data types
  src/skip_segments.rs       # media segment fetch/parse + Skip state machine (intro/recap/credits/Up Next)
  src/trickplay.rs           # trickplay sheet/chapter metadata + URLs
  src/sleep_timer.rs         # sleep-timer state machine
  src/watch_together/        # Watch Together (SyncPlay) engine, clock sync, protocol, transport, harness example
  src/playback_session.rs    # UI-free AVKit-style session: prepare, reports, skip, track picks, next-up
  src/servers.rs             # Reach model + reachability probe
crates/splice-ffi/           # UniFFI facade (cdylib/staticlib/rlib) + uniffi-bindgen-swift bin
apple/SpliceCore/            # Swift package: Package.swift + generated SpliceCore.swift
scripts/build-apple-core.sh  # builds staticlibs, generates bindings, creates XCFramework
```

The Rune app re-exports the moved modules at their old `crate::…` paths, so the existing
desktop/web/iOS code and behaviour are unchanged. Downloads and smart downloads stay in the
Rune app intentionally: the new iOS app will not ship local downloads, and the desktop engine is
tightly coupled to the desktop UI/filesystem watcher. `Prefs` remains in the desktop/web player
modules for now because the web and desktop quality tables/labels differ; the FFI exposes the
shared playback flags through `defaultPlaybackOptions()` and `PlaybackOptionsRecord`.

## What stays in the Rune app

- Views, styling, Rune widgets, mpv/libmpv playback (`src/mpv`, `src/playback.rs`), web player
  JS bridge (`src/playback_web.rs`), `now_playing`/PiP/update/changelog UI, editions/notices.
- `src/playback_ios.rs` is now a thin AVKit adapter over `splice_core::playback_session`.
- `src/filters.rs`, `src/settings.rs`, `src/watch_stats.rs`, `src/subtitle_search.rs`, etc. keep
  only Rune widgets/`State` orchestration over the core APIs.
- Storage root injection: the Rune shell keeps its existing support-directory migration/dev
  seeding in `src/paths.rs` and injects the resolved path + `APP_NAME` into the core at startup.
  Core never hardcodes the macOS Rune directories; standalone tools can use `SPLICE_HOME` or the
  injected root.

## Building the Swift package (XCFramework)

Requirements: Xcode with iOS/tvOS SDKs, Rust toolchain 1.99.1 with `aarch64-apple-ios`,
`aarch64-apple-ios-sim` (and `aarch64-apple-tvos`, `aarch64-apple-tvos-sim` for tvOS), and the
toolchain's `uniffi` deps fetched by Cargo.

```sh
scripts/build-apple-core.sh               # release; builds iOS + tvOS when available
PROFILE=dev scripts/build-apple-core.sh   # faster debug staticlibs
NO_TVOS=1 scripts/build-apple-core.sh     # iOS slices only
```

It builds `splice-ffi` as a staticlib for each target, generates Swift/header/modulemap with the
UniFFI 0.33 `uniffi-bindgen-swift` tool, copies `SpliceCore.swift` into
`apple/SpliceCore/Sources/SpliceCore/`, creates
`apple/SpliceCore/SpliceCoreFFI.xcframework` (ios-arm64, ios-arm64-simulator, tvos-arm64,
tvos-arm64-simulator when present), and typechecks the generated Swift. The XCFramework is
gitignored; the generated Swift source and `Package.swift` are committed.

Xcode usage: add `apple/SpliceCore` as a local Swift package and depend on the `SpliceCore`
product (iOS 17+/tvOS 17+, compiled in Swift 5 mode to match the generated bindings). The
generated module is `SpliceCore`; the C module is `SpliceCoreFFI` (bundled in the xcframework).

> Only `aarch64` simulator slices are built (all Apple Silicon Macs); Intel simulator is not
> supported. App code should wrap core calls in its own `@MainActor @Observable` model and decode
> the JSON payloads into `Codable` models.

## Threading rules

- **Every exported function/method is synchronous and may block on HTTP/IO.** Never call them on
  the main thread. Use `Task.detached` / a background serial queue for browse, image, auth,
  hints, watch stats and `PlaybackHandle.tick`/`stop`.
- `Core` and `PlaybackHandle` are thread-safe (`Mutex` inside; UniFFI marks them `Sendable`), so
  they can be shared across tasks. `PlaybackHandle.tick` is cheap when preparation is pending;
  call it every **0.5 s** from a timer/task (same cadence as the Rune iOS player).
- Background work started by the core itself (auth token revoke, playback reports, HLS transcode
  stop, watch-stats local save, playback preparation) runs on Rust OS threads and never calls
  back into Swift. Observer/events are delivered only through `tick`'s return value.
- `PlaybackHandle` preparation (`playbackStart`) returns immediately; `tick(snapshot: nil)`
  polls until `ready` (or `failed`) is non-nil.

## Error handling

Every throwing export throws `CoreError.message(String)` (Swift `CoreError` enum). Messages are
the same human-readable strings the Rune UI shows (e.g. `Wrong username or password.`,
`Couldn't reach the server (…)`, `This item has nothing to play.`). JSON decode failures in Swift
are separate `DecodingError`s; the JSON shapes mirror the serde models in `splice_core::api`,
`player_api`, `filters`, `watch_stats`.

## Core API (auth, profiles, settings)

Call `let core = Core(storageRoot: appSupportPath, appName: "Splice (iOS)")` once at launch
before any other call. `storageRoot` should be `Application Support/Splice` (or an App Group
container for Top Shelf sharing; don't put caches/tokens in the snapshot). `appName` is what
Jellyfin shows as the device name and what `PlaybackInfo` advertises.

- `core.profilesJson() -> String` — saved profiles/servers JSON
  (`{ servers: [{ url, name, active, list: [{ user_id, name, image_tag, token, device_id }] }], current }`).
- `core.activeSessionJson() -> String?` — Session JSON:
  `{ server, server_name, device_id, token, user_id, user_name, auto_play }`. Pass this JSON to
  every browse/playback call.
- `core.signIn(serverUrl:username:password:) throws -> String` — checks `/System/Info/Public`,
  authenticates, best-effort `/Users/Me` avatar/name, persists the profile as active, returns
  Session JSON. `checkServer(url:)` / `signIn(serverUrl:username:password:)` free functions do
  the stateless versions and return the same shapes (`ServerInfo { url, name }` / Session JSON).
- `core.activate(serverUrl:userId:) throws -> String` — switch active profile, returns Session JSON.
- `core.signOut(serverUrl:userId:) -> Bool` — removes locally and revokes the token in the
  background. `probeServer(url:) -> ReachFfi`, `core.removeServer`, `core.renameServer`,
  `core.setServerUrl`.
- `core.labsList() -> [LabInfo]`, `core.labsSet(id:on:) throws -> [LabInfo]` — `LabInfo { id,
  title, description, available, enabled }`. Native availability: Up Next (`up-next`) and Watch
  Stats (`watch-stats`) are available; Smart Downloads/Subtitle Search are not exposed.
  Recaps & previews is now an ordinary playback setting (`recapMode` = `off`/`button`/`auto`),
  not a lab.
- `core.cachedHints(sessionJson:) -> HintsRecord?`, `core.refreshHints(sessionJson:) throws ->
  HintsRecord` — trickplay extraction missing / media segments missing / Playback Reporting
  missing booleans and `SubtitleSetupFfi` (`ready`, `noProvider`, `noPermission`, `unknown`),
  cached per server+user in `server-hints.json`.
- `core.watchStatsJson(sessionJson:range:offline:pluginMissing:) throws -> String` — JSON with
  `watchedSeconds`, `episodes`, `movies`, `shows[]`, `genres[]`, `binge?`, `buckets[]`,
  `source`, `localCount`. `range` is `week`/`month`/`year`.
- Quick Connect is not implemented yet (manual server URL + username/password; see open issues).

## Browse API (all return JSON strings unless noted)

Free functions take `sessionJson` from `Core.signIn`/`activeSessionJson`. Item/Info/Episode/etc
JSON is the serde encoding of the Rust structs in `crates/splice-core/src/api.rs`: field names
are the Rust snake_case names (`series_id`, `image_hash`, `backdrop_hash`, ...) and
`Option<(String, String)>` fields such as `image`/`backdrop` serialize as `["id","tag"]` arrays
(or `null`). Use matching `CodingKeys` in Swift; inspect the structs for exact fields.

- `home(sessionJson:) throws -> String` — `{ rows: [{ title: "Continue Watching", items: [Item] }] }`
  (Continue Watching, Next Up, Latest rows from Jellyfin).
- `libraries(sessionJson:) throws -> String` — `[ { id, name, kind: "movies"|"tvshows" } ]`.
- `libraryPage(sessionJson:libraryJson:start:limit:) throws -> PageResult` — default sort
  (Title ascending); `PageResult { itemsJson, total }`.
- `libraryQuery(sessionJson:libraryJson:query:start:limit:) throws -> PageResult` —
  `LibraryQueryRequest { genres, decades, contentRatings, minScore, lengths, watched, favorites,
  qualities, studios, statuses, sortKey, sortDir }`. String ids: lengths
  `short|medium|long`; watched `unwatched|inprogress|watched`; qualities `4k|hd|hdr`; statuses
  `continuing|ended`; sort keys `title|date-added|release-date|rating|runtime|random`; dir
  `asc|desc`. Server-side filters use Jellyfin params/paging; client-side filters (runtime/HDR)
  and Random fetch the full filtered list through `api::library_index` and page locally.
- `libraryFilterOptions(sessionJson:libraryJson:) throws -> String` — `{ facets: { genres,
  official_ratings, years }, studios: [...] }`.
- `search(sessionJson:term:) throws -> String` — `[Item]`.
- `itemInfo(sessionJson:itemId:)`, `seasons(sessionJson:seriesId:)`,
  `episodes(sessionJson:seriesId:seasonId:)`, `similar(sessionJson:itemId:)`,
  `itemMeta(sessionJson:itemId:)` (Meta JSON with favourite/series id/chapters/trickplay),
  `setFavorite(sessionJson:itemId:favorite:)`.

## Images + BlurHash

- `itemImageUrl(sessionJson:kind:imageId:tag:width:height:quality:) throws -> String` — builds
  the Jellyfin image URL (`kind` = `Primary`, `Backdrop`, `Logo`; pass `height: 0` for width-only
  scaling; qualities 80 poster / 85 logo / 60 low placeholder).
- `imageFetch(url:) throws -> Data` — blocking fetch with the core image disk cache (root from
  `Core.storageRoot`). `imageCached(url:) -> Data?` checks cache only (instant poster reuse).
- `blurhashDecode(hash:width:height:) throws -> Data` — RGBA8888 bytes (`width*height*4`) for
  placeholder cards/hero (decode at the card's aspect, e.g. 24×24 for posters, 16:9 for heroes).
- `trimImageCache()` — run on launch/background to enforce the 400 MB LRU cap.

## Playback flow (AVPlayer)

```swift
let opts = defaultPlaybackOptions()   // saved player.json flags + remembered choices + labs
// optionally override recapMode ("off"/"button"/"auto"), autoIntro, maxBitrate/maxHeight, etc.
let handle = try playbackStart(sessionJson: s, itemId: id, title: title, subtitle: sub,
                               resume: resume, options: opts)
// Poll every 0.5 s (on a background queue) with the current AVPlayer snapshot:
let result = try handle.tick(snapshot: snapshot(time: t, duration: d, paused: p, muted: m,
                                                 volume: v, rate: r, ready: ready,
                                                 ended: ended, closed: closed, pip: pip, error: err))
```

- When `result.ready` is present: build the `AVURLAsset`/`AVPlayerItem` from `ready.url` (direct
  MP4 or HLS `TranscodingUrl`; `ready.transcode`/`playMethod` say which), set AVKit external
  metadata from `ready.title`/`ready.subtitle` and `ready.artwork` (JPEG/PNG bytes), apply
  `AVMediaSelection` when the actions ask, and use `ready.metaJson`/`queueJson`/`playbackJson` for
  chapters/trickplay/transcode info/streams.
- Execute `result.actions` in order:
  - `.seek(seconds:)` → `player.seek`
  - `.play` / `.pause`
  - `.selectAudio(index:language:title:)` / `.selectSubtitle(index:language:title:)` → match
    AVMediaSelectionGroup options by language/title and `select(...)`
  - `.disableSubtitles` → deselect legible group
  - `.clearEnded` → clear your ended flag before the next item loads
  - `.close` → dismiss the player / clear ended state
- When `result.ready` changes item (next episode), replace the player item in the same
  `AVPlayerViewController` and keep ticking; `result.loadingNext` tells you the next episode is
  preparing (no action needed; wait for the following `ready`/`failed`).
- On `result.failed`, `result.closed`, or user Done/close, call `handle.stop(snapshot:)` once
  (sends `Playing/Stopped` + stops the HLS transcoding job in the background), then dismiss.
  Progress reports (`Playing`, `Playing/Progress` on pause/unpause, seeks, every 10 s) are sent
  automatically by the core from `tick`; `Playing/Stopped` is sent by `stop` and by next-episode
  transitions.
- The core handles direct-play/transcode selection using the build target's device profile
  (`AppleMobile` for the iOS slice, `AppleTv` for tvOS: 4K HEVC Main10/HDR/DV + E-AC-3/Atmos),
  resume seek, per-show remembered audio/subtitle choices (`rememberChoices`), next-up queue
  and autoplay (`autoPlay`, `nextOnCredits`, `upNext`), and optional local watch-stat recording
  (`watchStats`).
- Skip segments: the core fetches `/MediaSegments` (with Intro Skipper fallbacks) when
  `skipEnabled`; auto-skip intro/recap emits `.seek`, credits emits the Up Next countdown; the
  player chrome reads `result.skipPrompt` (`visible`, `label`, `kind`, `countdown`,
  `countingDown`, `upNextLeft`) or calls `handle.skipPrompt(chromeVisible:)`; pressing Skip calls
  `handle.skipPromptAction(time:duration:) -> Double?` and seeks to the returned target;
  `dismissCredits()` ("Watch credits") and `keepWatching()` (stop autoplay this episode) match the
  Rune player. `fetchSkipSegments(sessionJson:itemId:duration:)` preloads segments for UI
  markers/`AVInterstitialTimeRange` on tvOS.
- Note: the core ships the `PlaybackOptionsRecord` fields; there is no in-app quality menu in
  FFI beyond setting `maxBitrate`/`maxHeight` in options (e.g. 10 Mbps 1080p = `10_000_000` /
  `Some(1080)`).

## Rune editions

- Desktop and web behaviour is intentionally untouched; module re-exports keep the old paths
  and headless scene snapshots/trees are byte-identical before/after the extraction (Home,
  Movies/Shows grids, detail pages, Play, player subtitle-search menu, Settings incl. Server ·
  Admin pages, Watch stats, What's new).
- The Rune iOS edition still compiles (fixes: iOS PiP stub + `Playing` fields used by shared
  command code) and `src/playback_ios.rs` now delegates its Jellyfin policy to
  `splice_core::playback_session`; it is intended to be frozen/replaced by the native app.

## Open issues / next steps

- Quick Connect sign-in endpoints are not implemented yet (`Core.signIn` uses username/password).
- Large DTOs cross as JSON strings (Item/Info/Playback/Meta/etc); graduate to UniFFI records if
  Swift ergonomics warrant it (the FFI layer already has typed records for sessions, actions,
  segments, hints, labs, options and page results).
- tvOS `AVContentProposal`/`AVInterstitialTimeRange`/Top Shelf snapshot are app-side work using
  the `queue`, `segments` and `skipPrompt` data; the core builds all four tvOS slices.
- `Prefs` (desktop/web `player.json` model) was left in the Rune player modules because the
  desktop/web quality tables/labels diverge; FFI exposes playback flags via
  `defaultPlaybackOptions()` and can extend with a typed prefs API later.
- Downloads/smart downloads intentionally stay in the Rune app.
