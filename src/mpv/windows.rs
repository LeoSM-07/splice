//! Windows rendering backend for libmpv into a Rune `NativeSurface`.
//!
//! Primary path: **zero-copy Direct3D 11**. libmpv decodes with its normal Windows stack
//! (D3D11VA hardware decoding on the same device via `hwdec=auto-safe`, WASAPI audio) and its
//! `MPV_RENDER_API_TYPE_D3D11` renderer (`ffi.rs`/`render_d3d11.h`, present in upstream mpv
//! 0.41+/0.42+ and in the pinned Windows libmpv build) draws each frame straight into a shared
//! `ID3D11Texture2D` (`B8G8R8A8_UNORM`, `D3D11_RESOURCE_MISC_SHARED_NTHANDLE`). That texture is
//! on the same DXGI adapter as Rune's D3D12 device (`rune::native_surface::windows::adapter_luid`).
//! A shared `ID3D11Fence` is signalled after the render and attached as a `ProducerFence`, so
//! Rune's D3D12 queue waits on the GPU before copying the frame into its own texture; a small
//! ring of shared textures is recycled via `SharedTexture::on_release` once Rune's GPU copy has
//! finished. Pixels never touch system RAM.
//!
//! Automatic fallback: if the D3D11 device/adapter/render context cannot be created, or the
//! shared frame is rejected/fails at runtime, the render thread switches to the portable software
//! renderer (`MPV_RENDER_API_TYPE_SW`): libmpv renders into a CPU BGRA buffer which is pushed as
//! a `ByteFrame` through `NativeSurface::push_bytes`. Set `SPLICE_MPV_RENDER=sw` to force the
//! software path for troubleshooting.

use super::ffi::*;
use super::{Handle, error, get};
use rune::NativeSurface;
use rune::native_surface::windows::{SharedTexture, adapter_luid};
use rune::native_surface::{ByteFrame, ColorInfo, Format, ProducerFence};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_FENCE_FLAG_SHARED, D3D11_RESOURCE_MISC_SHARED_NTHANDLE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device,
    ID3D11Device5, ID3D11DeviceContext, ID3D11DeviceContext4, ID3D11Fence, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::core::{Interface, PCWSTR};

/// Number of shared D3D11 render targets cycled between the mpv render thread and Rune.
const D3D_SLOTS: usize = 4;
/// How long a frame waits for a free ring slot before being dropped (latest-wins).
const SLOT_WAIT: Duration = Duration::from_millis(250);

unsafe extern "C" fn on_update(ctx: *mut c_void) {
    // SAFETY: `ctx` is the Arc pointer passed to mpv_render_context_set_update_callback, kept
    // alive by the render thread until after `mpv_render_context_free`.
    let wake = unsafe { &*(ctx as *const (Mutex<bool>, Condvar)) };
    *wake.0.lock().unwrap() = true;
    wake.1.notify_all();
}

pub(super) fn render_thread(
    mpv: Arc<Handle>,
    quit: Arc<AtomicBool>,
    wake: Arc<(Mutex<bool>, Condvar)>,
    surface: NativeSurface,
    ready: std::sync::mpsc::Sender<Result<(), String>>,
) {
    let force_sw = std::env::var("SPLICE_MPV_RENDER")
        .map(|v| v.eq_ignore_ascii_case("sw"))
        .unwrap_or(false);
    let mut ready = Some(ready);
    if !force_sw {
        match D3d::new(&mpv) {
            Ok(mut d3d) => {
                unsafe {
                    mpv_render_context_set_update_callback(
                        d3d.rctx,
                        Some(on_update),
                        Arc::as_ptr(&wake) as *mut c_void,
                    );
                }
                if let Some(tx) = ready.take() {
                    let _ = tx.send(Ok(()));
                }
                let result = d3d_loop(&mpv, &quit, &wake, &surface, &mut d3d);
                d3d.shutdown();
                match result {
                    Ok(()) => return,
                    Err(e) => {
                        if quit.load(Ordering::SeqCst) { return; }
                        eprintln!("splice: D3D11 video renderer failed ({e}); falling back to software rendering");
                    }
                }
            }
            Err(e) => {
                if quit.load(Ordering::SeqCst) { return; }
                eprintln!("splice: D3D11 video renderer unavailable ({e}); using software rendering");
            }
        }
    }
    sw_render_thread(&mpv, &quit, &wake, &surface, ready.take());
}

