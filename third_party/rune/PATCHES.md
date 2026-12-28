# Local Rune patches for Splice

Splice pins Rune at **`2d290c880c392249b4452c8865fdda2c8ea63514`** (`anomalyco/rune`). This directory
holds local, **not-upstreamed** patches to six Rune crates (split out of the older `rune`,
`rune-render` and `rune-media` crates upstream): HDR (EDR) video output on macOS keeps the
display's real EDR headroom instead of tone-mapping everything to 1.0, and keeps that EDR output
when the wide-color window blends in gamma-encoded sRGB (`WideColorBlend::Srgb`) instead of linear
light. The others cover image uploads, accessibility probes, frame pacing, grid motion, macOS cursor
re-entry and serialized native full-screen transitions.

Upstream now provides `Renderer::set_edr_headroom` and forwards the window's headroom in its main
window render path (`rune-host/src/window/host/render/prepare.rs`, added in Rune's commit
`c8e713a3f`), so the renderer-side headroom plumbing from the old `0001` patch is upstream and was
dropped. The remaining `0001` patch forwards that headroom on the other renderer paths Splice uses
(offscreen snapshots, overlays/web GPU preparation, hot reload and headless tooling).

## What is vendored

Only the crates Splice modifies are copied from the pinned checkout:

- `crates/rune-host/` — forwards the runtime's current EDR headroom (`Cx::edr_headroom()` /
  `RuntimeCore::edr_headroom()`) to the renderer on the shared offscreen/overlay/web GPU surface
  preparation hook (`render/runtime_hooks.rs`). The main window path already does this upstream in
  `window/host/render/prepare.rs`. It also caches the VoiceOver / Switch Control probe (`0004`) and paces windows on a
  secondary high-refresh display with a `CVDisplayLink` bound to that display, logging each
  display-link binding (`0005`), and gives each produced frame a CPU deadline (`0006`).
- `crates/rune-devtools/` — forwards the headroom before `prepare_surfaces` in hot reload and
  headless snapshot rendering, and gives `--realtime` headless frames their deadline (`0006`).
- `crates/rune-render-core/` — makes new image atlas pages ready-zeroed off the UI thread
  (`upload/spare_page.rs`, patch `0003`), and keeps the display's EDR headroom for floating-point targets in
  sRGB-encoded blend mode (`upload/surfaces.rs`, where upstream currently clamps `srgb_blend`
  targets to `1.0`).
- `crates/rune-media-surface/` — keeps the headroom for floating-point targets in sRGB blend mode
  (`native_surface/hdr.rs`, `pipeline.rs` docs) and encodes PQ/HLG video through the unclamped
extended sRGB transfer curve in `native_surface/video.wgsl`, so HDR stays EDR on Rune's
  `ExtendedSrgb` wide-color surface.
- `crates/rune-runtime/` — springs a virtual grid's cells to their new places when its keys are
  replaced (`runtime/motion/cell_moves.rs`, patch `0007`).
- `crates/rune-window/` — posts internal failure notifications from AppKit's
  `windowDidFailToEnterFullScreen:` / `windowDidFailToExitFullScreen:` delegate callbacks, keeps
  a full-screen wish requested during a transition instead of dropping it on failure, and retries
  a cached full-screen request when AppKit's style mask disagrees and no transition is running
  (patch `0009`).

Because Rune's manifests refer to workspace path dependencies, this tree also contains:

