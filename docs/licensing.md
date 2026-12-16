# Licensing and third-party notices

Splice's own code is MIT-licensed (`LICENSE`, © 2026 Léo Mindlin). This document records how the
third-party components shipped with each edition are inventoried, where their notices live, the
GPL/LGPL source-availability position for the macOS bundle, and the decisions still needed.

## What is shipped, and where the notices are

| Edition | What is distributed | Notices file |
| --- | --- | --- |
| Desktop (macOS) | `Splice.app`: `splice` (222 third-party Rust crates + 20 Rune crates), 42 Homebrew components shipping 50 dylibs, 3 shaderc static components (glslang, SPIRV-Tools, SPIRV-Headers), embedded Inter + IBM Plex Mono fonts | `THIRD-PARTY-NOTICES.txt` — also at `Splice.app/Contents/Resources/THIRD-PARTY-NOTICES.txt` (with `LICENSE`) and attached beside the DMG/zip as release assets |
| Desktop (Windows) | `Splice-<version>-windows-arm64.zip`: `splice.exe` + `libmpv-2.dll` from the pinned shinchiro/mpv-winbuild-cmake ARM64 build (mpv + GPL-enabled FFmpeg and static playback libraries inside the DLL) + the Khronos Vulkan loader `vulkan-1.dll` + app-local `vcruntime140.dll` from the Microsoft Visual C++ Redistributable, third-party Rust crates for `aarch64-pc-windows-msvc` + Rune crates, embedded Inter + IBM Plex Mono fonts | `THIRD-PARTY-NOTICES.windows.txt` — embedded in `splice.exe` (About → Third-party notices), and copied into the zip as `THIRD-PARTY-NOTICES.txt` (with `LICENSE.txt`) |
| Web (wasm32) | `dist/`: wasm + JS (176 third-party Rust crates + 20 Rune crates), hls.js 1.6.15 (`hls.light.min.js`), embedded/subset Inter + IBM Plex Mono fonts | `THIRD-PARTY-NOTICES.web.txt` — served as `/third-party-notices.txt`; the in-app notices dialog links to it |
| iOS | 201 third-party Rust crates + 20 Rune crates, embedded Inter + IBM Plex Mono fonts (in progress; no mpv/FFmpeg or hls.js) | `THIRD-PARTY-NOTICES.ios.txt` (in-app/bundle wiring not done yet — see gaps) |

- **Generator:** `scripts/notices.py`. It reads `Cargo.lock` + `cargo metadata` + a target-filtered
  `cargo tree --target <triple> --edges normal,build` for each edition, reads each crate's real
  licence files and copyright lines from the Cargo registry / Rune git checkout, reads the pinned
  Homebrew inventory in `scripts/native-libraries.json`, and uses the canonical full licence texts
  in `scripts/licenses/*.txt`. It fails loudly if a crate selected for an edition has no licence
  expression, references a licence with no full text, or has no resolvable copyright notice, or if a
  bundled dylib is not covered by the native inventory.
