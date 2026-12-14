# GPL / LGPL source offer

`Splice-<version>-macos-arm64.dmg` and `.zip` include GPL- and LGPL-covered libraries. This is the
written offer that accompanies each release. Replace `vX.Y.Z` with the release tag (the current
tree is `v0.4.1` / app version 0.4.1), update the version table if Homebrew's bottles have moved
since the versions listed below (check `THIRD-PARTY-NOTICES.txt`), and include it in the release
notes / repository at that tag. `THIRD-PARTY-NOTICES.txt` is generated per release from the actual
Homebrew formulae and receipts and is the authoritative full inventory.

## Copy-paste statement for the release page

```text
Splice vX.Y.Z for macOS includes free software covered by the GNU General Public License
(GPL) and GNU Lesser General Public License (LGPL). The macOS bundle carries Homebrew's
GPL-enabled libmpv and FFmpeg and their runtime libraries, including:

  mpv 0.42.0_1 (upstream 0.42.0) - libmpv.2.dylib
    Licence: GPL-2.0-or-later AND LGPL-2.1-or-later
    Source:  https://github.com/mpv-player/mpv/archive/refs/tags/v0.42.0.tar.gz
  FFmpeg 9.1 - libavcodec 63.24.100, libavformat 63.16.100, libavutil 61.19.100,
    libavfilter 12.8.100, libavdevice 63.5.100, libswresample 7.6.100, libswscale 10.5.100
    Licence: GPL-3.0-or-later (built with --enable-gpl --enable-version3 and x264/x265)
    Source:  https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz
  Rubber Band 4.0.0 - librubberband.3.dylib
    Licence: GPL-2.0-or-later
    Source:  https://breakfastquay.com/files/releases/rubberband-4.0.0.tar.bz2
  x264 r3222 - libx264.165.dylib
    Licence: GPL-2.0-or-later
    Source:  https://code.videolan.org/videolan/x264.git (revision r3222)
  x265 4.3 - libx265.217.dylib
    Licence: GPL-2.0-or-later
    Source:  https://github.com/Multicorewareinc/x265/releases/download/4.3/x265_4.3.tar.gz
  FriBidi 1.0.18 - libfribidi.0.dylib
    Licence: GPL-2.0-or-later AND LGPL-2.1-or-later
    Source:  https://github.com/fribidi/fribidi/releases/download/v1.0.18/fribidi-1.0.18.tar.xz
  gettext 1.0 - libintl.8.dylib
    Licence: GPL-3.0-or-later AND LGPL-2.1-or-later
    Source:  https://ftpmirror.gnu.org/gettext/gettext-1.0.tar.gz
  xz 5.8.5 - liblzma.5.dylib
    Licence: 0BSD AND GPL-2.0-or-later
    Source:  https://github.com/tukaani-project/xz/releases/download/v5.8.5/xz-5.8.5.tar.gz
  GLib 2.90.2 - libglib-2.0.0.dylib
    Licence: LGPL-2.1-or-later
    Source:  https://download.gnome.org/sources/glib/2.90/glib-2.90.2.tar.xz
  libbluray 1.5.0 - libbluray.4.dylib
    Licence: LGPL-2.1-or-later
    Source:  https://download.videolan.org/videolan/libbluray/1.5.0/libbluray-1.5.0.tar.xz
  libplacebo 7.387.0 - libplacebo.387.dylib
    Licence: LGPL-2.1-or-later
    Source:  https://code.videolan.org/videolan/libplacebo/-/archive/v7.387.0/libplacebo-v7.387.0.tar.bz2
  libudfread 1.2.0 - libudfread.3.dylib
    Licence: LGPL-2.1-or-later
    Source:  https://download.videolan.org/videolan/libudfread/libudfread-1.2.0.tar.xz
  lame 4.0 - libmp3lame.0.dylib
    Licence: LGPL-2.0-or-later
    Source:  https://downloads.sourceforge.net/project/lame/lame/4.0/lame-4.0.tar.gz
  mpg123 1.33.7 - libmpg123.0.dylib
    Licence: LGPL-2.1-only
    Source:  https://www.mpg123.de/download/mpg123-1.33.7.tar.bz2
  uchardet 0.0.8 - libuchardet.0.0.8.dylib
    Licence: MPL-1.1 OR GPL-2.0-or-later OR LGPL-2.1-or-later
    Source:  https://www.freedesktop.org/software/uchardet/releases/uchardet-0.0.8.tar.xz
  Graphite2 1.3.15 - libgraphite2.3.3.1.dylib
    Licence: GPL-2.0-or-later OR LGPL-2.1-or-later OR MPL-1.1+ OR MIT
    Source:  https://github.com/silnrsi/graphite/releases/download/1.3.15/graphite2-1.3.15.tgz

The complete inventory of every bundled library and Rust crate, with exact versions, licences,
copyright notices and full licence texts, is in THIRD-PARTY-NOTICES.txt (also inside the app at
Contents/Resources/THIRD-PARTY-NOTICES.txt and in this release's downloads).

Corresponding source code for the exact versions used in this release is available here:

  Splice vX.Y.Z source and build scripts:
    https://github.com/LeoSM-07/splice/tree/vX.Y.Z
    source archive: https://github.com/LeoSM-07/splice/archive/refs/tags/vX.Y.Z.tar.gz
  Bundled macOS libraries: the upstream sources listed above and the Homebrew recipes used to
    build them. The exact Homebrew formula files, versions, source URLs, checksums and build
    options for this release are recorded in THIRD-PARTY-NOTICES.txt and the repository's
    licence-generation metadata at the tag above.
  FFmpeg 9.1 build configuration (Homebrew formula): --enable-shared --enable-pthreads
    --enable-version3 --enable-ffplay --enable-gpl --enable-libsvtav1 --enable-libopus
    --enable-libx264 --enable-libmp3lame --enable-libdav1d --enable-libvmaf --enable-libvpx
    --enable-libx265 --enable-openssl --enable-videotoolbox --enable-audiotoolbox
    --disable-libxcb --disable-xlib --enable-neon
  mpv 0.42.0_1 build configuration (Homebrew formula): meson
    -Dbuild-date=false -Dhtml-build=enabled -Djavascript=enabled -Dlibmpv=true -Dlua=luajit
    -Dlibarchive=enabled -Duchardet=enabled -Dvulkan=enabled
  Splice build/package scripts: scripts/bundle-macos.sh and .github/workflows/release.yml in the
    source tag above.

If you would like a copy of any corresponding source, or need help rebuilding it, open an issue
at https://github.com/LeoSM-07/splice/issues (or contact the maintainer through GitHub). This
offer is valid for at least three years from the date this release was published.

The libraries above are distributed in the hope that they will be useful, but WITHOUT ANY
WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR
PURPOSE. See the GNU General Public License and GNU Lesser General Public License texts in
THIRD-PARTY-NOTICES.txt for details.
```

## Keeping it accurate at release time

- Run the notices generator at the tag (the release build uses the Homebrew bottles installed on
  the CI runner), commit/upload the generated `THIRD-PARTY-NOTICES.txt`, and check the versions in
  this offer against it. The versions above are the ones in this repository's 0.4.1 build
  (Homebrew bottles from December 2026); Homebrew updates bottles independently, so a later tag
  can legitimately carry newer patch versions.
- Keep the release tag, the tag's source archive and the release assets (including
  `THIRD-PARTY-NOTICES.txt` and `LICENSE`) available; don't delete tags or replace release
  binaries without keeping the matching notices.
- The offer also needs to reach people who only download the DMG: the in-bundle
  `Contents/Resources/THIRD-PARTY-NOTICES.txt` and the `THIRD-PARTY-NOTICES.txt` release asset
  cover that. Putting this statement in the release notes is the simplest way to put the written
  offer next to the download.