- `Cargo.toml` — a minimal workspace manifest (edition/license/lints and the pinned
  `workspace.dependencies`, mirrored from Rune's `2d290c88` root manifest), with every unmodified
  Rune crate still pointing at the pinned git rev and only the six vendored crates pointing at the
  local `crates/` copies.
- `LICENSE` — Rune's MIT licence, copied from the checkout root.

`Cargo.toml` at the Splice repository root applies Cargo's `[patch."https://github.com/anomalyco/rune"]`
for just `rune-host`, `rune-devtools`, `rune-render-core`, `rune-media-surface`,
`rune-runtime` and `rune-window`; Cargo.lock records those six as path sources, while every other
Rune crate still resolves from the git REV `2d290c88`. Rune no longer ships vendored `wgpu-hal`, `naga`, `winit`, `sctk-adwaita` or
`parley_engine` patches, so the root manifest no longer has `[patch.crates-io]` entries.

## 0001-edr-headroom.patch

Generated from a pristine `2d290c88` checkout with `diff -ru`:

```
a/third_party/rune/crates/...  (2d290c88)
b/third_party/rune/crates/...  (this tree)
```

It calls `Renderer::set_edr_headroom(rt.edr_headroom().current)` before `prepare_surfaces` on the
remaining paths: the host's `prepare_gpu_surfaces` hook (offscreen, overlays, compositor, web GPU),
and `rune-devtools`' hot-reload and headless snapshot renderers. This preserves the coverage of the
original `0001` patch after upstream added the main window forwarding and
`Renderer::set_edr_headroom`.

## 0002-video-edr-srgb-blend.patch

Generated from a pristine `2d290c88` checkout with `diff -ru` (`a/.../crates/rune-media-surface` and
`rune-render-core` are `2d290c88`, `b/...` is this tree). Splice asks Rune for
`App::wide_color(true)` with `wide_color_blend(WideColorBlend::Srgb)` so SDR UI text, rings and
shadows composite in gamma-encoded sRGB as OpenCode does while the window stays `Rgba16Float` with
EDR enabled for HDR video. Rune's video path previously forced `edr_headroom = 1.0` and clamped its
sRGB encode to `[0, 1]` whenever `srgb_blend` was true. The patch:

1. **`rune-media-surface/src/native_surface/hdr.rs`** and
   **`rune-render-core/src/upload/surfaces.rs`**: keep the display's `edr_headroom` in
   `effective_headroom` / `edr_headroom_for_target` for floating-point targets in both blend modes,
   not only `!srgb_blend` targets (upstream's `c8e713a3f` reworked this and explicitly clamps
   sRGB-blended float targets; this patch keeps the old Splice behavior). Updates the related
   `pipeline.rs` doc comments.
2. **`rune-media-surface/src/native_surface/video.wgsl`**: adds the sign-preserving extended sRGB
   encode (`rune_core::color::extended_srgb_encode`) and uses it for the transfer modes that write
   sRGB-encoded output, preserving EDR values above 1.0 and wide-gamut negative channels on the
   `ExtendedSrgb` layer. Because the patched WGSL no longer matches Rune's precompiled native
   shader archive, `pipeline/build.rs` also calls `rune_media_surface::register_wgsl_compiler()`
   before compiling the video pipeline (a no-op when `wgsl-compiler` is disabled).

## 0003-spare-image-page.patch

Generated from a pristine `2d290c88` checkout with `diff -ruN` (`rune-render-core` only). A new
shared-storage image atlas page (`Renderer::image_texture`, 1024 × 1024 in practice) is zero-filled
on the CPU through the driver's texture swizzle (`rune_gpu::init_shared_texture_zero`), which took
1–5 ms on the UI thread on the frame that first needed the page — during scrolls and page
transitions. The patch adds `upload/spare_page.rs`: `Uploads::spare_page` keeps one page of the
last created size ready, made and zeroed on a short-lived background thread, and
`upload/images.rs` takes new (not grown) pages from it. The page is the same texture in the same
state, so nothing drawn changes; non-shared backends and wasm make the page inline as before.
Measured headless on the real library browse: new-page cost on the frame 1.2–5 ms → 0.02–0.12 ms.

## 0004-workspace-at-cache.patch

Generated from a pristine `2d290c88` checkout with `diff -ruN` (`rune-host` only). While
accessibility is active (any AX client such as VoiceOver, Voice Control, a window manager or a
launcher), every accessibility turn — once per drawn frame — asked
`NSWorkspace.isVoiceOverEnabled` / `isSwitchControlEnabled`, which read the accessibility
defaults domain through `NSUserDefaults` each time (about 1% of UI-thread time in a live
browse profile). `a11y_host/macos/app.rs` now caches the answer and refreshes it from a
process-lifetime KVO observer on both `NSWorkspace` properties (documented as key-value
observable) and from `NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification`; a change
also re-evaluates deferred deactivation as that notification does. Until the observer is
installed (off the main thread, or if registration fails) every call probes as before.

## 0005-secondary-display-pacing.patch

Generated from a pristine `2d290c88` checkout with `diff -ruN` (`rune-host` only). Replaces an
earlier 0005 (`0005-screen-display-link.patch`) that rebuilt the window's `CADisplayLink` from
its `NSScreen` on screen changes and did not help.

**Symptom.** With a 60 Hz external monitor as the primary (menu bar) display and a built-in
120 Hz ProMotion panel beside it, a window on the built-in panel animated at 60 Hz; with the
built-in panel primary it ran at 120 Hz. Same in Splice 0.8.0, so not a regression.

**Why the earlier 0005 didn't fix it.** Rune already reaches `DisplayLink::apply_display` /
`rebuild` on every move, resize, scale and screen change (`WindowEvent::Moved` etc.,
`NSWindowDidChangeScreenNotification`, `NSApplicationDidChangeScreenParametersNotification`),
so retargeting was not what was missing. The clock was the problem: on macOS 14+ every window
is paced by a `CADisplayLink`, and from what we saw a window's `CADisplayLink` on a secondary
high-refresh screen is delivered at the primary display's 60 Hz cadence. Which object made the
link (view, window or `NSScreen`) and the 120 Hz `preferredFrameRateRange` vote make no
difference, and it keeps reporting the panel's 8.33 ms `duration`. Rune's own ProMotion
watchdog exists for this signature (callbacks at 60 Hz while `duration` says 8.33 ms); its
remedy, rebuilding the `CADisplayLink`, can't lift a persistent cap. The measurement behind
the earlier 0005 used display links with no window, and without a window every link (screen
`CADisplayLink` or `CVDisplayLink`, any activation policy) ticks at 8.33 ms on the built-in
panel. That is why it saw nothing wrong. A `CVDisplayLink` made with
`CVDisplayLinkCreateWithActiveCGDisplays` and bound with `CVDisplayLinkSetCurrentCGDisplay`
ticks at that display's own vsync: 8.33 ms with `videoRefreshPeriod` 8.33 ms on the built-in
panel, 16.67 ms on the external, and it retargets both ways on the fly.

**Change.**

- `platform/display_link/mod.rs`: `choose_clock` picks each window's clock from its screen
  (`pacing_screen`: `CGDirectDisplayID`, `NSScreen.maximumFramesPerSecond`,
  `CGMainDisplayID()`, `CGDisplayIsBuiltin`). A screen faster than 60.5 Hz that isn't the
  primary display gets a `CVDisplayLink` bound to it (Rune's existing macOS 12–13 backend with
  its `PromotionHint` sidecar vote); every other screen keeps the view `CADisplayLink`. A window
  on no screen keeps its current clock.
- `DisplayLink::new` and `rebuild_inner` create the backend for that choice, and
  `apply_display` rebuilds when a move, screen change or display reconfiguration makes the
  window want the other clock. Plugging or unplugging a display or changing the primary marks
  the link stale and rebuilds it through the same path. A `CVDisplayLink` moving between two
  displays that both want it is retargeted in place by the existing `apply_cv_display`. The
  HUD's refresh rate (`DisplayLink::refresh_hz`, from the tick's period) then comes from the
  bound display's `videoRefreshPeriod`.
