//! One spare, already zero-initialized image atlas page, made off the UI thread.
//!
//! A new shared-storage atlas page (`Renderer::image_texture`) must be zero-filled before its
//! first disjoint `replaceRegion` write (`rune_gpu::init_shared_texture_zero`). On Apple Silicon
//! that is a CPU write through the driver's texture swizzle: 1–5 ms for a 1024 × 1024 page, paid
//! on the frame that first needs the page — in the middle of a scroll or a page transition.
//!
//! [`SparePage`] keeps one page of the size last created ready: taking it costs nothing, and the
//! next one is made (and zeroed) on a short-lived background thread. The page handed out is the
//! same texture `image_texture` would have made, in the same state, so nothing drawn changes.
//! (Splice patch: see `third_party/rune/PATCHES.md`.)

use std::sync::{Arc, Mutex};

#[derive(Default)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct Slot {
    /// A zeroed page and its size, ready to take.
    ready: Option<(u32, u32, rune_gpu::Texture)>,
    /// A background thread is making the next page.
    building: bool,
}

/// See the module docs.
#[derive(Default)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub struct SparePage {
    slot: Arc<Mutex<Slot>>,
}

impl SparePage {
    /// A zeroed `width` × `height` atlas page: the spare when it has that size, else made here.
    /// Either way a spare of this size is then prepared in the background for the next call.
    pub(crate) fn take(&self, device: &rune_gpu::Device, width: u32, height: u32) -> rune_gpu::Texture {
        // Only shared-storage pages are zeroed on the CPU; elsewhere (and on wasm, whose device
        // can't leave its thread) a page costs nothing to make here.
        #[cfg(target_arch = "wasm32")]
        return super::super::Renderer::image_texture(device, width, height);
        #[cfg(not(target_arch = "wasm32"))]
        {
            if !rune_gpu::uses_shared_textures(device) {
                return super::super::Renderer::image_texture(device, width, height);
            }
            self.take_shared(device, width, height)
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn take_shared(&self, device: &rune_gpu::Device, width: u32, height: u32) -> rune_gpu::Texture {
        let spare = {
            let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            match slot.ready.take() {
                Some((w, h, tex)) if w == width && h == height => Some(tex),
                other => {
                    // A spare of another size stays for a later page of that size.
                    slot.ready = other;
                    None
                }
            }
        };
        let texture = spare.unwrap_or_else(|| super::super::Renderer::image_texture(device, width, height));
        self.refill(device, width, height);
        texture
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn refill(&self, device: &rune_gpu::Device, width: u32, height: u32) {
        {
            let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            if slot.building || slot.ready.as_ref().is_some_and(|(w, h, _)| *w == width && *h == height) {
                return;
            }
            slot.building = true;
        }
        let device = device.clone();
        let slot = Arc::clone(&self.slot);
        let spawned = std::thread::Builder::new().name("rune-image-page".into()).spawn(move || {
            let texture = super::super::Renderer::image_texture(&device, width, height);
            let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
            slot.ready = Some((width, height, texture));
            slot.building = false;
        });
        if spawned.is_err() {
            self.slot.lock().unwrap_or_else(|e| e.into_inner()).building = false;
        }
    }
}