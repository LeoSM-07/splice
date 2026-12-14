# Splice share artwork

Open Graph / Twitter cards, the profile avatar and the web favicons. Every image is rendered from
the templates in this folder; the only inputs are Inter (in `fonts/`, SIL OFL — copied from Rune's
bundled faces) and the real app mark, `macos/AppIcon.svg`, which is injected unchanged into each
template at render time. Nothing here uses third-party poster art.

## Files

| Output | Size | Source | Used for |
| --- | --- | --- | --- |
| `og-image.png` | 1200×630 | `og-b.html` | Default `og:image` (variant B): brand up top, cropped app window with nav pills and abstract poster cards below. |
| `og-image-a.png` | 1200×630 | `og-a.html` | Variant A, kept as an alternate: mark + wordmark centred, one tagline line. Not referenced by the meta tags. |
| `avatar.png` | 1024×1024 | `avatar.html` | Square profile-style image (circle-safe mark on `#080808`). |
| `apple-touch-icon.png` | 180×180 | `apple-touch-icon.html` | Opaque `apple-touch-icon`. |
| `favicon-16x16.png`, `favicon-32x32.png`, `favicon.ico` (16/32/48) | — | `macos/AppIcon.svg` | Transparent favicons, cropped to the slab so the mark fills the tab. |
| `favicon.svg` | vector | `macos/AppIcon.svg` | Same crop as the PNG favicons. |

`base.css` holds the shared palette, type and placeholder poster gradients. The templates use
`{{BASE_CSS}}` and `{{LOGO}}` placeholders, which `render.py` fills in.

## Re-rendering

```sh
web/og/render.py             # everything (~7 s)
web/og/render.py og-a avatar # just the named targets
web/og/render.py --list      # target names
```

Needs `python3`, a local Chrome/Chromium and `ffmpeg` (set `CHROME` / `FFMPEG` if they are not in
usual places). Chrome renders each page at 2× device scale (8× for the favicons) and `ffmpeg`
downsamples the capture to the final pixel size with a Lanczos filter, so type, the SVG mark and
the gradients are supersampled instead of rasterised at 1×. The committed PNGs are copied into
`dist/` by `scripts/web-build.sh`, so the deploy build does not run this script. After editing the
artwork, re-render and commit the outputs.

## Copy and colour

The tagline is the app's own line from Settings → About (`src/settings.rs`): “A minimal Jellyfin
client”. Colours come from `src/view.rs` and Rune's dark tokens (`rune-core/src/tok.rs`) with the
chroma dropped as `view.rs` does:

| Role | Value |
| --- | --- |
| Window / background | `#080808` |
| Content panel, cards, active nav pill | `#161616` |
| Hairline border (`card_border`: white 5% over panel) | `#252525` |
| Search field (`control_track`) | `#141414` |
| Keycap (`control_off`) | `#242424` |
| Wordmark, headings | `#ffffff` |
| Body ink (`text`) | `#f0f0f0` |
| Secondary ink (`text_secondary`) | `#a4a4a4` |
| Accent (`tok::accent(0, dark)`, `oklch(0.66 0.17 256)`) | `#4392f7` |
| Skeleton label bars | `#343434`, `#272727` |

Type is Inter Regular (400), Medium (500) and SemiBold (600, the heaviest face the app bundles).