- Safety net (`note_watchdog_rebuild`, called from `slots.rs` before a watchdog rebuild): when
  the ProMotion watchdog rebuilds a `CADisplayLink` on a high-refresh display twice in a row, that
  display is paced by a `CVDisplayLink` from then on (`ClockChoice::WatchdogCapped`), in case
  the same cap ever shows up on a primary display.
- `display_link_log.rs` (new, `rune_host::display_link_log`): every (re)binding records the
  display, whether it is built-in and primary, its maximum rate, the clock and why, and the
  nominal period. After 48 back-to-back paced frames it records the median display-link target
  spacing and the median Metal presentation-time spacing (on glass). The latest binding is always
  kept, with a generation counter. Each record goes to stderr only while enabled
  (`set_enabled`, which Splice's performance HUD turns on while shown, or
  `RUNE_DISPLAY_LINK_LOG=1`). Splice's HUD shows the latest one as a line such as
  `CV · built-in · 8.33 ms`.

## 0006-frame-work-interval.patch

Generated from a pristine `2d290c88` checkout with `diff -ruN` (`rune-host` and `rune-devtools`).

**Symptom.** A UI that works for 1–2 ms every 8.33 ms and sleeps in between looks like a light
load, so macOS keeps the CPU clocked down and the same frame takes several times longer. On an
M4 Max the input frame of opening or closing a detail page needs 1.7 ms of CPU when frames run
back to back but took 8–11 ms at real-time pace. User-interactive QoS made no difference.