// ── Zero-copy Direct3D 11 path ─────────────────────────────────────────────────────────

struct Slot {
    texture: ID3D11Texture2D,
    base: SharedTexture,
    released: Arc<AtomicBool>,
}

struct D3d {
    device: ID3D11Device,
    context4: ID3D11DeviceContext4,
    fence: ID3D11Fence,
    fence_handle: Option<HANDLE>,
    fence_name: String,
    fence_value: u64,
    rctx: *mut mpv_render_context,
    slots: Vec<Slot>,
    slot_size: (u32, u32),
}

impl D3d {
    fn new(mpv: &Handle) -> Result<D3d, String> {
        let (high, low) = adapter_luid()
            .ok_or("Rune's D3D12 adapter is not ready yet")?;
        // SAFETY: creates a DXGI 1.1 factory on a live COM apartment.
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }
            .map_err(|e| format!("CreateDXGIFactory1: {e}"))?;
        let mut adapter = None;
        let mut index = 0u32;
        loop {
            // SAFETY: `factory` is a live IDXGIFactory1; EnumAdapters1 returns DXGI_ERROR_NOT_FOUND at the end.
            match unsafe { factory.EnumAdapters1(index) } {
                Ok(a) => {
                    // SAFETY: plain descriptor query on a live adapter.
                    let desc = unsafe { a.GetDesc1() }
                        .map_err(|e| format!("adapter description: {e}"))?;
                    if desc.AdapterLuid.HighPart == high && desc.AdapterLuid.LowPart == low {
                        adapter = Some(a);
                        break;
                    }
                }
                Err(_) => break,
            }
            index += 1;
        }
        let adapter = adapter.ok_or("no DXGI adapter matches Rune's D3D12 adapter")?;

