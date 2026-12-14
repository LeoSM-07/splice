# Splice on Windows (preview)

Splice's desktop build now compiles for `x86_64-pc-windows-msvc`. This is a portable preview:
the shared UI, Jellyfin API, downloads/offline mode, Smart Downloads, profiles, playback state
machine and player screen are the same code as macOS; the Windows-specific pieces are listed
below. Expect sharp edges — the video path is the portable libmpv *software* renderer for now,
the in-app updater is off, and packaging/signing is a skeleton.

## What is wired up

| Area | Windows implementation | Files |
|---|---|---|
| Data directory | `%APPDATA%\Splice` (`Splice Dev` for dev builds), `SPLICE_HOME` override; update cache `%LOCALAPPDATA%\Splice\Updates` | `src/api.rs`, `src/update.rs` |
| File permissions | Per-user `%APPDATA%` ACLs; Unix `0600`/`0700` code is `cfg(unix)` gated. Tokens remain in `profiles.json` (Credential Manager migration is a TODO) | `src/profiles.rs`, `src/api.rs` |
| Open downloads folder | `explorer.exe <dir>`; labels say "Open in Explorer" | `src/downloads.rs`, `src/downloads_view.rs` |
| AC power check | `GetSystemPowerStatus` (`ACLineStatus == 1`) via `windows-sys` | `src/smart_downloads.rs` |
| Local time ("Ends at") | `FileTimeToSystemTime` + `SystemTimeToTzSpecificLocalTime` | `src/playback.rs` |
| Titlebar / chrome | Reserves `Cx::chrome_insets().trailing` for Rune's caption buttons in the titlebar row and player top bar; shortcut hints show `Ctrl+` instead of `⌘`; app icon from the master PNG via `rune::set_app_icon` | `src/view.rs`, `src/player_view.rs`, `src/lib.rs` |
| Now Playing / media keys | Windows Runtime `SystemMediaTransportControls` (play/pause/skip/next/previous/seek → `handle_remote`, metadata/timeline/artwork). Best effort: compiled/type-checked, not yet verified on Windows hardware; needs a Start-menu/AUMID-registered shortcut for full app identity in the media flyout | `src/now_playing.rs` (`mod win`) |
| Keep display awake | Rune's `KeepAwakeGuard::display` (Windows `SetThreadExecutionState` worker), reusing the same buffering-grace state machine as macOS | `src/now_playing.rs` |
| libmpv linking | `raw-dylib` import of `libmpv-2.dll` (no import library required); Apple framework links are `cfg(target_os = "macos")` gated | `src/mpv/ffi.rs`, `build.rs` |
| Video rendering | `MPV_RENDER_API_TYPE_SW` software renderer into a tightly packed BGRA `ByteFrame`, pushed with `NativeSurface::push_bytes`; D3D11VA decoding/WASAPI audio still come from libmpv | `src/mpv/windows.rs`, `src/mpv/mod.rs` |
| Updater | Disabled on Windows: palette row is dimmed ("Unavailable on Windows"), `update::config()` returns an error, `targets()` has no Windows target yet | `src/update.rs`, `src/lib.rs` |
| Tests | macOS-only updater tests are `cfg(target_os = "macos")` gated; `cargo test --lib` compiles/passes on the Windows CI job | `src/update.rs` |

## Prerequisites