**Change.** `frame/work_interval.rs` (new) tells the CPU performance controller about the
deadline with an `os_workgroup` interval. The only public way to create one is AudioToolbox's
`AudioWorkIntervalCreate`, which Apple documents for real-time audio threads; using it for a
render loop is outside that documentation, but only calls public API. The frame thread joins the
workgroup on its first produced frame. `host_step::run` opens an interval once its gate has
decided to produce a frame, with the deadline one display refresh later
(`FrameHost::frame_period`), and finishes it on every way out. If creating, joining or starting
fails, frames run as before. Hosts opt in through `frame_period`: the main window (from
`display_hz`) and headless `--realtime` runs do; virtual-clock captures, overlays and CPU-first
windows don't. Compiled only on macOS.

An idle app produces no frame, so it opens no interval and gets no extra wakeup. Only the UI
thread joins; the image workers aren't tied to one frame's deadline.

**Measured** headless on an M4 Max, same binary with the interval off / on:

- 30 Open/Back cycles: frames over 8.33 ms 59–75 → 1–2 a run; input-frame CPU p50 about 9.9 → 4.1 ms.
- Browse script, cold / warm: 19 / 15 → 1 / 1 frames over 8.33 ms.
- Idle for 60 s after drawing: 67 wakeups, about 17 ms CPU either way.
- Energy while animating non-stop for 70 s: about 2.2 → 5.6 J (roughly +50 mW), the cost of the
  higher clock.
- Captured frames are the same within the ±1/255 GPU noise of two identical runs.

## 0007-virtual-grid-moves.patch

Generated from a pristine `2d290c88` checkout with `diff -ruN` (`rune-runtime` only).

**Symptom.** Sorting or filtering the library shuffled the cards to their new places while the grid
mounted every card (Splice 0.8.0). Once the grid was virtualized the cards jumped: Rune snaps the
cells of a virtual grid, and its scroll anchoring moved the scroll offset to follow one card that
stayed, so neither the new top of the list nor the leaving cards' exits were in view.

**Change.** For virtual grids whose cells opt in with Rune's existing `El::reflow_motion`
(`motion/cell_moves.rs`, new; no new API):

- Each commit records the grid's keys and where they were. When a later commit replaces the keys, a
  cell that mounts springs from its old place, though that place wasn't mounted.
- A cell whose way to a place outside the window crosses the viewport, or that is still gliding, is
  mounted there out of flow (`VirtualList::pinned_headers`) until the glides settle; then one
  commit drops it. Pinned rows of a grid now keep their cell's width and column.
- A cell whose way never crosses the viewport lands at once, by the rule a grid with every cell
  mounted already follows (`unseen_presence.rs`), which now counts an unmounted old place.
- These grids keep their scroll offset when the keys change instead of anchoring to a cell.

Scrolling, new row heights, appended rows and reduced motion start no glide. Other lists and grids
behave as before.

