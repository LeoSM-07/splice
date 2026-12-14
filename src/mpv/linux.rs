//! Linux video presentation for libmpv.
//!
//! The macOS renderer draws with libmpv's OpenGL render API into an IOSurface and hands Rune
//! a zero-copy `CVPixelBuffer`. Linux has no such system surface in common across Wayland, X11,
//! NVIDIA and Mesa, so the portable path renders with libmpv's **software** render API
//! (`MPV_RENDER_API_TYPE_SW`) into a `bgr0` buffer, fixes the unused fourth byte to opaque alpha
//! and pushes a `Bgra` `ByteFrame` into Rune's `NativeSurface` (`push_bytes`). Rune uploads it to
//! a GPU texture and composites it like any other surface. This works on every Vulkan/GL/CPU
//! backend and inside Flatpak, at the cost of a CPU colour conversion and copy per frame; the
//! render size is capped below 1920 px wide so it stays usable on typical CPUs.

#[path = "linux_dmabuf.rs"]
mod dmabuf;

use super::{Handle, error, get};
use crate::mpv::ffi::*;
use rune::NativeSurface;
use rune::native_surface::{ByteFrame, ColorInfo, Format};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

pub(super) unsafe extern "C" fn on_update(ctx: *mut c_void) {
    // SAFETY: `ctx` is the `wake` Arc leaked for the lifetime of the render context.
    let wake = unsafe { &*(ctx as *const (Mutex<bool>, Condvar)) };
    *wake.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    wake.1.notify_one();
}

/// The widest frame the software renderer scales to. libmpv's software path converts, scales
/// and draws subtitles on one CPU thread; 1080p output above this gets slow quickly.
const MAX_WIDTH: i32 = 1920;

/// Chooses the Linux presentation path. `SPLICE_LINUX_VIDEO=sw` forces the software renderer;
/// otherwise the zero-copy EGL/GBM/dmabuf path is tried first and falls back to software if its
/// setup fails (no Vulkan dmabuf import, no EGL/GBM, no render node, ...).
pub(super) fn render_thread(
    mpv: Arc<Handle>,
    quit: Arc<AtomicBool>,
    wake: Arc<(Mutex<bool>, Condvar)>,
    surface: NativeSurface,
    ready: std::sync::mpsc::Sender<Result<(), String>>,
) {
    let force_software = std::env::var("SPLICE_LINUX_VIDEO")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "sw" | "software"))
        .unwrap_or(false);
    if !force_software {
        match dmabuf::try_render(mpv.clone(), quit.clone(), wake.clone(), surface.clone(), ready.clone()) {
            Ok(()) => return,
            Err(e) => {
                if crate::api::env_os("SPLICE_DEBUG").is_some() {
                    eprintln!("splice: Linux dmabuf video unavailable ({e}); using the software renderer");
                }
            }
        }
    }
    software_render_thread(mpv, quit, wake, surface, ready);
}

fn software_render_thread(
    mpv: Arc<Handle>,
    quit: Arc<AtomicBool>,
    wake: Arc<(Mutex<bool>, Condvar)>,
    surface: NativeSurface,
    ready: std::sync::mpsc::Sender<Result<(), String>>,
) {
    unsafe {
        let api = c"sw";
        let mut params = [
            mpv_render_param { type_: MPV_RENDER_PARAM_API_TYPE, data: api.as_ptr() as *mut c_void },
            mpv_render_param { type_: MPV_RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
        ];
        let mut rctx = std::ptr::null_mut();
        let rc = mpv_render_context_create(&mut rctx, mpv.0, params.as_mut_ptr());
        if rc < 0 || rctx.is_null() {
            let _ = ready.send(Err(format!("mpv render: {}", if rc < 0 { error(rc) } else { "no context".into() })));
            return;
        }
        mpv_render_context_set_update_callback(rctx, Some(on_update), Arc::as_ptr(&wake) as *mut c_void);
        let _ = ready.send(Ok(()));

        let mut frame_id: u64 = 0;
        loop {
            {
                let (lock, cv) = &*wake;
                let mut flag = lock.lock().unwrap_or_else(|e| e.into_inner());
                while !*flag && !quit.load(Ordering::SeqCst) {
                    flag = cv.wait_timeout(flag, std::time::Duration::from_millis(250)).unwrap_or_else(|e| e.into_inner()).0;
                }
                *flag = false;
            }
            if quit.load(Ordering::SeqCst) { break; }
            if mpv_render_context_update(rctx) & MPV_RENDER_UPDATE_FRAME == 0 { continue; }

            // Render at the video's display size, aligned to 16 px so the packed stride is a
            // multiple of 64 bytes (libmpv's fast SIMD path), and capped at MAX_WIDTH.
            let dim = |k: &str| get(&mpv, k).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
            let (mut w, mut h) = (dim("dwidth"), dim("dheight"));
            if w <= 0 || h <= 0 {
                // No video yet (or audio only).
                continue;
            }
            if w > MAX_WIDTH { h = (h as i64 * MAX_WIDTH as i64 / w as i64) as i32; w = MAX_WIDTH; }
            w &= !15;
            h &= !1;
            if w <= 0 || h <= 0 { continue; }

            let stride = (w as usize) * 4;
            let mut pixels = vec![0u8; stride * h as usize];
            let mut size = [w, h];
            let format = c"bgr0";
            let mut stride_arg = stride;
            let mut rp = [
                mpv_render_param { type_: MPV_RENDER_PARAM_SW_SIZE, data: size.as_mut_ptr().cast() },
                mpv_render_param { type_: MPV_RENDER_PARAM_SW_FORMAT, data: format.as_ptr() as *mut c_void },
                mpv_render_param { type_: MPV_RENDER_PARAM_SW_STRIDE, data: (&mut stride_arg as *mut usize).cast() },
                mpv_render_param { type_: MPV_RENDER_PARAM_SW_POINTER, data: pixels.as_mut_ptr().cast() },
                mpv_render_param { type_: MPV_RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
            ];
            let rc = mpv_render_context_render(rctx, rp.as_mut_ptr());
            if rc < 0 { continue; }

            // `bgr0`'s fourth byte is undefined (usually 0); Rune's BGRA shader multiplies RGB
            // by alpha, so make every pixel opaque before handing it over.
            for px in pixels.chunks_exact_mut(4) { px[3] = 255; }
            frame_id += 1;
            let frame = ByteFrame::new(
                w as u32,
                h as u32,
                Format::Bgra,
                ColorInfo::default(),
                [pixels, Vec::new()],
            );
            let _ = surface.push_bytes(frame, frame_id);
            mpv_render_context_report_swap(rctx);
        }

        mpv_render_context_free(rctx);
    }
}