- Windows 10/11 x64 with the **MSVC Build Tools** (`Visual Studio Build Tools` with "Desktop
  development with C++"; the linker `link.exe` and Windows SDK are needed).
- Rust **1.99.1** (the toolchain pinned by CI and release) with the `x86_64-pc-windows-msvc`
  target: `rustup toolchain install 1.99.1 --profile minimal --target x86_64-pc-windows-msvc`.
- A recent Windows x64 **libmpv** build that ships `libmpv-2.dll`. The CI job and the
  packaging script's default expect the layout from
  [shinchiro/mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake)
  `mpv-dev-x86_64-<date>-git-<hash>.7z` (or the equivalent zhongfly `mpv-dev-*.7z`), which
  contains `libmpv-2.dll` and headers. The build imports `libmpv-2.dll` by name at link time,
  so no `.lib`/`.dll.a` import library is needed; only the DLL has to be findable at runtime
  (next to `splice.exe`).
- Optional: `MPV_PREFIX` pointing at a directory containing `bin\libmpv-2.dll` or
  `libmpv-2.dll` (used by the packaging script and as a link-search hint).

> Note: recent libmpv Windows builds may link `vulkan-1.dll` for GPU rendering; Windows GPU
> drivers normally provide it. If libmpv fails to load with a missing `vulkan-1.dll`, install a
> recent graphics driver or ship the Vulkan loader next to `splice.exe`.

## Build and run

```powershell
rustup default 1.99.1
cargo build --release --target x86_64-pc-windows-msvc --bin splice
# Put libmpv-2.dll beside splice.exe (or anywhere on PATH):
Copy-Item $env:MPV_PREFIX\bin\libmpv-2.dll target\x86_64-pc-windows-msvc\release\
.\target\x86_64-pc-windows-msvc\release\splice.exe
```

Or use the packaging script (builds, stages, and zips with notices and licence):

```powershell
# After extracting mpv-dev-*.7z into C:\mpv (containing libmpv-2.dll)
$env:MPV_PREFIX = "C:\mpv"
.\scripts\bundle-windows.ps1 -Version 0.5.2
# -> dist\Splice-0.5.2-windows-x64.zip
```

Dev edition: `$env:SPLICE_EDITION = "dev"` before building (or `-Edition dev` to the script)
builds "Splice Dev" with its own `%APPDATA%\Splice Dev` data directory and no updater.

## Environment variables

| Variable | Meaning |
|---|---|
| `SPLICE_HOME` | Overrides the support directory (profiles, caches, downloads, settings). |
| `SPLICE_EDITION` | `dev` builds the dev edition; anything else is release. |
| `SPLICE_UPDATE_CACHE` | Overrides the update cache directory (unused while the updater is disabled). |
| `SPLICE_DEBUG` | Prints remote-command/now-playing/artwork debug lines. |
| `MPV_PREFIX` | Optional libmpv location for packaging (`bin\libmpv-2.dll` or `libmpv-2.dll`) and link search. |

## Data locations

- Support directory: `%APPDATA%\Splice` (dev: `%APPDATA%\Splice Dev`); override with
  `SPLICE_HOME`. Contains `profiles.json` (Jellyfin tokens in clear text, protected by the
  per-user profile ACL — TODO: move to Credential Manager via `rune::credentials`), `cache/`,
  `images/`, `downloads/`, `player.json`, `labs.json`, `series_prefs.json`, `smart.json`.
- Update staging cache (when a Windows updater lands): `%LOCALAPPDATA%\Splice\Updates`.

## Known gaps / next steps

1. **Video zero-copy path**: the default renderer is software (`MPV_RENDER_API_TYPE_SW` →
   `NativeSurface::push_bytes`), which works everywhere but costs a CPU colour convert/scale
   and one frame copy per frame. The intended zero-copy route is documented at the top of
   `src/mpv/windows.rs`: create a D3D11 `B8G8R8A8_UNORM` render-target texture with
   `D3D11_RESOURCE_MISC_SHARED_NTHANDLE` on a D3D11 device, use mpv's
   `MPV_RENDER_API_TYPE_D3D11` (`render_d3d11.h`, declared in `ffi.rs`; requires a recent
   libmpv) and push `rune::native_surface::windows::SharedTexture::from_d3d11_texture` with a
   producer fence and release signalling. Needs runtime testing on real Windows GPUs (hybrid
   adapter matching, resize, fence lifecycle) before becoming the default.
2. **SMTC verification**: the `now_playing::win` module compiles against `windows` 0.62 and
   mirrors the macOS presentation/artwork flow, but media-key behaviour and the media flyout
   have not been exercised on Windows hardware yet. Installer should create a Start-menu
   shortcut with an AppUserModelID for proper app identity.
3. **Updater**: not ported. `update::config()` fails closed on non-macOS, the palette row is
   dimmed, and the feed manifest has no `windows-x64` target. A Windows updater needs a
   manifest target, zip extraction, Authenticode (`WinVerifyTrust`) verification, and a
   detached swap-and-relaunch helper (running `.exe` images are locked).
4. **Packaging/signing/notices**: `scripts/bundle-windows.ps1` produces a portable zip; there
   is no signed installer yet (`scripts/windows-installer.nsi` is an untested NSIS skeleton).
   `THIRD-PARTY-NOTICES.txt` is generated from the macOS Homebrew inventory; a Windows edition
   of `scripts/notices.py` with the `libmpv-2.dll` inventory/licence text (and source offer)
   is still needed before distributing binaries. Exe icon resource embedding (`rc.exe`/`.ico`)
   is not wired yet; window/taskbar icons come from `rune::set_app_icon`.
5. **Testing**: `cargo check --lib --tests`/`cargo test --lib` run on `windows-latest` in
   `.github/workflows/windows.yml` and were cross-checked locally against a stubbed native
   build graph; runtime playback, high-DPI/titlebar layout, downloads watcher, and SMTC still
   need a real Windows QA pass.

## CI

`.github/workflows/windows.yml` runs on pushes to `main` and pull requests touching Rust/build
files, with no secrets: Rust 1.99.1, a SHA-256-pinned libmpv dev archive (for the test binary's
runtime DLL), `cargo check --lib --tests`, `cargo test --lib`, and `cargo build --bin splice`.
The release workflow is still macOS-only.