**Measured** headless against Splice 0.8.0: the same card positions and opacity on every frame of
the traced sorts, filters, clears, emptied grids and changes while scrolled, plain and with reduced
motion. Exception: with three sorts overlapping within 0.4 s, two cards differ by up to 2.7 pt for
8 frames. Mounted cards during a change: 100–900 in 0.8.0, 30–47 here.

## 0008-cursor-reentry.patch

Generated from the 0001–0007-patched tree with `diff -ruN` (`rune-host` and `rune-runtime`;
applies after 0007).

**Symptom.** In a full-screen player whose controls are hidden (`El::cursor(Cursor::Hidden)`),
three-finger swiping to another Space shows the cursor there; swiping back to the player with the
pointer unmoved leaves the controls hidden but the cursor visible until the mouse moves. The same
happened after Mission Control, Cmd-Tab/another app, display wake and full-screen transitions.

**Cause.** On macOS `Cursor::Hidden` is a transparent cursor rect installed through winit's
`set_cursor` and cached in `OsCursor::applied`. While the window is away the system shows its
normal cursor on the other Space/app and may reset the window's cursor; no mouse-move or
pointer-enter arrives when returning without moving the pointer. If a `CursorLeft` did arrive,
`rt.pointer()` is `None` too, so `OsCursor::apply` sees a cached `(true, Hidden)` or an inactive
host and never sets the hidden cursor again. The macOS active-Space observer only ran when an app
installed `on_active_space`, and no host re-synced focus/pointer/uncover/display-wake state.

**Change.**

- macOS `ActiveSpaceWatch` now always runs for live windows and also observes
  `NSApplicationDidBecomeActiveNotification` and display sleep/wake notifications; a new
  `WakeEvent::CursorResync` wakes live hosts without a timer or redraw.
- `Host::resync_macos_cursor_in_turn` reads AppKit's live state: app active, key window,
  `isOnActiveSpace`, `isVisible`, pointer in the content view, and
  `+[NSWindow windowNumberAtPoint:belowWindowWithWindowNumber:0]` equal to this window. It updates
  only `RuntimeCore::sync_pointer_position_quiet` (no hover handler, frame dirty or wake) and calls
  `Win::apply_cursor_core_resynced`. Triggered on active-Space change, app activation/display wake,
  focus/unfocus, occlusion covered/uncovered, pointer entry and macOS geometry events; the
  existing live-resize deferral guard still applies.
- `OsCursor::apply_reentry` bypasses the `(active, cursor)` cache and, when the app is focused and
  the window is actually under the pointer, sets the resolved `NSCursor` directly
  (`NSCursor.set`, never hide/unhide). Hidden and image cursors still go through the existing
  cursor-rect/image paths, and direct `set` is skipped on a titled resizable window's outer resize
  border. When the window is not the focused front window under the pointer, the host applies the
  inactive/default cursor only to its own window and never touches the system cursor, so other
  Spaces, apps and displays keep their visible normal cursor.

## 0009-fullscreen-transitions.patch

Generated from the 0001–0008-patched tree (`90b5d83`'s `rune-host` and pristine `rune-window`
at `2d290c88`) with `diff -ruN`; applies after 0008.

**Symptom.** A Splice player could get stuck in a "hybrid" full screen: the window was windowed
with visible traffic lights overlapping player chrome (titlebar inset 0), the controls hidden, and
input ignored until quit. The same state could follow an interrupted native transition (display
sleep/wake, display unplug, sheet, minimized window or another Space ignoring a request), or a
rapid exit/enter overlap. Splice also kept its own optimistic `Playing.full_screen` flag that
diverged from the real window on failed/external transitions.

**Cause and change.**