- **Windows inventory:** the Windows edition reads `scripts/native-libraries-windows.json`
  (pinned `libmpv-2.dll` build, upstream/source URLs, SHA-256 and GPL/LGPL source-offer statement)
  and the `aarch64-pc-windows-msvc` crate graph (`windows`, `windows-sys`, `zip`, …), plus the
  bundled Khronos Vulkan loader (needed for libmpv's `vulkan-1.dll` import) and app-local
  `vcruntime140.dll`.
- **Committed output:** `THIRD-PARTY-NOTICES.txt`, `THIRD-PARTY-NOTICES.windows.txt`,
  `THIRD-PARTY-NOTICES.web.txt`, `THIRD-PARTY-NOTICES.ios.txt`. Re-run
  `python3 scripts/notices.py --edition windows` (or all editions) after changing dependencies or
  the pinned libmpv build; `python3 scripts/notices.py --check` verifies the committed files are
  current. Builds never need the Cargo registry or Homebrew to produce the notices text.
- **In-app dialog:** `src/notices.rs` embeds the edition's generated document (`include_str!`) and
  chunks it into small text blocks; `src/settings.rs`'s notices modal renders the complete document
  in the shared scrollable modal rather than the old hand-written 8-entry summary.
- **Inventory of bundled macOS dylibs (50, from `Splice.app/Contents/Frameworks`):** libarchive,
  libass, libavcodec, libavdevice, libavfilter, libavformat, libavutil, libb2, libbluray,
  libbrotlicommon, libbrotlidec, libcrypto, libdav1d, libfontconfig, libfreetype, libfribidi,
  libglib-2.0.0, libgraphite2, libharfbuzz, libintl, libjpeg, liblcms2, libluajit, liblz4, liblzma,
  libmp3lame, libmpg123, libmpv, libmujs, libopus, libpcre2-8, libplacebo, libpng16, librubberband,
  libsamplerate, libshaderc_shared, libssl, libSvtAv1Enc, libswresample, libswscale, libuchardet,
  libudfread, libunibreak, libvmaf, libvpx, libvulkan, libx264, libx265, libzimg, libzstd.
  MoltenVK and VapourSynth are **not** copied into the bundle (libmpv's optional VapourSynth filter
  dlopens it if present; the Vulkan loader is shipped without MoltenVK).
- **Rune's embedded assets:** Rune `d81a070` embeds Inter + IBM Plex Mono (SIL OFL 1.1) and
  Chromium Windows cursor bitmaps (BSD-3-Clause, listed in the notices). Rune's math/KaTeX/RaTeX
  assets are not enabled. No Hunspell dictionaries or `spell.wasm` are shipped: desktop uses macOS
  `NSSpellChecker`, and `scripts/web-build.sh` does not copy Rune's `spell.wasm` or `spell/*.aff/.dic`.
- **hls.js:** Apache-2.0, Copyright (c) 2017 Dailymotion and (c) 2013-2015 Brightcove; the full
  Apache-2.0 text and both notices are in the web notice document. `scripts/web-build.sh` copies
  `THIRD-PARTY-NOTICES.web.txt` to `dist/third-party-notices.txt`.

## GPL / LGPL obligations for the macOS desktop bundle

The desktop bundle contains GPL and LGPL libraries from Homebrew's `mpv` dependency tree. They are
**not** relicensed by Splice's MIT licence.

### Software under GPL (the strong copyleft part)

| Component | Version | Shipped dylibs | Licence | Corresponding source (SHA-256 / commit) |
| --- | --- | --- | --- | --- |
| FFmpeg (Homebrew `ffmpeg`) | 9.1 | libavcodec 63.24.100, libavdevice 63.5.100, libavfilter 12.8.100, libavformat 63.16.100, libavutil 61.19.100, libswresample 7.6.100, libswscale 10.5.100 | GPL-3.0-or-later (Homebrew builds `--enable-gpl --enable-version3`) | https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz — `1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433` |
| mpv / libmpv | 0.42.0_1 (rev 1) | libmpv.2.dylib | GPL-2.0-or-later AND LGPL-2.1-or-later | https://github.com/mpv-player/mpv/archive/refs/tags/v0.42.0.tar.gz — `bcfebbfa2b65a6d88dc97ea18117831072373e38b5785a2afb874ed4df5070dd` |
| Rubber Band | 4.0.0 | librubberband.3.dylib | GPL-2.0-or-later | https://breakfastquay.com/files/releases/rubberband-4.0.0.tar.bz2 — `af050313ee63bc18b35b2e064e5dce05b276aaf6d1aa2b8a82ced1fe2f8028e9` |
| x264 | r3222 | libx264.165.dylib | GPL-2.0-or-later | https://code.videolan.org/videolan/x264.git — commit `b35605ace3ddf7c1a5d67a2eb553f034aef41d55` |
| x265 | 4.3 | libx265.217.dylib | GPL-2.0-or-later | https://github.com/Multicorewareinc/x265/releases/download/4.3/x265_4.3.tar.gz — `83c53e4c8bbb8f1e33ed59e10a7d621d1d7801ca853910c3eb41f038b8ffb121` |

### Software under LGPL / MPL (weak copyleft)

- **LGPL-2.1-or-later:** libplacebo 7.387.0, libbluray 1.5.0, libudfread 1.2.0, glib 2.90.2, gettext
  1.0 (`libintl.8.dylib`), fribidi 1.0.18 (formula also lists GPL-2.0-or-later for tools).
- **LGPL-2.1-only:** mpg123 1.33.7.
- **LGPL-2.0-or-later:** lame 4.0 (`libmp3lame.0.dylib`).
- **MPL-1.1 OR GPL-2.0-or-later OR LGPL-2.1-or-later:** uchardet 0.0.8 (Splice relies on the
  MPL-1.1 option; MPL-1.1 full text is included).
- **GPL-2.0-or-later OR LGPL-2.1-or-later OR MPL-1.1+:** graphite2 1.3.15 (its upstream LICENSE
  additionally offers MPL-2.0 and MIT).
- The complete upstream URLs/checksums, exact Homebrew versions, recipes and patch descriptions for
  every copyleft component are generated into the “Source availability for GPL / LGPL components”
  section at the top of `THIRD-PARTY-NOTICES.txt` (and entries in “Desktop playback”).

### Exact recipes, flags and source availability

- The exact Homebrew `.brew/<formula>.rb` recipes used for the 42 bundled components (including
  patches and all configure/meson/cmake flags) are copied into `scripts/third-party-formulae/` and
  hashed in `scripts/native-libraries.json`.
- **FFmpeg 9.1** configure flags (from the shipped binary / recipe):
  `--enable-shared --enable-pthreads --enable-version3 --enable-ffplay --enable-gpl
  --enable-libsvtav1 --enable-libopus --enable-libx264 --enable-libmp3lame --enable-libdav1d
  --enable-libvmaf --enable-libvpx --enable-libx265 --enable-openssl --enable-videotoolbox
  --enable-audiotoolbox --disable-libxcb --disable-xlib --enable-neon` (with macOS build defaults;
  see `scripts/third-party-formulae/ffmpeg-9.1.rb`).
- **mpv 0.42.0_1** meson flags (from the shipped binary / recipe): `-Dbuildtype=release
  -Dsysconfdir=/opt/homebrew/etc -Dhtml-build=enabled -Djavascript=enabled -Dlibmpv=true
  -Dlua=luajit -Dlibarchive=enabled -Duchardet=enabled -Dvulkan=enabled` (Homebrew `std_meson_args`;
  this build enables the `gpl`, `rubberband`, `vapoursynth`, `vulkan`, `libplacebo`, `libbluray`,
  `uchardet`, `zimg`, `lcms2`, `luajit`, `mujs`, `libarchive`, `avfoundation` features).
- **rubberband 4.0.0** flags: `-Dresampler=libsamplerate` plus Homebrew `std_meson_args`.
- **x264 r3222** flags: `--disable-lsmash --disable-swscale --disable-ffms --enable-shared
  --enable-static --enable-strip`; **x265 4.3**: see recipe copy; **libplacebo 7.387.0**:
  `-Dlcms=enabled -Dshaderc=enabled -Dvulkan=enabled` plus Homebrew `std_meson_args`; **glib 2.90.2**
  has the `hardcoded-paths.diff` patch, **libsamplerate 0.2.2** has two upstream backport patches,
  **mujs 1.3.11** has one upstream patch, **libb2 0.98.1** has `configure-big_sur.diff`, and
  **libvpx 1.17.0** has an inline `patch :DATA`; all are recorded in the recipe copies and the
  source-availability section of the notices.
- **Source availability statement:** `THIRD-PARTY-NOTICES.txt` (desktop) and `docs/SOURCE-OFFER.md`
  state plainly that the corresponding source is available at the public GitHub repository tag
  (`https://github.com/LeoSM-07/splice/tree/v<version>`, including `scripts/bundle-macos.sh`,
  `scripts/third-party-formulae/`, `scripts/native-libraries.json` and `scripts/notices.py`) and
  from the exact upstream URLs and checksums listed for every GPL/LGPL/MPL component; the full
  GPL/LGPL/MPL licence texts are included at the end of the notices. There is no personal
  written-offer obligation to ship copies on request.

### What you must do when distributing a macOS release

1. Publish the GitHub release from a tag in this repository so the MIT source (including
   `scripts/third-party-formulae/`, `scripts/native-libraries.json`, `scripts/notices.py`) is
   available, and keep the release assets `THIRD-PARTY-NOTICES.txt` and `LICENSE` attached (the
   release workflow does this; `bundle-macos.sh` also copies both into `Resources/`).
2. Keep the notices matching the exact Homebrew versions actually bundled. `bundle-macos.sh` now
   runs `python3 scripts/notices.py --verify-bundle "$APP"`, which fails if a bundled dylib is not
   in the pinned inventory. When Homebrew updates a dependency (different dylib version filenames),
   you must update `scripts/native-libraries.json` (formula/version/recipe/licences) and regenerate
   the notices before releasing. If you need reproducible bottles across CI runs, build the bottle
   set in a pinned container/runner or commit the bottle hashes and source/recipes alongside the
   release.
3. Keep the GPL/LGPL corresponding source available: the source-availability statement and
   upstream URLs/checksums are in the notices; the exact Homebrew recipes/patches are in the
   repository at the release tag. Keep the tag and release source archive public, and if you
   patch any GPL/LGPL library, publish the patched source too. (GPLv2/v3 section 3 requires
   corresponding source to accompany the binary or be available as the licence permits; the
   public repository tag + listed upstream source is the project's chosen mechanism — confirm it
   fits your distribution channel and counsel's advice.)
4. Do not add licence terms, DRM, or distribution restrictions that conflict with GPL/LGPL.
   In particular, **Mac App Store distribution of the current desktop bundle is not compatible with
   GPLv3** (Apple's store terms impose additional restrictions/DRM and do not permit the required
   source/relinking freedoms). The web and iOS editions do not contain mpv/FFmpeg or the GPL
   libraries, so they do not have this GPL issue (they still carry their own Rust/font/hls.js
   notices).
5. LGPL relinking: the LGPL libraries are separate dylibs under `Contents/Frameworks`, and the
   corresponding source/recipes are provided. Note that the Developer ID hardened-runtime signature
   currently relies on Apple's library validation (all Mach-Os signed by the same Team ID); a user
   replacing an LGPL dylib with a self-compiled modified one must re-sign it consistently (or
   rebuild/re-sign the app), and the `allow-jit` / `allow-unsigned-executable-memory` entitlements
   are currently there for LuaJIT. This is a point to confirm with counsel; adding
   `com.apple.security.cs.disable-library-validation` would ease relinking but weakens hardened
   runtime and is a product/security trade-off (not changed here).

## Windows desktop edition

The Windows ARM64 build ships `libmpv-2.dll` from the pinned shinchiro/mpv-winbuild-cmake archive
(`mpv-dev-aarch64-20261210-git-afd386480c.7z`, mpv commit `afd386480c`, SHA-256
`2d6c2be4386b90a7f93340df0382272b16769849e1002a055a85dbc7a31786d9`) beside `splice.exe`,
together with the Khronos Vulkan loader `vulkan-1.dll` from the LunarG Vulkan Runtime ARM64
components archive (`VulkanRT-ARM64-1.4.363.0-Components.zip`, SHA-256
`fede2cc8b62e55d3b0607019e1f8ca612bc663ae9301be5de10a52329a552271`, MIT OR Apache-2.0),
which satisfies libmpv's load-time `vulkan-1.dll` import on VMs without a Vulkan driver.
`splice.exe` also links the MSVC runtime, so app-local `vcruntime140.dll` (Microsoft Visual C++
2015-2022 ARM64 Runtime 14.44.35211.0, SHA-256
`5139e1440c3a20b92153a4db561c069a0175aaf76c276c3e5b6f56099edcf4b0`) is included under the
Microsoft Visual C++ Runtime licence terms reproduced in the notices.
That DLL statically bundles mpv, GPL-enabled FFmpeg and the other playback libraries and links
only Windows system DLLs (not redistributed). `scripts/notices.py --edition windows` writes
`THIRD-PARTY-NOTICES.windows.txt`, which contains:

- the full list of Rust crates compiled for `aarch64-pc-windows-msvc`,
- the libmpv/FFmpeg entry with licence ids and copyright notices, and
- a **Source availability for GPL / LGPL components (Windows edition)** section naming the
  pinned build repository tag, upstream mpv commit, FFmpeg source location and the full licence
  texts.

`src/notices.rs` embeds that document in the Windows executable (About → Third-party notices)
and `scripts/bundle-windows.ps1` copies it into the zip as `THIRD-PARTY-NOTICES.txt` alongside
`LICENSE.txt`. Windows builds are unsigned by choice (no Authenticode certificate); the updater
trusts the Ed25519-signed manifest + HTTPS + SHA-256, not a binary signature. When the pinned
libmpv archive changes, update `scripts/native-libraries-windows.json`, the pin in
`.github/workflows/windows.yml` and `.github/workflows/release.yml`, and regenerate the Windows
notices.

## Option: LGPL-only FFmpeg + libmpv build (avoid GPL covering the app)

- **Feasibility:** Technically feasible. Build a custom FFmpeg with `--disable-gpl` (no
  `--enable-gpl`/`--enable-version3`, no x264/x265/rubberband/GPL filters; keep LGPL-compatible
  decoders such as dav1d, libvpx, SVT-AV1, opus, lame, mpg123, openssl, VideoToolbox/AudioToolbox)
  and build libmpv with `-Dgpl=false` without GPL-only dependencies (e.g. disable rubberband or
  build mpv's built-in alternatives; note `-Dgpl=false` is a build switch, not a licence grant —
  audit all sources and linked libraries). Most of the remaining native dylibs are permissive or
  LGPL/MPL (libplacebo, libbluray, libudfread, glib, fribidi, gettext/libintl, mpg123, lame);
  FFmpeg's own `--enable-openssl` is LGPL-compatible per FFmpeg's LICENSE notes.
- **Effort:** Medium-high: add a reproducible from-source build script for FFmpeg + mpv (and
  disable/minimize the Homebrew dependency tree), verify playback/codec coverage and HDR/audio
  paths, update CI caching/signing/bundle scripts, and maintain the build. Expect fewer dylibs if
  built minimal, which also shrinks the notices and attack surface.
- **Recommendation:** For the current release, keep the Homebrew bundle and rely on the
  source-availability statement + notices shipped now (fast, proven playback). If you want to distribute through the Mac App
  Store or want to avoid the GPL combined-work analysis entirely, plan the LGPL-only build as a
  follow-up; it still leaves LGPL/MPL obligations (source, notices, relinking) but removes the GPL
  libraries and the “whole app effectively GPL” concern.

## Open questions for the user / remaining gaps

- **Splice's own licence vs the bundled GPL work:** Splice's source is MIT (GPL-compatible, so it
  can be conveyed as part of a GPLv3 combined work while keeping MIT notices). Decide whether to
  state in the README/release notes that the **macOS binary distribution as a whole** is under
  GPLv3-compatible terms because it links libmpv + GPL FFmpeg/rubberband/x264/x265, or to move to
  the LGPL-only build above. (Not legal advice — have counsel review before a public release.)
- **Mac App Store / notarized distribution:** GPLv3 is incompatible with Mac App Store terms;
  Developer ID DMG/zip is fine when the corresponding source/notices accompany it. If App Store is a goal, do the LGPL-only build.
- **iOS bundle/in-app notices:** `THIRD-PARTY-NOTICES.ios.txt` is generated and committed, but
  wiring it into the iOS bundle (Rune's `scripts/ios-app` bundler) and an iOS notices sheet was not
  done in this pass; add it before distributing iOS builds. No GPL/FFmpeg/mpv is in iOS.
- **Homebrew drift / reproducibility:** `scripts/native-libraries.json` and
  `scripts/third-party-formulae/` are pinned to the versions installed on this Mac on 2026-12-14
  (FFmpeg 9.1, mpv 0.42.0_1, x265 4.3, etc.). Release CI currently installs current Homebrew
  `mpv`; if bottles move, `scripts/bundle-macos.sh` fails at `--verify-bundle` until the inventory
  and notices are regenerated. Pin the bottle versions/runner image or regenerate in CI before
  release.
- **Source tarballs are not mirrored in this repo:** the notices point to the public repository
  tag, upstream URLs/checksums and recipe copies. For a durable public release, keep the tag and
  source archives available (or attach a source bundle to the release); there is no personal
  on-request offer.
- **Crates without packaged LICENSE files:** a few crates (e.g. objc2 family, `serde_json`,
  `pin-project-*`, `portable-atomic`, `webpki-roots`) ship no copyright line in their crate
  tarball; their entries use the authors field or a verified fallback notice in
  `scripts/notices.py`. The script fails loudly if a new crate has neither.
- **Minor licence nuances recorded in the notices:** PCRE2's own LICENCE.md is
  `BSD-3-Clause WITH PCRE2-exception` (full text included); libarchive has BSD-3/CC0/OpenSSL/Apache
  and public-domain portions noted in its COPYING; xz's shipped `liblzma` is 0BSD while Homebrew
  lists GPL-2.0-or-later for tools; zstd is offered under BSD-3-Clause OR GPL-2.0-only; graphite2
  upstream also offers MPL-2.0/MIT; freetype is used under the FTL option (full FTL text fetched
  from FreeType 2.15.0 `docs/FTL.TXT` and included in `scripts/licenses/FTL.txt`).
- **LGPL relinking / hardened runtime:** see item 5 under distribution obligations — confirm
  whether `disable-library-validation` or a documented re-sign workflow is needed.
