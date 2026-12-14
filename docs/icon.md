# Splice app icon

![Splice icon](../macos/AppIcon-1024.png)

The mark is a stack of two portrait posters on a graphite slab. The front poster is silver, with a
rounded play triangle in the app's accent blue.

## Files

| File | What it is |
| --- | --- |
| `macos/AppIcon.svg` | Vector master, 1024×1024. Edit this one. |
| `scripts/render-icon.sh` | Renders the iconset, the `.icns` and the preview. Needs only macOS built-ins. |
| `scripts/render-icon.swift` | Rasteriser used by the script: AppKit's built-in SVG support, plus the template drop shadow. |
| `macos/AppIcon.icns` | Committed output; `scripts/bundle-macos.sh` copies it to `Contents/Resources/`. |
| `macos/AppIcon-1024.png` | Committed 1024 px preview. |
| `macos/AppIcon.iconset/` | Intermediate PNGs. Git ignores this folder; the render script recreates it. |
| `macos/AppIcon-dev.svg` | Dev edition master: the same mark on the `#F86815` orange slab. Edit this one. |
| `macos/AppIcon-dev.icns` | Committed dev output; the dev bundle ships it as `AppIcon.icns`. |
| `macos/AppIcon-dev-1024.png` | Committed dev preview. |
| `macos/AppIcon-dev.iconset/` | Intermediate dev PNGs; recreated by `scripts/render-icon.sh dev`. |

After editing an SVG, run its render (`scripts/render-icon.sh` or `scripts/render-icon.sh dev`)
and commit the new `.icns` and preview. `Info.plist` points to the icon with
`CFBundleIconFile = AppIcon`; the bundle script copies either master to that name, so the dev
build gets the orange icon without a second plist.

## The dev edition icon

![Splice Dev icon](../macos/AppIcon-dev-1024.png)

Splice Dev uses the release glyph unchanged — the two posters and the blue play — on an orange
slab, the same treatment as OpenCode's dev icon. The slab gradient is `#FF9442` → **`#F86815`**
(at 45%) → `#D9560B`; the gap stroke is `#B84307` so it still reads as a gap against warm orange.
The rim light is stronger than the release icon's to keep the slab's edge on a bright background.
Nothing else changes, so a dev build is instantly recognisable in the Dock while still reading as
Splice.

## Inspiration: Crypt, Hex, opencode

All three are Anomaly apps, and their icons have the same visual style:

- **Dark slab.** A near-black rounded square, lit lightly from the top: lighter at the top, darker at
  the bottom. It is not a flat fill, but it has no texture either.
- **One glyph.** Each uses one geometric idea: Crypt has an arched doorway, Hex has nested hexagons,
  and opencode has its square "O" block. Each glyph is centred and fills about half the slab.
- **Light from the edges.** Edges carry the light: Hex's silver outlines, Crypt's bevelled glass rim,
  opencode's stepped greys. None of them uses a glossy highlight across the face.
- **Little colour.** All three are almost entirely grey. If colour appears, there is little of it
  and it carries meaning.
- **No literal objects.** Crypt's doorway is a single shape, not a building. Hex shows no microphone.

Splice uses the same slab, a single glyph with a restrained silver surface, and its one colour: the
accent blue the app already uses for progress bars and watched marks.

## Why stacked posters with a play cut-in

I considered three options: a play triangle cut into a slab, a film-strip aperture, and stacked
cards. I chose stacked cards because:

- **It is what the app shows.** Splice is a Jellyfin library browser, and most of its UI is a grid of
  portrait posters. Two 2:3 cards read as "a collection of films and shows", which is the
  library-browser half of the app.
- **The play triangle adds playback.** It covers the other half of the app, and because it sits
  inside a poster it does not become the usual stand-alone play button. Making the posters portrait
  matters here: a landscape card with a play triangle reads as a generic video player. That was the
  first draft, and it was dropped.
- **A film strip fails at small sizes.** Its perforations turn to noise at 16–32 px, and film
  strips look dated.
- **Readable at 16 px.** At 16 px the mark becomes a light rectangle with a blue dot and a grey edge
  at the top right, which still reads differently from other icons. At 1024 px the gap between the
  cards, the top-edge highlight and the gradients add depth without extra shapes.

The mark has two shapes (the slab and the poster pair) and one accent (the triangle).

## Geometry (1024 canvas)

| Element | Spec |
| --- | --- |
| Slab | `rect 100,100 824×824`, corner radius 185 (Big Sur grid: 100 pt margin) |
| Slab rim | 3 pt inner stroke, white at 16% → 3% → 6% opacity, top to bottom |
| Back poster | `rect 360,232 360×504`, radius 52 |
| Front poster | `rect 304,288 360×504`, radius 52, offset (−56, +56) from the back poster |
| Gap | 16 pt `#161616` stroke on the front poster, so 8 pt shows between the cards |
| Front edge light | 3 pt inner stroke, white at 90% fading to 0% by a quarter of the way down |
| Play | triangle `(446,455) (446,625) (566,540)`, 36 pt round-join stroke, so its tips are rounded; the centroid sits slightly right of the poster centre for optical balance |
| Shadow | added when rendering, not in the SVG: black 30%, 10 pt down, 20 pt blur (scaled), only at 64 px and above |

The SVG corners are circular arcs. On macOS 26 and later, the system applies its own continuous
(squircle) mask to the icon, which smooths the corners automatically. Older systems show the arcs,
which at radius 185 are very close to Apple's curve.

## Colour

| Role | Value | Source |
| --- | --- | --- |
| Slab | `#2A2A2A` → `#121212` vertical | near the app's chrome `#080808` and content `#161616` |
| Gap | `#161616` | the app's content background |
| Back poster | `#6A6A6A` → `#3E3E3E` | dim graphite |
| Front poster | `#F2F2F2` → `#ABABAB` | silver, like Hex's strokes |
| Play | `#5CACFF` → `#2F7FE3` | `tok::accent(0, dark)` = `oklch(0.66 0.17 256)` ≈ `#4392F7`, the midpoint of this gradient |

The icon uses no warm highlight; it stays neutral apart from the blue.

## Sizes shipped

`AppIcon.icns` contains 16, 32, 64, 128, 256, 512 and 1024 px images, as the standard `iconset`
slots `16x16`, `32x32`, `128x128`, `256x256` and `512x512`, each at @1x and @2x. Each size is drawn
straight from the vector rather than scaled down from the 1024 image, so the anti-aliased edges are
premultiplied and show no light halo on dark backgrounds. This is the problem the opencode desktop
icons ran into.