- **Rune host full-screen watch (`rune-host/window/chrome/full_screen.rs`, `mac.rs`).** Add
  `FailEnter`/`FailExit` events. A transition is settled only by AppKit's matching `Did*` or
  failure callback: a `DidExit` arriving out of order after a new `WillEnter` (or the reverse)
  is ignored rather than resetting the new transition, and live `Sync` flags never change state
  or settle an in-flight request. AppKit has no public notification names for its failed-transition
  delegate methods, so `rune-window` posts internal
  `RuneWindowDidFailToEnterFullScreenNotification` /
  `RuneWindowDidFailToExitFullScreenNotification` notifications after calling its delegate update.
  A failed enter returns to `Windowed`; a failed/refused exit returns to `FullScreen`.
- **One serialized wish, never cleared by live flags (`full_screen.rs`, `mac.rs`,
  `surface/win.rs`, `host/lifecycle.rs`).** `Wish` records the latest requested state and the
  in-flight target, confirmed only by `Will*`. While a request is issued or AppKit is animating,
  later requests update only the wish and are dispatched after the matching callback settles.
  A failed/abandoned transition folds the wish back to the real window state instead of retrying
  in a loop, while a queued opposing wish is dispatched once after a successful transition.
  A dispatched request whose `Will*` never arrives (AppKit silently ignored it for a sheet,
  minimized window or another Space) stays issued until a generous 2 s stale timeout on a real
  event; if the window is still settled in its actual state, the request is cancelled (if the
  wish returned to actual) or queued to be sent again. A transition whose completion callback
  never arrives is reconciled after a generous 6 s stale timeout on real events only (paint/sync,
  request, wake or screen change), adopting the live AppKit style mask for Rune's software state
  and never resizing or forcing the window. The limits are >3.5× the observed healthy `Did*`
  latency (0.55–1.65 s in the 100-cycle soak logs); a settled FSM/live-style mismatch persisting
  1 s is similarly reconciled.
- **Transition look/motion stays on 0.8.3's path** in this patch, including its main-thread stall
  in the synchronous resize draw, which `0010` fixes.
- **Traffic lights restored to 0.8.3's timing (`traffic_lights.rs`, `window/chrome.rs`).**
  Placement and visibility mutations are not suspended during transitions. `place_in` and
  `set_hidden` skip buttons whose window is not the main `NSWindow` (during full-screen exit the
  standard buttons can still belong to AppKit's detached full-screen titlebar window).
- **rune-window (`macos/window_delegate.rs`, `macos/fullscreen.rs`).** Preserve
  `target_fullscreen` across `on_did_fail_enter_fullscreen` /
  `on_did_fail_exit_fullscreen` and apply it after the callback returns instead of clearing the
  latest wish. Mark the transition active and its direction as soon as `toggleFullScreen:` is
  sent, so a request arriving between AppKit's flag change and `Did*` is stored rather than
  overwriting the cached fullscreen state or toggling re-entrantly. Apply any pending target via
  a deferred main-run-loop callback after `Did*`/failure (so AppKit's notification order remains
  `DidExit` then `WillEnter`), ignoring opposite-direction stale completions. If AppKit ignores
  a toggle, no `Will*` arrives within a 1 s grace and a later request starts a fresh toggle
  instead of queueing behind it forever. `set_fullscreen_inner` also retries a cached request
  whose style mask disagrees when no transition is active.
- **Diagnostics.** `SPLICE_DEBUG` is read once into a `OnceLock` instead of on every
  `debug_log` call; full-screen logs include callback acceptance, wish state, ignored/stale
  retries and recovery events. Every full-screen request is tagged with its source
  (`player-button`, `player-double-click`, `key`, `escape`, `stop`, `hook` from Splice;
  `native-control`, `retry`, `recovery`, `deferred-target` from the Rune host/rune-window).
  The new `rune-host/build.rs` emits a `splice_dev` cfg only when `SPLICE_EDITION=dev`, and the
  Rune host window-event path logs key/mouse events **only in those dev builds while
  `SPLICE_FS_SOAK` is set** (read once; `SPLICE_DEBUG` alone never enables input logging).
  Key names are limited to Escape, F, Ctrl-Cmd-F and Space; every other key is `other key` with
  no character, logical/physical code or scancode; mouse buttons are named Left/Right/Middle/
  Back/Forward/other mouse. The soak script keeps every `splice: fs` line in its report.

## 0010-fullscreen-presenting.patch

Applies after 0009.

**Symptom.** Entering or leaving full screen during playback froze the app for about a second, and
after leaving, the window could keep one frame for 9–32 s. The stall was in 0.8.3 too.

**Cause of the stall.** AppKit orders the real window out while it animates a snapshot, though
`isVisible` and `occlusionState` still read visible, and WindowServer returns no drawable of an
ordered-out window. Frames kept being presented until then, so every drawable was queued when
AppKit resized the window. The synchronous resize draw then sat in `nextDrawable` for its whole
documented one-second timeout, on the main thread. The long freeze after it is most likely frames
presented from Metal's worker threads into an implicit `CATransaction` nothing commits (Core
Animation logged "deleted thread with uncommitted CATransaction" as the picture came back);
that part was seen in a harness, not proven in the app.

