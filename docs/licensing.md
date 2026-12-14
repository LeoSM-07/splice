# Licensing and third-party notices

Splice's own source is MIT licensed (see [`LICENSE`](../LICENSE), © 2026 Léo Mindlin). The macOS
app also ships third-party code, including GPL- and LGPL-covered libraries from Homebrew. This
document explains what is in each edition, what that obliges us to do, how releases satisfy it, and
the one licensing decision that is still the maintainer's to make.

It is a plain-language engineering summary, not legal advice.

## What ships, and under which licence

### Core components

| Component | Version | Licence | Notes |
|---|---|---|---|
| Splice | 0.4.1 (repo version) | MIT | Own Rust code and assets. |
| Rust crates | exact versions in `Cargo.lock` | Mostly MIT / Apache-2.0 / dual, a few others | Full per-crate list and texts in `THIRD-PARTY-NOTICES.txt`. |
| Rune | git `anomalyco/rune` rev `d81a070ccbb97d4352779c2a7dce3fdb587ee5d2` | MIT | UI framework/runtime, © 2026 Anomaly. |
| Inter | fonts bundled with Rune's text stack | SIL Open Font License 1.1 | © 2016 The Inter Project Authors; unmodified. |
| libmpv | 0.42.0_1 (upstream 0.42.0) | GPL-2.0-or-later AND LGPL-2.1-or-later | Homebrew bottle; shipped as the GPL build. |
| FFmpeg | 9.1 | GPL-3.0-or-later | Homebrew's GPL-enabled build: `libavcodec` 63.24.100, `libavformat` 63.16.100, `libavutil` 61.19.100, `libavfilter` 12.8.100, `libavdevice` 63.5.100, `libswresample` 7.6.100, `libswscale` 10.5.100. |
| hls.js | 1.6.15 (light, minified) | Apache-2.0 | Web edition only; vendored by `scripts/web-build.sh` with a pinned SHA-256. |

### macOS bundle: Homebrew runtime tree

`scripts/bundle-macos.sh` links against Homebrew's `libmpv` and uses `dylibbundler` to copy
`libmpv` and every Homebrew dylib it transitively links into
`Splice.app/Contents/Frameworks/`, rewriting install names to
`@executable_path/../Frameworks/`. At the time of writing (0.4.1 tree, Homebrew bottles installed
December 2026) that is 50 dylibs from 42 Homebrew formulae:

| Formula | Version | Licence |
|---|---|---|
| mpv | 0.42.0_1 | GPL-2.0-or-later AND LGPL-2.1-or-later |
| ffmpeg | 9.1 | GPL-3.0-or-later |
| brotli | 1.2.1 | MIT |
| dav1d | 1.5.5 | BSD-2-Clause |
| fontconfig | 2.18.4 | HPND-sell-variant AND Unicode-3.0 AND MIT-Modern-Variant AND MIT |
| freetype | 2.15.0 | FTL |
| fribidi | 1.0.18 | GPL-2.0-or-later AND LGPL-2.1-or-later |
| gettext | 1.0 | GPL-3.0-or-later AND LGPL-2.1-or-later |
| glib | 2.90.2 | LGPL-2.1-or-later |
| graphite2 | 1.3.15 | GPL-2.0-or-later OR LGPL-2.1-or-later OR MPL-1.1+ |
| harfbuzz | 15.2.0 | MIT |
| jpeg-turbo | 3.2.1 | IJG AND Zlib AND BSD-3-Clause |
| lame | 4.0 | LGPL-2.0-or-later |
| libarchive | 3.8.11 | BSD-2-Clause |
| libass | 0.17.5_1 | ISC |
| libb2 | 0.98.1 | CC0-1.0 |
| libbluray | 1.5.0 | LGPL-2.1-or-later |
| libplacebo | 7.387.0 | LGPL-2.1-or-later |
| libpng | 1.6.59 | libpng-2.0 |
| libsamplerate | 0.2.2 | BSD-2-Clause |
| libudfread | 1.2.0 | LGPL-2.1-or-later |
| libunibreak | 8.0.1 | Zlib |
| libvmaf | 3.2.1 | BSD-2-Clause-Patent |
| libvpx | 1.17.0 | BSD-3-Clause |
| little-cms2 | 2.20 | MIT |
| luajit | 2.1.1795877850 | MIT |
| lz4 | 1.11.1 | BSD-2-Clause |
| mpg123 | 1.33.7 | LGPL-2.1-only |
| mujs | 1.3.11 | ISC |
| openssl@4 | 4.1.1 | Apache-2.0 |
| opus | 1.6.1 | BSD-3-Clause |
| pcre2 | 10.49 | BSD-3-Clause WITH PCRE2-exception |
| rubberband | 4.0.0 | GPL-2.0-or-later |
| shaderc | 2026.5 | Apache-2.0 |
| svt-av1 | 4.3.0 | BSD-3-Clause |
| uchardet | 0.0.8 | MPL-1.1 OR GPL-2.0-or-later OR LGPL-2.1-or-later |
| vulkan-loader | 1.4.363.0 | Apache-2.0 |
| x264 | r3222 | GPL-2.0-or-later |
| x265 | 4.3 | GPL-2.0-or-later |
| xz | 5.8.5 | 0BSD AND GPL-2.0-or-later |
| zimg | 3.0.6 | WTFPL |
| zstd | 1.6.0 | (BSD-3-Clause OR GPL-2.0-only) AND BSD-2-Clause AND MIT |