        // Feature level 11 is what mpv's D3D11 renderer targets; 10.0 is a fallback for very old GPUs.
        let feature_levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_0];
        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        let mut level = D3D_FEATURE_LEVEL_11_0;
        // SAFETY: `adapter` is live; out-pointers are valid; explicit adapter requires DRIVER_TYPE_UNKNOWN.
        unsafe {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                windows::Win32::Foundation::HMODULE(std::ptr::null_mut()),
                flags,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                Some(&mut level),
                Some(&mut context),
            )
        }
        .map_err(|e| format!("D3D11CreateDevice: {e}"))?;
        let device = device.ok_or("D3D11CreateDevice returned no device")?;
        let context = context.ok_or("D3D11CreateDevice returned no immediate context")?;
        let device5: ID3D11Device5 = device.cast().map_err(|e| format!("ID3D11Device5: {e}"))?;
        let context4: ID3D11DeviceContext4 = context
            .cast()
            .map_err(|e| format!("ID3D11DeviceContext4: {e}"))?;

        // Shared timeline fence: one named fence per producer; each frame signals the next value.
        let mut fence: Option<ID3D11Fence> = None;
        // SAFETY: live ID3D11Device5, valid out-pointer, D3D11_FENCE_FLAG_SHARED for cross-API sharing.
        unsafe { device5.CreateFence(0, D3D11_FENCE_FLAG_SHARED, &mut fence) }
            .map_err(|e| format!("create D3D11 shared fence: {e}"))?;
        let fence = fence.ok_or("create D3D11 shared fence: null object")?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let fence_name = format!("Local\\SpliceMpvFence-{}-{nanos}", std::process::id());
        let wide: Vec<u16> = fence_name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: named shared handle from a shared fence; the handle stays open for the fence's life.
        let fence_handle = unsafe {
            fence.CreateSharedHandle(None, GENERIC_ALL.0, PCWSTR(wide.as_ptr()))
        }
        .map_err(|e| format!("share D3D11 fence: {e}"))?;

        let api = MPV_RENDER_API_TYPE_D3D11;
        let mut init = mpv_d3d11_init_params { device: device.as_raw() };
        let mut advanced: i32 = 1;
        let mut params = [
            mpv_render_param { type_: MPV_RENDER_PARAM_API_TYPE, data: api.as_ptr() as *mut c_void },
            mpv_render_param {
                type_: MPV_RENDER_PARAM_D3D11_INIT_PARAMS,
                data: (&mut init as *mut mpv_d3d11_init_params).cast(),
            },
            mpv_render_param {
                type_: MPV_RENDER_PARAM_ADVANCED_CONTROL,
                data: (&mut advanced as *mut i32).cast(),
            },
            mpv_render_param { type_: MPV_RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
        ];
        let mut rctx = std::ptr::null_mut();
        // SAFETY: `mpv` is the live client handle; `device` outlives the call and mpv adds its own ref.
        let rc = unsafe { mpv_render_context_create(&mut rctx, mpv.0, params.as_mut_ptr()) };
        if rc < 0 {
            // SAFETY: `fence_handle` came from a successful CreateSharedHandle above.
            unsafe { let _ = CloseHandle(fence_handle); }
            return Err(format!("mpv D3D11 render context: {}", error(rc)));
        }
        let mut d3d = D3d {
            device,
            context4,
            fence,
            fence_handle: Some(fence_handle),
            fence_name,
            fence_value: 0,
            rctx,
            slots: Vec::new(),
            slot_size: (0, 0),
        };
        // Probe NT shared-texture creation now, before telling Player::start that the D3D11
        // renderer is ready: if sharing is unsupported for any reason, drop the D3D state and let
        // render_thread fall back cleanly to the software renderer.
        if let Err(e) = d3d.ensure_slots(16, 16) {
            d3d.shutdown();
            return Err(format!("shared D3D11 texture probe failed: {e}"));
        }
        d3d.slots.clear();
        d3d.slot_size = (0, 0);
        Ok(d3d)
    }

    fn shutdown(&mut self) {
        if !self.rctx.is_null() {
            // SAFETY: render context was created by mpv_render_context_create and freed once here.
            unsafe { mpv_render_context_free(self.rctx); }
            self.rctx = std::ptr::null_mut();
        }
        // Drop shared textures before closing the fence handle they may reference.
        self.slots.clear();
        if let Some(handle) = self.fence_handle.take() {
            // SAFETY: handle was returned by ID3D11Fence::CreateSharedHandle and is closed once.
            unsafe { let _ = CloseHandle(handle); }
        }
    }

    fn ensure_slots(&mut self, width: u32, height: u32) -> Result<(), String> {
        if self.slot_size == (width, height) && !self.slots.is_empty() { return Ok(()); }
        self.slots.clear();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0 as u32,
        };
        let mut slots = Vec::with_capacity(D3D_SLOTS);
        for _ in 0..D3D_SLOTS {
            let mut tex: Option<ID3D11Texture2D> = None;
            // SAFETY: live device, valid descriptor, no initial data, valid out-pointer.
            unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut tex)) }
                .map_err(|e| format!("create shared D3D11 video texture: {e}"))?;
            let tex = tex.ok_or("create shared D3D11 video texture: null object")?;
            let base = SharedTexture::from_d3d11_texture(&tex, 0)
                .map_err(|e| format!("share D3D11 video texture: {e}"))?;
            slots.push(Slot { texture: tex, base, released: Arc::new(AtomicBool::new(true)) });
        }
        self.slots = slots;
        self.slot_size = (width, height);
        Ok(())
    }
}

impl Drop for D3d {
    fn drop(&mut self) { self.shutdown(); }
}

