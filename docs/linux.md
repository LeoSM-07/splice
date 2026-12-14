# Splice on Linux

Splice's desktop UI (Rune + wgpu) and libmpv playback run on Linux with a small set of
platform-specific pieces: XDG data/cache paths, an MPRIS 2.2 player for media keys and desktop
media widgets, Rune's keep-awake hold, `xdg-open`/sysfs shell integration, and a Linux mpv
render path behind the same `mpv::Player` API as macOS.

Linux support is new. The shared app compiles and tests on Ubuntu 24.04 (see
`.github/workflows/linux.yml`); video presentation, MPRIS and packaging should be checked on
real desktops before treating Linux builds as a stable release channel.

## Build

Requirements:

- Rust 1.99.1 (the toolchain pinned for releases; edition 2024).
- `pkg-config`, a C compiler/linker (`build-essential` on Debian/Ubuntu, `gcc` on Fedora).
- libmpv development files:
  - Debian/Ubuntu: `sudo apt-get install libmpv-dev pkg-config build-essential`
  - Fedora: `sudo dnf install mpv-libs-devel pkgconf-pkg-config gcc`
  - Arch: `sudo pacman -S mpv pkgconf base-devel`
- At runtime: a Vulkan driver (Mesa RADV/ANV, NVIDIA) because Rune's Linux wgpu backend uses
  Vulkan. Mesa's `lavapipe` (`mesa-vulkan-drivers`) works as a CPU fallback.

```sh
cargo build --release
./target/release/splice
```

`build.rs` discovers libmpv through `pkg-config --libs-only-L mpv` when `MPV_PREFIX` is unset
and falls back to the linker's standard library directories. To build against a libmpv in a
custom prefix:

```sh
MPV_PREFIX=/path/to/mpv cargo build --release
```

Build flavours are unchanged: `SPLICE_EDITION=dev` produces the "Splice Dev" edition (separate
XDG directory, updater off, build stamp in the window title).

## Runtime behaviour

### Data and cache directories

- Support/data directory: `${XDG_DATA_HOME:-~/.local/share}/splice` (dev:
  `splice-dev`), created `0700`. `SPLICE_HOME` overrides it exactly as on macOS. Profiles,
  API cache, images and downloads all live under it; `profiles.json` is still written atomically
  with mode `0600`.
- Cache directory for playback artwork and update staging:
  `${XDG_CACHE_HOME:-~/.cache}/splice` (`artwork/`, `Updates/`).

### Video presentation

`src/mpv/linux.rs` provides two paths behind the existing `mpv::Player` API:

1. **Zero-copy dmabuf (default when available):** `src/mpv/linux_dmabuf.rs` opens the Vulkan
   render node, creates a GBM buffer whose `(fourcc, modifier)` comes from Rune's
   `native_surface::linux::import_formats()`, imports it into an EGL/GLES2 texture/FBO, renders
   with libmpv's OpenGL render API and pushes it through `NativeSurface::push_dmabuf`.
   EGL, GLES and GBM are loaded with `dlopen`, so no EGL/GBM development packages are needed.
   **This path is untested on real GPUs in the environment where it was written**; if setup
   fails (no EGL/GBM, no dmabuf-capable Vulkan device, no render node permissions for the
   logged-in user) it automatically falls back to the software renderer.
2. **Software fallback (always available):** `MPV_RENDER_API_TYPE_SW` renders `bgr0` frames on
   a dedicated thread, converts them to opaque `Bgra` `ByteFrame`s and pushes them with
   `NativeSurface::push_bytes`. It works on any Vulkan/CPU setup and under Flatpak, at the cost
   of CPU scaling/copying; output is capped at 1920 px wide.

Set `SPLICE_LINUX_VIDEO=sw` to force the software renderer if the zero-copy path misbehaves on a
particular driver. `SPLICE_DEBUG=1` prints which path was chosen to stderr.

Audio output is handled by libmpv (PipeWire/PulseAudio/ALSA); hardware decode uses libmpv's
`hwdec=auto-safe` (VAAPI/NVDEC where available). Subtitles use libmpv's normal OSD path.

### Now Playing and media keys (MPRIS)

`src/now_playing_linux.rs` serves `org.mpris.MediaPlayer2.splice` with
`org.mpris.MediaPlayer2` and `org.mpris.MediaPlayer2.Player` on the session bus. It publishes
title, artist/album (series/season/episode for episodes), track id, length and cached artwork
(`mpris:artUrl` written under the XDG cache), PlaybackStatus, Rate, Position, `Can*` flags,
`PropertiesChanged` and `Seeked`, and wires Play/Pause/PlayPause/Next/Previous/Seek/SetPosition/
Stop back into the player. GNOME Shell, KDE Plasma and `playerctl` can control playback through
it. If the session bus is unavailable the worker silently stays idle.

Display sleep is inhibited while video is actively playing through Rune's cross-platform
`rune::KeepAwakeGuard::display` (logind/portal/ScreenSaver on Linux), keeping the same
buffering-grace logic as macOS.

### Shell integration and UI

- "Open in folder" launches `xdg-open` on the downloads directory.
- Smart Downloads' AC-power check reads `/sys/class/power_supply` (`Mains`/`USB`/`AC` online
  and `Battery` charging/full); a machine with no power supplies is treated as on power.
- Linux uses Rune's own titlebar frame (`Titlebar::own_frame(true)`) so there is no double
  titlebar on KDE/Sway/X11, and clears both `leading` and `trailing` `ChromeInsets` so caption
  buttons never overlap the search/account controls.
- Shortcut hints show `Ctrl+` instead of `⌘` outside macOS.
- "Ends at" local time uses `libc::localtime_r`, which is correct on glibc and musl (including
  32-bit/time64 ABIs).

### Updates

The in-app updater is disabled on Linux (`update::config` reports "updates are managed by your
package manager"). Distribute updates through Flatpak, a distro package or AppImage; a Linux
self-updater (AppImage swap or `rune-update`) is not implemented yet.

## Packaging skeleton

`packaging/linux/` contains starting points, not a tested release pipeline:

- `app.splice.desktop.desktop`: desktop entry (`Exec=splice`, `Icon=app.splice.desktop`).
- `app.splice.desktop.metainfo.xml`: AppStream metadata.
- `flatpak/app.splice.desktop.yml`: Flatpak manifest skeleton. The runtime does not ship
  libmpv, so the manifest builds it as a module; permissions requested are network, Wayland /
  fallback X11, PulseAudio, DRI (`--device=dri`) and IPC. Test MPRIS, `xdg-open` (portal) and
  downloads-folder access under Flatpak before publishing.
- `appimage/build.sh`: AppImage skeleton that stages the binary, desktop file, icon, licence and
  notices; it expects `appimagetool` and a libmpv/FFmpeg stack you are prepared to redistribute
  under LGPL/GPL (see `docs/licensing.md` and `docs/SOURCE-OFFER.md`).

Icons can be produced from `macos/AppIcon.svg` / `macos/AppIcon-1024.png` into
`hicolor/<size>x<size>/apps/app.splice.desktop.png`. Linux licence notices are not yet generated
by `scripts/notices.py`; if you bundle libmpv/FFmpeg in an AppImage or Flatpak, add the
corresponding native-library inventory and source offer before distributing.

## Testing

```sh
cargo check
cargo test --lib
```

On Linux CI, `.github/workflows/linux.yml` installs `libmpv-dev` and runs `cargo test --lib`
and a release build on `ubuntu-24.04`. Headless scenes (`--list-scenes`, `--scene`, `--snap`)
work on Linux with Mesa's software Vulkan (`xvfb-run` if there is no Wayland/X11 display).
