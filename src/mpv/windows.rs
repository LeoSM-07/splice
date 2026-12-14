//! Windows rendering backend for libmpv into a Rune `NativeSurface`.
//!
//! This is the portable software path (`MPV_RENDER_API_TYPE_SW`): libmpv decodes with its normal
//! Windows stack (D3D11VA hardware decoding where `hwdec=auto-safe` finds it, WASAPI audio) and
//! renders each frame into a CPU BGRA buffer. The render thread copies that into a tightly packed
//! `ByteFrame` (`Format::Bgra`) and pushes it to Rune's `NativeSurface::push_bytes`, which
//! uploads it on the GPU. It works on every Windows GPU (and in VMs/software rendering), at the
//! cost of a CPU colour-convert/scale + one frame copy per rendered frame.
//!
//! Zero-copy path (TODO, not enabled yet): upstream mpv now ships a Direct3D 11 render API
//! (`MPV_RENDER_API_TYPE_D3D11` + `render_d3d11.h`, declared in `ffi.rs`). The intended design
//! is: create an `ID3D11Device` (BGRA support, `D3D11_CREATE_DEVICE_BGRA_SUPPORT`) and a
//! `B8G8R8A8_UNORM` render-target `ID3D11Texture2D` with `D3D11_RESOURCE_MISC_SHARED_NTHANDLE`,
//! create mpv's render context with `mpv_d3d11_init_params { device }`, render into
//! `mpv_d3d11_fbo { tex }`, then push `rune::native_surface::windows::SharedTexture::from_d3d11_texture`
//! (with a shared D3D11 fence as the acquire fence, signalled via `ID3D11DeviceContext4::Signal`
//! after the render) so Rune imports the texture on its D3D12 device without a CPU copy. It needs
//! a libmpv built from a recent mpv (the D3D11 render API is new) and runtime testing on real
//! Windows GPUs (hybrid GPU adapter matching, resize/fence lifecycle), so the software path is
//! the default until that can be verified.

use super::ffi::*;
use super::{Handle, error, get};
use rune::NativeSurface;
use rune::native_surface::{ByteFrame, ColorInfo, Format};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

unsafe extern "C" fn on_update(ctx: *mut c_void) {
    // SAFETY: `ctx` is the leaked Arc pointer passed to mpv_render_context_set_update_callback,
    // kept alive by the render thread until after `mpv_render_context_free`.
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
            let _ = ready.send(Err(format!("mpv render: {}", error(rc))));
            return;
        }
        mpv_render_context_set_update_callback(rctx, Some(on_update), Arc::as_ptr(&wake) as *mut c_void);
        let _ = ready.send(Ok(()));

        // Scratch surface mpv renders into. Kept across frames and grown/re-aligned (64-byte
        // aligned pointer and 64-byte stride are what mpv's SW renderer asks for its fast SIMD
        // paths). `scratch.len()` is always at least `stride * height + 64`.
        let mut scratch: Vec<u8> = Vec::new();
        let mut frame_id: u64 = 0;

        loop {
            {
                let (lock, cv) = &*wake;
                let mut flag = lock.lock().unwrap();
                while !*flag && !quit.load(Ordering::SeqCst) {
                    flag = cv.wait_timeout(flag, std::time::Duration::from_millis(250)).unwrap().0;
                }
                *flag = false;
            }
            if quit.load(Ordering::SeqCst) { break; }
            if mpv_render_context_update(rctx) & MPV_RENDER_UPDATE_FRAME == 0 { continue; }

            // Render at the video's display size, capped at 4K width, like the macOS backend.
            let dim = |k: &str| get(&mpv, k).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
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
