# Local Rune patches for Splice

Splice pins Rune at **`d81a070ccbb97d4352779c2a7dce3fdb587ee5d2`** (`anomalyco/rune`). This directory
holds local, **not-upstreamed** patches to three Rune crates: HDR (EDR) video output on macOS uses
the display's real EDR headroom instead of tone-mapping everything to 1.0, and keeps that EDR
output when the wide-color window blends in gamma-encoded sRGB (`WideColorBlend::Srgb`) instead
of linear light.

## What is vendored

Only the crates Splice modifies are copied from the pinned checkout:

- `crates/rune/` — forwards the window's current EDR headroom (`Cx::edr_headroom()`) to the
  renderer before native surfaces are prepared.
- `crates/rune-render/` — stores that headroom on `Renderer`/`RendererCore` and applies it to the
  `SurfaceRenderer` (`SurfaceRenderer::set_edr_headroom`) on creation and on every prepare.
- `crates/rune-media/` — keeps the display's EDR headroom for floating-point targets in
  sRGB-encoded blend mode and encodes PQ/HLG video through the unclamped extended sRGB transfer
  curve, so HDR stays EDR on Rune's `ExtendedSrgb` wide-color surface.

Because Rune's manifests refer to workspace path dependencies, this tree also contains:

- `vendor/accesskit_macos/`, `vendor/accesskit_unix/`, `vendor/accesskit_windows/`, and
  `vendor/accesskit_atspi_common/` — copied verbatim from the same rev (Rune's `crates/rune/Cargo.toml`
  points at them by relative path).
- `Cargo.toml` — a minimal workspace manifest (edition/license/lints and the pinned
  `workspace.dependencies`), with every unmodified Rune crate still pointing at the pinned git rev
  and only `rune`/`rune-render`/`rune-media` pointing at the local `crates/` copies.
- `LICENSE` — Rune's MIT licence, copied from the checkout root.

`Cargo.toml` at the Splice repository root applies Cargo's `[patch."https://github.com/anomalyco/rune"]`
for just `rune`, `rune-render` and `rune-media`; Cargo.lock records those three (and the vendored
accesskit path packages) as path sources, while every other Rune crate still resolves from the git
REV `d81a070`.

## 0001-edr-headroom.patch

Generated from a pristine `d81a070` checkout with `diff -ru`:

```
a/third_party/rune/crates/...  (d81a070)
b/third_party/rune/crates/...  (this tree)
```

It does two things:

1. **`rune-render`**: adds `surface_edr_headroom: f32` to `Renderer` (default `1.0`), a
   `Renderer::set_surface_edr_headroom(headroom)` setter, and applies it with
   `SurfaceRenderer::set_edr_headroom` when the renderer is built and before every
   `prepare_surfaces` call in `upload/surfaces.rs`. `SurfaceRenderer` already had
   `set_edr_headroom` and the `video.wgsl` BT.2390 tone mapper (`hdr_uniform`); it was just never
   given the display's headroom.
2. **`rune`**: forwards the current headroom from the window runtime (`RuntimeCore::edr_headroom()`,
   populated on macOS from `NSScreen.maximumExtendedDynamicRangeColorComponentValue` and updated by
   Rune's existing screen-change/EDR observer) into the renderer before surfaces are prepared, in
   the window host path, overlays, compositor frame paths, offscreen rendering, web GPU, hot
   reload and Windows handover. Adds the facade method `Renderer::set_surface_edr_headroom`.

Nothing in Rune's shader or format pipeline changes: `Rgba16Float` + PQ/BT.2020 frames already
decode to linear EDR (`1.0 = 203 nits`) and tone-map to `target_edr = edr_headroom`, then convert
BT.2020 to extended linear sRGB for the `App::wide_color(true)` EDR layer.

## 0002-video-edr-srgb-blend.patch

Generated from a pristine `d81a070` checkout with `diff -ru` (`a/third_party/rune/crates/rune-media`
is `d81a070`, `b/...` is this tree). Splice asks Rune for `App::wide_color(true)` with
`wide_color_blend(WideColorBlend::Srgb)` so SDR UI text, rings and shadows composite in
gamma-encoded sRGB as OpenCode does while the window stays `Rgba16Float` with EDR enabled for HDR
video. Rune's video path previously forced `edr_headroom = 1.0` and clamped its sRGB encode to
`[0, 1]` whenever `srgb_blend` was true. The patch:

1. **`rune-media/src/native_surface/pipeline/frame.rs`**: passes the display's `edr_headroom` to
   `hdr::hdr_uniform` for every floating-point target, not only `!srgb_blend` targets.
2. **`rune-media/src/native_surface/video.wgsl`**: adds the sign-preserving extended sRGB encode
   (`rune_core::color::extended_srgb_encode`) and uses it for the transfer modes that write
   sRGB-encoded output, preserving EDR values above 1.0 and wide-gamut negative channels on the
   `ExtendedSrgb` layer.

## Refreshing when bumping Rune

1. Update the git rev in `Cargo.toml` (and the `[patch]` URLs stay the same).
2. Re-copy the pristine crates from the Cargo checkout into `crates/` (and `vendor/accesskit_*`),
   then re-apply the patches from the repository root:
   `patch -p1 < third_party/rune/patches/0001-edr-headroom.patch` and
   `patch -p1 < third_party/rune/patches/0002-video-edr-srgb-blend.patch`
3. If Rune's workspace manifest changed, update `third_party/rune/Cargo.toml` accordingly.
4. Regenerate the patches with `diff -ru` against the pristine checkout and
   run `python3 scripts/notices.py` / `cargo check --lib`.