The set is not hard-coded here: it is whatever Homebrew installs on the release runner when the
tag is built. The authoritative per-release list, exact versions, source URLs, checksums, licence
texts and build metadata are generated into `THIRD-PARTY-NOTICES.txt` at release time (the release
workflow can upload it with the app and the app bundle carries it in `Contents/Resources/`). If
Homebrew updates a bottle before a later release, regenerate the notices and update the versions in
[`SOURCE-OFFER.md`](SOURCE-OFFER.md) for that tag.

### Why FFmpeg is GPL here

FFmpeg's own `LICENSE.md` says most of FFmpeg is LGPL-2.1-or-later, but enabling GPL components
changes the licence of the build. Homebrew's `ffmpeg` formula configures it with `--enable-gpl
--enable-version3` and links GPL-licensed x264/x265 (among others), so the formula declares
`GPL-3.0-or-later`, and the `ffmpeg -version` build configuration on this Mac confirms:

```
--enable-shared --enable-pthreads --enable-version3 --enable-ffplay --enable-gpl
--enable-libsvtav1 --enable-libopus --enable-libx264 --enable-libmp3lame --enable-libdav1d
--enable-libvmaf --enable-libvpx --enable-libx265 --enable-openssl --enable-videotoolbox
--enable-audiotoolbox --disable-libxcb --disable-xlib --enable-neon
```

libmpv is built by Homebrew's `mpv` formula with `-Dlibmpv=true -Dlua=luajit
-Dlibarchive=enabled -Duchardet=enabled -Dvulkan=enabled` against that FFmpeg. mpv's own licence is
`GPL-2.0-or-later AND LGPL-2.1-or-later`; the Homebrew bottle uses the GPL build, and Rubber Band
is GPL-2.0-or-later too. Homebrew does not ship an LGPL FFmpeg or LGPL libmpv formula.

### Editions without GPL libraries

- **Web:** wasm32 build of the same Rust crates and Rune, Inter fonts, and hls.js Apache-2.0. It
  does not load libmpv or FFmpeg; video is decoded by the browser. `scripts/web-build.sh` copies
  `THIRD-PARTY-NOTICES.txt` into `dist/`, so it is served at `/THIRD-PARTY-NOTICES.txt` next to
  the app (once that generated file exists at the repo root).
- **iOS:** the current port is a simulator-developed shell that uses AVKit for playback. It links
  the Rust crates, Rune and Inter, but no libmpv/FFmpeg. Before any device/TestFlight/App Store
  distribution it needs the same notices treatment (and any future bundled media stack would need
  its own licence review — see [`ios-port.md`](ios-port.md)).

## What the licences oblige us to do

The permissive pieces are straightforward: ship the copyright and licence text for Splice (MIT),
Rune (MIT), the Rust crates (MIT/Apache/BSD/ISC/…), Inter (SIL OFL 1.1, with its copyright notice
and no selling the font on its own), and hls.js (Apache-2.0, including attribution). That is what
`THIRD-PARTY-NOTICES.txt` is for.

The GPL libraries are the part with real obligations:

1. **The distributed macOS app is a combined work under GPL-3.0-or-later.** libmpv (GPL-2.0-or-
   later) and FFmpeg (GPL-3.0-or-later), plus the other GPL dylibs in the tree (Rubber Band, x264,
   x265, the GPL side of FriBidi/gettext/uchardet/xz), are linked into one process with Splice.
   Putting them in separate `.dylib`s in `Frameworks/` does not make the GPL go away: GPL licences
   treat combining and distributing the program as a whole as covered by the GPL. Because the tree
   contains GPLv3-or-later FFmpeg, the practical licence for the combined app distribution is
   GPL-3.0-or-later.
2. **Recipients must get the corresponding source for the exact versions.** That means the source
   for Splice itself (it is public, and MIT is GPL-compatible), the upstream source for the exact
   GPL/LGPL library versions, and the scripts/flags used to build them (Splice's
   `scripts/bundle-macos.sh` and release workflow, Homebrew's formula files/recipes, FFmpeg's
   configure line, mpv's meson options).
3. **Recipients must get the licence texts and notices.** The full GPL-2.0, GPL-3.0, LGPL-2.1,
   LGPL-2.0 and other licence texts, with copyright notices and where to find source, go in
   `THIRD-PARTY-NOTICES.txt`, shipped inside the app bundle and alongside the release downloads.
4. **No extra restrictions on the GPL parts.** Splice's own MIT licence adds no restriction that
   conflicts with the GPL; the MIT notice stays on Splice's source, while the GPL gives recipients
   the rights it requires over the GPL-covered libraries and the combined distribution.
5. **LGPL components** (glib, libbluray, libplacebo, libudfread, mpg123, lame, the LGPL side of
   FriBidi/gettext) are shipped as separate dynamic libraries, so recipients can replace/relink
   them; source and build details are included. This is compatible with the GPLv3+ combined
   distribution.

For a binary downloaded from GitHub Releases, GPLv3 §6(d) lets us satisfy the source requirement by
offering equivalent access to the corresponding source from the same place (the public repo at the
release tag plus upstream source URLs); the written offer in [`SOURCE-OFFER.md`](SOURCE-OFFER.md)
is the belt-and-braces version for anyone who asks. The macOS app is signed for Gatekeeper, but
nothing in the distribution stops anyone from rebuilding it from the public source or re-signing a
modified copy locally with the standard tools.

## How Splice satisfies this

- **Public source at the release tag.** Every release has
  `https://github.com/LeoSM-07/splice/tree/vX.Y.Z` (and the GitHub source archive for that tag),
  containing `LICENSE`, `Cargo.lock`, `scripts/bundle-macos.sh`, `.github/workflows/release.yml`
  and the notices generator/formula metadata used for the build. Release tags are not deleted or
  rewritten.