**Change** (`chrome/full_screen.rs` `Hold`, `chrome/mac.rs` `PresentHold`,
`host/full_screen_present.rs`):

- A request waits for the frames already presented to reach the display (their presented handlers;
  checked on display ticks, at most 100 ms) before `toggleFullScreen:` is sent. Nothing new is
  presented from there until AppKit's resize.
- The resize draws only into a drawable known free (`maximumDrawableCount` less the one on the
  display less those whose presented handler hasn't run). With all earlier frames landed it draws
  in AppKit's transaction as before; with one still on its way it draws without a transaction, so
  `presentsWithTransaction` never turns on under a frame in flight; with none free it waits.
- Later frames of the transition, and those of the first 250 ms after it, take only free drawables.
  A frame held back leaves no cover and no backoff.
- Every end of a transition (`Did*`, failure, stale recovery) runs one resume: stale covers, backoff
  and a hidden drawable are cleared, the display link is rebuilt for the window's Space, a missed
  resize is applied, and a full frame is requested.
- Dev builds only (`splice_dev`): `rune_host::fs_probe` records each drawable's size and
  `presentedTime` for the soak test, and can model a window whose drawables are held.

Zoom, live edge dragging and other resizes are unchanged.

## Refreshing when bumping Rune

1. Update the git rev in `Cargo.toml` (root, `crates/splice-core/Cargo.toml`), the
   `[patch]` URLs stay the same.
2. Re-copy the pristine crates from the Cargo checkout into `crates/` (the six crates above),
   then re-apply the patches from the repository root:
   `patch -p1 < third_party/rune/patches/0001-edr-headroom.patch` and
   `patch -p1 < third_party/rune/patches/0002-video-edr-srgb-blend.patch` and
   `patch -p1 < third_party/rune/patches/0003-spare-image-page.patch` and
   `patch -p1 < third_party/rune/patches/0004-workspace-at-cache.patch` and
   `patch -p1 < third_party/rune/patches/0005-secondary-display-pacing.patch` and
   `patch -p1 < third_party/rune/patches/0006-frame-work-interval.patch` and
   `patch -p1 < third_party/rune/patches/0007-virtual-grid-moves.patch` and
   `patch -p1 < third_party/rune/patches/0008-cursor-reentry.patch` and
   `patch -p1 < third_party/rune/patches/0009-fullscreen-transitions.patch` and
   `patch -p1 < third_party/rune/patches/0010-fullscreen-presenting.patch`
3. Regenerate `third_party/rune/Cargo.toml` (and the mirrored `[workspace.dependencies]` in the
   root `Cargo.toml`) from Rune's root `[workspace.dependencies]` and lints, replacing unmodified
   `path = "crates/..."` entries with the pinned git rev.
4. Update `RUNE_REV` and the vendored-crates note in `scripts/notices.py`, and the checkout rev
   path in `scripts/web-build.sh`; regenerate patches with `diff -ru` against the pristine checkout
   and run `python3 scripts/notices.py` / `cargo check --lib`.
