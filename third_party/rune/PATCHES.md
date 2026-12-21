# Local Rune patches for Splice

Splice pins Rune at **`2d290c880c392249b4452c8865fdda2c8ea63514`** (`anomalyco/rune`). This directory
holds local, **not-upstreamed** patches to four Rune crates (split out of the older `rune`,
`rune-render` and `rune-media` crates upstream): HDR (EDR) video output on macOS keeps the
display's real EDR headroom instead of tone-mapping everything to 1.0, and keeps that EDR output
when the wide-color window blends in gamma-encoded sRGB (`WideColorBlend::Srgb`) instead of linear
light.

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
  `window/host/render/prepare.rs`. It also caches the VoiceOver / Switch Control probe (`0004`) and paces each window on its own
  screen's display link (`0005`).
- `crates/rune-devtools/` — forwards the headroom before `prepare_surfaces` in hot reload and
  headless snapshot rendering.
- `crates/rune-render-core/` — makes new image atlas pages ready-zeroed off the UI thread
  (`upload/spare_page.rs`, patch `0003`), and keeps the display's EDR headroom for floating-point targets in
  sRGB-encoded blend mode (`upload/surfaces.rs`, where upstream currently clamps `srgb_blend`
  targets to `1.0`).
- `crates/rune-media-surface/` — keeps the headroom for floating-point targets in sRGB blend mode
  (`native_surface/hdr.rs`, `pipeline.rs` docs) and encodes PQ/HLG video through the unclamped
extended sRGB transfer curve in `native_surface/video.wgsl`, so HDR stays EDR on Rune's
  `ExtendedSrgb` wide-color surface.

Because Rune's manifests refer to workspace path dependencies, this tree also contains:

- `Cargo.toml` — a minimal workspace manifest (edition/license/lints and the pinned
  `workspace.dependencies`, mirrored from Rune's `2d290c88` root manifest), with every unmodified
  Rune crate still pointing at the pinned git rev and only the four vendored crates pointing at the
  local `crates/` copies.
- `LICENSE` — Rune's MIT licence, copied from the checkout root.

`Cargo.toml` at the Splice repository root applies Cargo's `[patch."https://github.com/anomalyco/rune"]`
for just `rune-host`, `rune-devtools`, `rune-render-core` and `rune-media-surface`; Cargo.lock
records those four as path sources, while every other Rune crate still resolves from the git REV
`2d290c88`. Rune no longer ships vendored `wgpu-hal`, `naga`, `winit`, `sctk-adwaita` or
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

## 0005-screen-display-link.patch

Generated from a pristine `2d290c88` checkout with `diff -ruN` (`rune-host` only). On macOS 14+
Rune paces each window with a `CADisplayLink` from its content view
(`-[NSView displayLinkWithTarget:selector:]`), made when the window is created (before it is
shown or placed on its screen) and never rebuilt or retargeted when the window's screen
changes: `DisplayLink::apply_display` only retargets the macOS 12–13 `CVDisplayLink`
fallback and rebuilds a `CADisplayLink` only when the content view itself changes. With a
60 Hz external monitor as the main display, a window on the built-in 120 Hz ProMotion panel
animated at 60 Hz; it reached 120 Hz only when the built-in panel was the main display. The
same holds for Splice 0.8.0 (Rune `d81a070`), so this is not a regression. Measured with a
display link per `NSScreen` and that arrangement: the built-in screen's link ticks every
8.33 ms although it isn't the main display, the external one's every 16.67 ms.

`platform/promotion/native.rs`: `CaDisplayLink::new` makes the link from the window's current
`NSScreen` (`-[NSScreen displayLinkWithTarget:selector:]`) and records its
`CGDirectDisplayID`, falling back to the view's link when the window has no screen yet;
`CaDisplayLink::screen_mismatch` reports a window now on another screen (or a fallback link
whose window has a screen now). `platform/display_link/backend.rs`: `ca_view_mismatch` includes
it, so `DisplayLink::apply_display` — run on window moves, resizes, scale and screen changes,
the first frame and uncover — rebuilds the link for the current screen, which also re-reads the
period and the ProMotion vote. Display reconfiguration (plug, unplug, rearrange) already marks the
link stale and rebuilds it.

## Refreshing when bumping Rune

1. Update the git rev in `Cargo.toml` (root, `crates/splice-core/Cargo.toml`), the
   `[patch]` URLs stay the same.
2. Re-copy the pristine crates from the Cargo checkout into `crates/` (the four crates above),
   then re-apply the patches from the repository root:
   `patch -p1 < third_party/rune/patches/0001-edr-headroom.patch` and
   `patch -p1 < third_party/rune/patches/0002-video-edr-srgb-blend.patch` and
   `patch -p1 < third_party/rune/patches/0003-spare-image-page.patch` and
   `patch -p1 < third_party/rune/patches/0004-workspace-at-cache.patch` and
   `patch -p1 < third_party/rune/patches/0005-screen-display-link.patch`
3. Regenerate `third_party/rune/Cargo.toml` (and the mirrored `[workspace.dependencies]` in the
   root `Cargo.toml`) from Rune's root `[workspace.dependencies]` and lints, replacing unmodified
   `path = "crates/..."` entries with the pinned git rev.
4. Update `RUNE_REV` and the vendored-crates note in `scripts/notices.py`, and the checkout rev
   path in `scripts/web-build.sh`; regenerate patches with `diff -ru` against the pristine checkout
   and run `python3 scripts/notices.py` / `cargo check --lib`.