fn d3d_loop(
    mpv: &Arc<Handle>,
    quit: &Arc<AtomicBool>,
    wake: &Arc<(Mutex<bool>, Condvar)>,
    surface: &NativeSurface,
    d3d: &mut D3d,
) -> Result<(), String> {
    let mut frame_id = 0u64;
    // Wakes the render thread when Rune finishes copying a shared texture (on_release).
    let release_wake: Arc<(Mutex<()>, Condvar)> = Arc::new((Mutex::new(()), Condvar::new()));
    loop {
        {
            let (lock, cv) = &**wake;
            let mut flag = lock.lock().unwrap();
            while !*flag && !quit.load(Ordering::SeqCst) {
                flag = cv.wait_timeout(flag, Duration::from_millis(250)).unwrap().0;
            }
            *flag = false;
        }
        if quit.load(Ordering::SeqCst) { return Ok(()); }
        if let Some(err) = surface.last_error() {
            if !err.is_empty() {
                return Err(format!("Rune rejected shared video frame: {err}"));
            }
        }
        // SAFETY: render context is live on this thread; update is allowed from the render thread.
        if unsafe { mpv_render_context_update(d3d.rctx) } & MPV_RENDER_UPDATE_FRAME == 0 {
            continue;
        }

        let dim = |k: &str| get(mpv, k).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
        let (mut w, mut h) = (dim("dwidth"), dim("dheight"));
        if w <= 0 || h <= 0 { continue; }
        if w > 3840 { h = h * 3840 / w; w = 3840; }
        w &= !1;
        h &= !1;
        if w <= 0 || h <= 0 { continue; }
        d3d.ensure_slots(w as u32, h as u32)?;

        // Pick a slot Rune has finished reading; wait briefly, then drop the frame if all are busy
        // (latest-wins, keeping audio and the mpv core moving when the window is hidden/paused).
        let deadline = Instant::now() + SLOT_WAIT;
        let idx = loop {
            if let Some(i) = d3d.slots.iter().position(|s| s.released.load(Ordering::Acquire)) {
                break Some(i);
            }
            if quit.load(Ordering::SeqCst) { return Ok(()); }
            if Instant::now() >= deadline { break None; }
            let (lock, cv) = &*release_wake;
            let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            let _ = cv.wait_timeout(guard, Duration::from_millis(20));
        };
        let Some(idx) = idx else {
            // No frame consumed: tell mpv it was swapped so the next update still arrives.
            // SAFETY: render context is live on this thread.
            unsafe { mpv_render_context_report_swap(d3d.rctx); }
            continue;
        };

        let released = d3d.slots[idx].released.clone();
        released.store(false, Ordering::Release);
        let mut fbo = mpv_d3d11_fbo {
            // SAFETY: `texture` is a live ID3D11Texture2D created on d3d.device.
            tex: d3d.slots[idx].texture.as_raw(),
        };
        let mut render_params = [
            mpv_render_param {
                type_: MPV_RENDER_PARAM_D3D11_FBO,
                data: (&mut fbo as *mut mpv_d3d11_fbo).cast(),
            },
            mpv_render_param { type_: MPV_RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
        ];
        // SAFETY: live render context and render target on the same device.
        let rc = unsafe { mpv_render_context_render(d3d.rctx, render_params.as_mut_ptr()) };
        if rc < 0 {
            released.store(true, Ordering::Release);
            return Err(format!("mpv D3D11 render: {}", error(rc)));
        }
        d3d.fence_value = d3d
            .fence_value
            .checked_add(1)
            .ok_or("D3D11 fence timeline overflow")?;
        let signal = d3d.fence_value;
        // SAFETY: mpv submitted its render into the immediate context; Signal orders after it.
        if let Err(e) = unsafe { d3d.context4.Signal(&d3d.fence, signal) } {
            released.store(true, Ordering::Release);
            return Err(format!("signal D3D11 shared fence: {e}"));
        }
        // SAFETY: flush submits mpv's render and the fence signal to the GPU.
        unsafe { d3d.context4.Flush(); }

        let fence = match ProducerFence::from_d3d12_named_fence(&d3d.fence_name, signal) {
            Ok(f) => f,
            Err(e) => {
                released.store(true, Ordering::Release);
                return Err(e);
            }
        };
        let frame_released = released.clone();
        let frame_wake = release_wake.clone();
        let frame = d3d.slots[idx].base.clone()
            .with_producer_fence(fence)
            .on_release(move || {
                frame_released.store(true, Ordering::Release);
                let _guard = frame_wake.0.lock().unwrap_or_else(|e| e.into_inner());
                frame_wake.1.notify_all();
            });
        frame_id += 1;
        if let Err(e) = surface.push_shared(frame, frame_id) {
            released.store(true, Ordering::Release);
            return Err(format!("push shared video frame: {e}"));
        }
        // SAFETY: render context is live on this thread; marks the frame presented to mpv.
        unsafe { mpv_render_context_report_swap(d3d.rctx); }
    }
}

// ── Software fallback (`MPV_RENDER_API_TYPE_SW`) ───────────────────────────────────────

fn sw_render_thread(
    mpv: &Arc<Handle>,
    quit: &Arc<AtomicBool>,
    wake: &Arc<(Mutex<bool>, Condvar)>,
    surface: &NativeSurface,
    ready: Option<std::sync::mpsc::Sender<Result<(), String>>>,
) {
    unsafe {
        let api = MPV_RENDER_API_TYPE_SW;
        let mut advanced: i32 = 1;
        let mut params = [
            mpv_render_param { type_: MPV_RENDER_PARAM_API_TYPE, data: api.as_ptr() as *mut c_void },
            mpv_render_param { type_: MPV_RENDER_PARAM_ADVANCED_CONTROL, data: (&mut advanced as *mut i32).cast() },
            mpv_render_param { type_: MPV_RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
        ];
        let mut rctx = std::ptr::null_mut();
        let rc = mpv_render_context_create(&mut rctx, mpv.0, params.as_mut_ptr());
        if rc < 0 {
            let msg = format!("mpv render: {}", error(rc));
            eprintln!("splice: software video renderer unavailable ({msg})");
            if let Some(tx) = ready { let _ = tx.send(Err(msg)); }
            return;
        }
        mpv_render_context_set_update_callback(rctx, Some(on_update), Arc::as_ptr(wake) as *mut c_void);
        if let Some(tx) = ready { let _ = tx.send(Ok(())); }

        // Scratch surface mpv renders into. Kept across frames and grown/re-aligned (64-byte
        // aligned pointer and 64-byte stride are what mpv's SW renderer asks for its fast SIMD
        // paths). `scratch.len()` is always at least `stride * height + 64`.
        let mut scratch: Vec<u8> = Vec::new();
        let mut frame_id: u64 = 0;

        loop {
            {
                let (lock, cv) = &**wake;
                let mut flag = lock.lock().unwrap();
                while !*flag && !quit.load(Ordering::SeqCst) {
                    flag = cv.wait_timeout(flag, Duration::from_millis(250)).unwrap().0;
                }
                *flag = false;
            }
            if quit.load(Ordering::SeqCst) { break; }
            if mpv_render_context_update(rctx) & MPV_RENDER_UPDATE_FRAME == 0 { continue; }

            // Render at the video's display size, capped at 4K width, like the macOS backend.
            let dim = |k: &str| get(mpv, k).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
            let (mut w, mut h) = (dim("dwidth"), dim("dheight"));
            if w <= 0 || h <= 0 { continue; }
            if w > 3840 { h = h * 3840 / w; w = 3840; }
            w &= !1;
            h &= !1;
            if w <= 0 || h <= 0 { continue; }

            let row_bytes = (w as usize) * 4;
            let stride = (row_bytes + 63) & !63;
            let needed = stride * (h as usize) + 64;
            if scratch.len() < needed { scratch.resize(needed, 0); }
            let base = scratch.as_mut_ptr() as usize;
            let offset = (64 - (base & 63)) & 63;
            let pixels = (base + offset) as *mut u8;

            let mut size = [w, h];
            let format = c"bgr0"; // bytes in memory: B, G, R, 0 — matches Rune's `Format::Bgra`.
            let mut stride_arg: usize = stride;
            let mut render_params = [
                mpv_render_param { type_: MPV_RENDER_PARAM_SW_SIZE, data: size.as_mut_ptr().cast() },
                mpv_render_param { type_: MPV_RENDER_PARAM_SW_FORMAT, data: format.as_ptr() as *mut c_void },
                mpv_render_param { type_: MPV_RENDER_PARAM_SW_STRIDE, data: (&mut stride_arg as *mut usize).cast() },
                mpv_render_param { type_: MPV_RENDER_PARAM_SW_POINTER, data: pixels.cast() },
                mpv_render_param { type_: MPV_RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
            ];
            let rc = mpv_render_context_render(rctx, render_params.as_mut_ptr());
            if rc < 0 {
                // Drop this update and wait for the next one rather than spinning.
                continue;
            }

            // Rune's `ByteFrame` expects tightly packed BGRA (no row padding) with an opaque
            // alpha channel; mpv's "bgr0" leaves the fourth byte undefined/zero.
            let mut out = vec![0u8; row_bytes * (h as usize)];
            let src_base = pixels as *const u8;
            for y in 0..(h as usize) {
                let src = std::slice::from_raw_parts(src_base.add(y * stride), row_bytes);
                let dst = &mut out[y * row_bytes..(y + 1) * row_bytes];
                dst.copy_from_slice(src);
                for px in dst.chunks_exact_mut(4) {
                    px[3] = 0xff;
                }
            }
            let frame = ByteFrame {
                width: w as u32,
                height: h as u32,
                format: Format::Bgra,
                color: ColorInfo::default(),
                planes: [out, Vec::new()],
            };
            frame_id += 1;
            let _ = surface.push_bytes(frame, frame_id);
            mpv_render_context_report_swap(rctx);
        }

        mpv_render_context_free(rctx);
    }
}