- **Upstream sources for exact versions.** The notices generator records each bundled library's
  Homebrew formula, version, upstream source URL and checksum (from the installed formulae and
  bottles / `brew info --json=v2`); `THIRD-PARTY-NOTICES.txt` lists direct upstream URLs (for
  example FFmpeg 9.1 at <https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz> and mpv 0.42.0 at
  <https://github.com/mpv-player/mpv/archive/refs/tags/v0.42.0.tar.gz>), the Homebrew formula
  files and the FFmpeg configure flags / mpv meson flags. The exact pinned LLVM/Rust crates come
  from `Cargo.lock` and Rune's pinned git rev.
- **Build provenance.** The release workflow installs `mpv dylibbundler` with Homebrew; the
  generated notices and the saved Homebrew formula copies/receipts are the record of what was
  linked. `scripts/bundle-macos.sh` copies `LICENSE` and `THIRD-PARTY-NOTICES.txt` into
  `Splice.app/Contents/Resources/` when present, and the release workflow uploads both as release
  assets next to the ZIP, DMG and checksums; the ZIP and DMG contain the same in-bundle copies.
- **Third-party notices everywhere.** `THIRD-PARTY-NOTICES.txt` (full licence texts and the
  per-crate/per-library inventory) is shipped in the app bundle, linked from the in-app
  third-party notices dialog, uploaded with the macOS release, and copied to the web build's
  `dist/` for `/THIRD-PARTY-NOTICES.txt`.
- **Written offer.** [`SOURCE-OFFER.md`](SOURCE-OFFER.md) is a release-ready statement offering the
  corresponding source for three years; fill in the release tag and ship it with the release /
  link it from the release notes (and include its substance in the notices).

## Open decision: how to license Splice itself

Splice's `LICENSE` is MIT, while the macOS app links GPL libraries. That is workable — MIT code can
be part of a GPL-compliant combined distribution — but it means the MIT label alone does not
describe the licence of the shipped macOS binary. There are three clean options:

### (a) Keep MIT on Splice's source, comply with the GPL for the bundled libraries (recommended for now)

Keep `LICENSE` as MIT for Splice's own Rust code and assets; distribute the macOS binary as a
combined work under GPL-3.0-or-later with the source offer, notices, tags and build provenance
above. This is the low-effort path: the repo is already public, MIT is GPL-compatible, and many
apps that bundle Homebrew mpv/FFmpeg ship this way. It is honest as long as the notices, source
offer, licence texts and corresponding-source access are actually shipped with every release (not
just present in the repo). Document in the release notes that the macOS bundle contains GPL
software and where its source is.

### (b) Build an LGPL-only FFmpeg + libmpv to avoid GPL covering the whole app

This would require replacing Homebrew's bottles with our own builds: FFmpeg configured without
`--enable-gpl`/`--enable-version3` and without GPL codecs (x264/x265 etc. — acceptable for a
playback client, but needs testing against Jellyfin's direct-play formats), an LGPL-mode libmpv
build, and dropping/replacing GPL-only dependencies such as Rubber Band and the GPL side of
FriBidi/gettext/uchardet. Homebrew has no LGPL ffmpeg formula, so we would maintain a custom
build formula / CI build (compile times, bottle hosting, updates, macOS arm64 toolchain and
signing). It also still requires LGPL-2.1+ compliance: full texts, source for the exact build,
build flags, and a relinking path (e.g. instructions/codesign approach for replacing dylibs in the
signed app). Effort is significant — days to weeks of setup plus ongoing maintenance, and a
meaningful codec-support regression risk — not a flag flip. Worth doing only if avoiding GPL on
the combined app is a hard requirement.

### (c) Relicense Splice as GPL-3.0-or-later

Change `LICENSE` to GPL-3.0-or-later (the maintainer holds copyright, so this is possible for
Splice's own code). This is the simplest, most legally coherent story for the macOS app: one
licence covers the project, the GPL obligations are obvious, and there is no split between the
source licence and the combined binary. The trade-off is that Splice as a whole becomes copyleft
and downstream proprietary reuse is no longer permitted. If that is acceptable for an open-source
Jellyfin client, this removes the ambiguity entirely.

**Recommendation:** for the next release, take (a) — keep MIT on the repo and ship the GPL
notices, written offer and source access described here. Revisit (c) if you want to remove the
split-licence nuance or if downstream reuse becomes a concern; consider (b) only if a
non-GPL combined binary becomes a requirement.
