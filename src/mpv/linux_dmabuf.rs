//! Best-effort zero-copy Linux video path.
//!
//! Rune's Vulkan renderer imports Linux dmabufs (`NativeSurface::push_dmabuf`) described by an
//! explicit DRM `(fourcc, modifier)` pair from `import_formats()`. This module creates a GBM
//! buffer on the GPU's render node, imports its dmabuf into an EGL/GLES2 texture and FBO, asks
//! libmpv's OpenGL render API to draw into that FBO, and pushes the buffer as a `Dmabuf` frame.
//! Rune calls `on_read` once it has finished sampling the buffer, which returns the slot to the
//! pool.
//!
//! EGL, GLES and GBM are loaded with `dlopen` so the crate keeps no build-time dependency on
//! their development packages. Every setup step fails cleanly with an error; the caller then
//! falls back to the software renderer in `linux.rs`. This path has not been verified on real
//! GPUs in this environment (set `SPLICE_LINUX_VIDEO=sw` to force the software renderer).

use crate::mpv::ffi::*;
use super::super::{Handle, error, get};
use rune::NativeSurface;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};

use rune::native_surface::linux::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_INVALID, DRM_FORMAT_XBGR8888,
    DRM_FORMAT_XRGB8888, Dmabuf, DmabufBuffer, DmabufPlane, import_formats, import_target,
};

type EGLDisplay = *mut c_void;
type EGLContext = *mut c_void;
type EGLConfig = *mut c_void;
type EGLSurface = *mut c_void;
type EGLImage = *mut c_void;
type EGLint = c_int;
type EGLenum = u32;
type EGLBoolean = u32;
type GbmDevice = *mut c_void;
type GbmBo = *mut c_void;

const EGL_NONE: EGLint = 0x3038;
const EGL_EXTENSIONS: EGLint = 0x3055;
const EGL_OPENGL_ES_API: EGLenum = 0x30A0;
const EGL_RENDERABLE_TYPE: EGLint = 0x3040;
const EGL_OPENGL_ES2_BIT: EGLint = 0x0004;
const EGL_CONTEXT_CLIENT_VERSION: EGLint = 0x3098;
const EGL_PLATFORM_GBM_KHR: EGLenum = 0x31D7;
const EGL_LINUX_DMA_BUF_EXT: EGLenum = 0x3270;
const EGL_LINUX_DRM_FOURCC_EXT: EGLint = 0x3271;
const EGL_DMA_BUF_PLANE0_FD_EXT: EGLint = 0x3272;
const EGL_DMA_BUF_PLANE0_OFFSET_EXT: EGLint = 0x3273;
const EGL_DMA_BUF_PLANE0_PITCH_EXT: EGLint = 0x3274;
const EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT: EGLint = 0x3443;
const EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT: EGLint = 0x3444;

const GBM_BO_USE_RENDERING: u32 = 1 << 2;
const GBM_BO_USE_LINEAR: u32 = 1 << 4;

const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_RGBA8: i32 = 0x8058;

unsafe fn load_sym<T: Copy>(lib: *mut c_void, name: &str) -> Option<T> {
    let c = CString::new(name).ok()?;
    // SAFETY: `lib` is a live dlopen handle and `c` is NUL-terminated.
    let p = unsafe { libc::dlsym(lib, c.as_ptr()) };
    if p.is_null() { return None; }
    // SAFETY: every caller asks for a function pointer of the C signature of `name`.
    Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&p) })
}

unsafe fn dlopen_first(names: &[&str]) -> Option<*mut c_void> {
    for name in names {
        let Ok(c) = CString::new(*name) else { continue };
        // SAFETY: `c` is NUL-terminated and RTLD_LAZY is a valid dlopen mode.
        let h = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
        if !h.is_null() { return Some(h); }
    }
    None
}

struct Egl {
    _egl_lib: *mut c_void,
    gles_lib: *mut c_void,
    egl_get_display: unsafe extern "C" fn(*mut c_void) -> EGLDisplay,
    egl_get_platform_display: Option<unsafe extern "C" fn(EGLenum, *mut c_void, *const EGLint) -> EGLDisplay>,
    egl_initialize: unsafe extern "C" fn(EGLDisplay, *mut EGLint, *mut EGLint) -> EGLBoolean,
    egl_bind_api: unsafe extern "C" fn(EGLenum) -> EGLBoolean,
    egl_choose_config: unsafe extern "C" fn(EGLDisplay, *const EGLint, *mut EGLConfig, EGLint, *mut EGLint) -> EGLBoolean,
    egl_create_context: unsafe extern "C" fn(EGLDisplay, EGLConfig, EGLContext, *const EGLint) -> EGLContext,
    egl_make_current: unsafe extern "C" fn(EGLDisplay, EGLSurface, EGLSurface, EGLContext) -> EGLBoolean,
    egl_destroy_context: unsafe extern "C" fn(EGLDisplay, EGLContext) -> EGLBoolean,
    egl_terminate: unsafe extern "C" fn(EGLDisplay) -> EGLBoolean,
    egl_query_string: unsafe extern "C" fn(EGLDisplay, EGLint) -> *const c_char,
    egl_get_proc_address: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    egl_create_image: Option<unsafe extern "C" fn(EGLDisplay, EGLContext, EGLenum, *mut c_void, *const EGLint) -> EGLImage>,
    egl_destroy_image: Option<unsafe extern "C" fn(EGLDisplay, EGLImage) -> EGLBoolean>,
    gl_gen_textures: unsafe extern "C" fn(c_int, *mut u32),
    gl_delete_textures: unsafe extern "C" fn(c_int, *const u32),
    gl_bind_texture: unsafe extern "C" fn(u32, u32),
    gl_gen_framebuffers: unsafe extern "C" fn(c_int, *mut u32),
    gl_delete_framebuffers: unsafe extern "C" fn(c_int, *const u32),
    gl_bind_framebuffer: unsafe extern "C" fn(u32, u32),
    gl_framebuffer_texture2d: unsafe extern "C" fn(u32, u32, u32, u32, c_int),
    gl_check_framebuffer_status: unsafe extern "C" fn(u32) -> u32,
    gl_clear_color: unsafe extern "C" fn(f32, f32, f32, f32),
    gl_clear: unsafe extern "C" fn(u32),
    gl_finish: unsafe extern "C" fn(),
    gl_egl_image_target_texture: unsafe extern "C" fn(u32, *mut c_void),
}

impl Egl {
    unsafe fn load() -> Result<Egl, String> {
        let egl_lib = unsafe { dlopen_first(&["libEGL.so.1", "libEGL.so"]) }
            .ok_or("libEGL not found")?;
        let gles_lib = unsafe { dlopen_first(&["libGLESv2.so.2", "libGLESv2.so"]) }
            .ok_or("libGLESv2 not found")?;
        // Required EGL entry points.
        macro_rules! req {
            ($name:literal, $ty:ty) => {{
                // SAFETY: symbol type matches the EGL/GLES ABI declaration.
                unsafe { load_sym::<$ty>(egl_lib, $name) }
                    .ok_or_else(|| format!("EGL symbol {} missing", $name))?
            }};
        }
        macro_rules! gl_req {
            ($name:literal, $ty:ty) => {{
                // SAFETY: symbol type matches the EGL/GLES ABI declaration.
                unsafe { load_sym::<$ty>(gles_lib, $name) }
                    .ok_or_else(|| format!("GLES symbol {} missing", $name))?
            }};
        }
        let egl_get_display = req!("eglGetDisplay", unsafe extern "C" fn(*mut c_void) -> EGLDisplay);
        let egl_get_platform_display = unsafe {
            load_sym::<unsafe extern "C" fn(EGLenum, *mut c_void, *const EGLint) -> EGLDisplay>(egl_lib, "eglGetPlatformDisplayEXT")
        };
        let egl_initialize = req!("eglInitialize", unsafe extern "C" fn(EGLDisplay, *mut EGLint, *mut EGLint) -> EGLBoolean);
        let egl_bind_api = req!("eglBindAPI", unsafe extern "C" fn(EGLenum) -> EGLBoolean);
        let egl_choose_config = req!("eglChooseConfig", unsafe extern "C" fn(EGLDisplay, *const EGLint, *mut EGLConfig, EGLint, *mut EGLint) -> EGLBoolean);
        let egl_create_context = req!("eglCreateContext", unsafe extern "C" fn(EGLDisplay, EGLConfig, EGLContext, *const EGLint) -> EGLContext);
        let egl_make_current = req!("eglMakeCurrent", unsafe extern "C" fn(EGLDisplay, EGLSurface, EGLSurface, EGLContext) -> EGLBoolean);
        let egl_destroy_context = req!("eglDestroyContext", unsafe extern "C" fn(EGLDisplay, EGLContext) -> EGLBoolean);
        let egl_terminate = req!("eglTerminate", unsafe extern "C" fn(EGLDisplay) -> EGLBoolean);
        let egl_query_string = req!("eglQueryString", unsafe extern "C" fn(EGLDisplay, EGLint) -> *const c_char);
        let egl_get_proc_address = req!("eglGetProcAddress", unsafe extern "C" fn(*const c_char) -> *mut c_void);
        let egl_create_image = unsafe {
            load_sym::<unsafe extern "C" fn(EGLDisplay, EGLContext, EGLenum, *mut c_void, *const EGLint) -> EGLImage>(egl_lib, "eglCreateImageKHR")
        };
        let egl_destroy_image = unsafe {
            load_sym::<unsafe extern "C" fn(EGLDisplay, EGLImage) -> EGLBoolean>(egl_lib, "eglDestroyImageKHR")
        };
        let gl_gen_textures = gl_req!("glGenTextures", unsafe extern "C" fn(c_int, *mut u32));
        let gl_delete_textures = gl_req!("glDeleteTextures", unsafe extern "C" fn(c_int, *const u32));
        let gl_bind_texture = gl_req!("glBindTexture", unsafe extern "C" fn(u32, u32));
        let gl_gen_framebuffers = gl_req!("glGenFramebuffers", unsafe extern "C" fn(c_int, *mut u32));
        let gl_delete_framebuffers = gl_req!("glDeleteFramebuffers", unsafe extern "C" fn(c_int, *const u32));
        let gl_bind_framebuffer = gl_req!("glBindFramebuffer", unsafe extern "C" fn(u32, u32));
        let gl_framebuffer_texture2d = gl_req!("glFramebufferTexture2D", unsafe extern "C" fn(u32, u32, u32, u32, c_int));
        let gl_check_framebuffer_status = gl_req!("glCheckFramebufferStatus", unsafe extern "C" fn(u32) -> u32);
        let gl_clear_color = gl_req!("glClearColor", unsafe extern "C" fn(f32, f32, f32, f32));
        let gl_clear = gl_req!("glClear", unsafe extern "C" fn(u32));
        let gl_finish = gl_req!("glFinish", unsafe extern "C" fn());
        let gl_egl_image_target_texture = unsafe {
            let name = c"glEGLImageTargetTexture2DOES";
            let p = egl_get_proc_address(name.as_ptr());
            if !p.is_null() {
                std::mem::transmute_copy::<*mut c_void, unsafe extern "C" fn(u32, *mut c_void)>(&p)
            } else {
                load_sym::<unsafe extern "C" fn(u32, *mut c_void)>(gles_lib, "glEGLImageTargetTexture2DOES")
                    .ok_or("glEGLImageTargetTexture2DOES missing")?
            }
        };
        Ok(Egl {
            _egl_lib: egl_lib,
            gles_lib,
            egl_get_display,
            egl_get_platform_display,
            egl_initialize,
            egl_bind_api,
            egl_choose_config,
            egl_create_context,
            egl_make_current,
            egl_destroy_context,
            egl_terminate,
            egl_query_string,
            egl_get_proc_address,
            egl_create_image,
            egl_destroy_image,
            gl_gen_textures,
            gl_delete_textures,
            gl_bind_texture,
            gl_gen_framebuffers,
            gl_delete_framebuffers,
            gl_bind_framebuffer,
            gl_framebuffer_texture2d,
            gl_check_framebuffer_status,
            gl_clear_color,
            gl_clear,
            gl_finish,
            gl_egl_image_target_texture,
        })
    }
}

struct Gbm {
    _lib: *mut c_void,
    create_device: unsafe extern "C" fn(c_int) -> GbmDevice,
    destroy_device: unsafe extern "C" fn(GbmDevice),
    bo_create_modifiers2: Option<unsafe extern "C" fn(GbmDevice, u32, u32, u32, *const u64, u32, u32) -> GbmBo>,
    bo_create_modifiers: Option<unsafe extern "C" fn(GbmDevice, u32, u32, u32, *const u64, u32) -> GbmBo>,
    bo_destroy: unsafe extern "C" fn(GbmBo),
    bo_get_fd: unsafe extern "C" fn(GbmBo) -> c_int,
    bo_get_stride: unsafe extern "C" fn(GbmBo) -> u32,
    bo_get_offset: unsafe extern "C" fn(GbmBo, c_int) -> u32,
    bo_get_modifier: unsafe extern "C" fn(GbmBo) -> u64,
    bo_get_plane_count: unsafe extern "C" fn(GbmBo) -> c_int,
}

impl Gbm {
    unsafe fn load() -> Result<Gbm, String> {
        let lib = unsafe { dlopen_first(&["libgbm.so.1", "libgbm.so"]) }
            .ok_or("libgbm not found")?;
        macro_rules! req {
            ($name:literal, $ty:ty) => {{
                // SAFETY: symbol type matches the GBM ABI declaration.
                unsafe { load_sym::<$ty>(lib, $name) }
                    .ok_or_else(|| format!("GBM symbol {} missing", $name))?
            }};
        }
        let bo_create_modifiers2 = unsafe {
            load_sym::<unsafe extern "C" fn(GbmDevice, u32, u32, u32, *const u64, u32, u32) -> GbmBo>(lib, "gbm_bo_create_with_modifiers2")
        };
        let bo_create_modifiers = unsafe {
            load_sym::<unsafe extern "C" fn(GbmDevice, u32, u32, u32, *const u64, u32) -> GbmBo>(lib, "gbm_bo_create_with_modifiers")
        };
        if bo_create_modifiers2.is_none() && bo_create_modifiers.is_none() {
            return Err("GBM has no modifier buffer creation".into());
        }
        Ok(Gbm {
            _lib: lib,
            create_device: req!("gbm_create_device", unsafe extern "C" fn(c_int) -> GbmDevice),
            destroy_device: req!("gbm_device_destroy", unsafe extern "C" fn(GbmDevice)),
            bo_create_modifiers2,
            bo_create_modifiers,
            bo_destroy: req!("gbm_bo_destroy", unsafe extern "C" fn(GbmBo)),
            bo_get_fd: req!("gbm_bo_get_fd", unsafe extern "C" fn(GbmBo) -> c_int),
            bo_get_stride: req!("gbm_bo_get_stride", unsafe extern "C" fn(GbmBo) -> u32),
            bo_get_offset: req!("gbm_bo_get_offset", unsafe extern "C" fn(GbmBo, c_int) -> u32),
            bo_get_modifier: req!("gbm_bo_get_modifier", unsafe extern "C" fn(GbmBo) -> u64),
            bo_get_plane_count: req!("gbm_bo_get_plane_count", unsafe extern "C" fn(GbmBo) -> c_int),
        })
    }
}

/// The GL proc resolver handed to libmpv.
unsafe extern "C" fn get_proc(ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    if ctx.is_null() || name.is_null() { return std::ptr::null_mut(); }
    // SAFETY: `ctx` points to the `Egl` table alive for the render context's lifetime.
    let egl = unsafe { &*(ctx as *const Egl) };
    // SAFETY: `name` is a NUL-terminated GL symbol name supplied by libmpv.
    let p = unsafe { (egl.egl_get_proc_address)(name) };
    if !p.is_null() { return p; }
    unsafe { libc::dlsym(egl.gles_lib, name) }
}

struct Slot {
    bo: GbmBo,
    fd: c_int,
    image: EGLImage,
    tex: u32,
    fbo: u32,
    fourcc: u32,
    modifier: u64,
    stride: u32,
    offset: u32,
    busy: Arc<AtomicBool>,
}

/// Clears the busy flag when Rune finishes with the frame (or drops it unread).
struct SlotGuard(Arc<AtomicBool>);
impl Drop for SlotGuard {
    fn drop(&mut self) { self.0.store(false, Ordering::Release); }
}

fn candidate_formats() -> Vec<(u32, u64)> {
    let available = import_formats();
    let mut out = Vec::new();
    for fourcc in [DRM_FORMAT_XRGB8888, DRM_FORMAT_ARGB8888, DRM_FORMAT_XBGR8888, DRM_FORMAT_ABGR8888] {
        let mut mods: Vec<u64> = available.iter()
            .filter(|(f, m)| *f == fourcc && *m != DRM_FORMAT_MOD_INVALID)
            .map(|(_, m)| *m)
            .collect();
        // Prefer linear first (works with the widest range of EGL importers), then the rest.
        mods.sort_by_key(|m| (*m != 0, *m));
        mods.dedup();
        for m in mods { out.push((fourcc, m)); }
    }
    out
}

unsafe fn create_slot(
    egl: &Egl,
    gbm: &Gbm,
    dev: GbmDevice,
    display: EGLDisplay,
    supports_modifiers: bool,
    candidates: &[(u32, u64)],
    w: i32,
    h: i32,
) -> Result<Slot, String> {
    if candidates.is_empty() { return Err("no importable dmabuf format".into()); }
    for &(fourcc, modifier) in candidates {
        if modifier != 0 && !supports_modifiers { continue; }
        let mut mods = [modifier];
        let flags = GBM_BO_USE_RENDERING | if modifier == 0 { GBM_BO_USE_LINEAR } else { 0 };
        // SAFETY: all pointers are valid for the call.
        let bo = unsafe {
            if let Some(create) = gbm.bo_create_modifiers2 {
                create(dev, w as u32, h as u32, fourcc, mods.as_mut_ptr(), 1, flags)
            } else {
                (gbm.bo_create_modifiers.unwrap_unchecked())(dev, w as u32, h as u32, fourcc, mods.as_mut_ptr(), 1)
            }
        };
        if bo.is_null() { continue; }
        let cleanup = |bo: GbmBo, fd: c_int, image: EGLImage, tex: u32, fbo: u32| unsafe {
            if fbo != 0 { (egl.gl_delete_framebuffers)(1, &fbo); }
            if tex != 0 { (egl.gl_delete_textures)(1, &tex); }
            if !image.is_null() {
                if let Some(destroy) = egl.egl_destroy_image { destroy(display, image); }
            }
            if fd >= 0 { libc::close(fd); }
            (gbm.bo_destroy)(bo);
        };
        // SAFETY: `bo` is a live GBM buffer object.
        let fd = unsafe { (gbm.bo_get_fd)(bo) };
        if fd < 0 { cleanup(bo, fd, std::ptr::null_mut(), 0, 0); continue; }
        // SAFETY: querying the live buffer's layout.
        let (plane_count, stride, offset, actual_mod) = unsafe {
            ((gbm.bo_get_plane_count)(bo), (gbm.bo_get_stride)(bo), (gbm.bo_get_offset)(bo, 0), (gbm.bo_get_modifier)(bo))
        };
        if plane_count != 1 {
            cleanup(bo, fd, std::ptr::null_mut(), 0, 0);
            continue;
        }
        let mut attribs: Vec<EGLint> = vec![
            EGL_LINUX_DRM_FOURCC_EXT, fourcc as EGLint,
            EGL_DMA_BUF_PLANE0_FD_EXT, fd,
            EGL_DMA_BUF_PLANE0_OFFSET_EXT, offset as EGLint,
            EGL_DMA_BUF_PLANE0_PITCH_EXT, stride as EGLint,
        ];
        if supports_modifiers {
            attribs.push(EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT);
            attribs.push((actual_mod & 0xffff_ffff) as EGLint);
            attribs.push(EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT);
            attribs.push((actual_mod >> 32) as EGLint);
        }
        attribs.push(EGL_NONE);
        let Some(create_image) = egl.egl_create_image else {
            cleanup(bo, fd, std::ptr::null_mut(), 0, 0);
            return Err("eglCreateImageKHR unavailable".into());
        };
        // SAFETY: attribs is a NUL-terminated EGL attribute list; fd is a valid dmabuf descriptor.
        let image = unsafe { create_image(display, std::ptr::null_mut(), EGL_LINUX_DMA_BUF_EXT, std::ptr::null_mut(), attribs.as_ptr()) };
        if image.is_null() {
            cleanup(bo, fd, image, 0, 0);
            continue;
        }
        let (mut tex, mut fbo) = (0u32, 0u32);
        // SAFETY: valid EGL/GLES calls with a current context.
        unsafe {
            (egl.gl_gen_textures)(1, &mut tex);
            (egl.gl_bind_texture)(GL_TEXTURE_2D, tex);
            (egl.gl_egl_image_target_texture)(GL_TEXTURE_2D, image);
            (egl.gl_bind_texture)(GL_TEXTURE_2D, 0);
            (egl.gl_gen_framebuffers)(1, &mut fbo);
            (egl.gl_bind_framebuffer)(GL_FRAMEBUFFER, fbo);
            (egl.gl_framebuffer_texture2d)(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, tex, 0);
            let status = (egl.gl_check_framebuffer_status)(GL_FRAMEBUFFER);
            (egl.gl_bind_framebuffer)(GL_FRAMEBUFFER, 0);
            if tex == 0 || fbo == 0 || status != GL_FRAMEBUFFER_COMPLETE {
                cleanup(bo, fd, image, tex, fbo);
                continue;
            }
        }
        return Ok(Slot {
            bo,
            fd,
            image,
            tex,
            fbo,
            fourcc,
            modifier: actual_mod,
            stride,
            offset,
            busy: Arc::new(AtomicBool::new(false)),
        });
    }
    Err("no GBM buffer could be imported by EGL".into())
}

unsafe fn destroy_slot(egl: &Egl, gbm: &Gbm, display: EGLDisplay, slot: &Slot) {
    // SAFETY: the EGL/GLES context is current and all handles belong to this slot.
    unsafe {
        (egl.gl_delete_framebuffers)(1, &slot.fbo);
        (egl.gl_delete_textures)(1, &slot.tex);
        if let Some(destroy) = egl.egl_destroy_image { destroy(display, slot.image); }
        libc::close(slot.fd);
        (gbm.bo_destroy)(slot.bo);
    }
}

fn open_render_node() -> Result<(std::fs::File, String), String> {
    let mut candidates: Vec<String> = Vec::new();
    if let Some(node) = import_target().and_then(|t| t.render_node.clone()) {
        candidates.push(node);
    }
    for i in 128..136 { candidates.push(format!("/dev/dri/renderD{i}")); }
    for path in candidates {
        if let Ok(file) = std::fs::OpenOptions::new().read(true).write(true).open(&path) {
            return Ok((file, path));
        }
    }
    Err("no DRM render node available".into())
}

/// Tries to set up the EGL/GBM/libmpv OpenGL path. Returns `Err` before sending on `ready` if
/// any setup step fails, so the caller can fall back to the software renderer.
pub(super) fn try_render(
    mpv: Arc<Handle>,
    quit: Arc<AtomicBool>,
    wake: Arc<(Mutex<bool>, Condvar)>,
    surface: NativeSurface,
    ready: Sender<Result<(), String>>,
) -> Result<(), String> {
    let candidates = candidate_formats();
    if candidates.is_empty() { return Err("Vulkan dmabuf import unavailable".into()); }
    let (node, node_path) = open_render_node()?;
    let debug = crate::api::env_os("SPLICE_DEBUG").is_some();
    // SAFETY: loading dynamic libraries and creating native handles only; every failure is
    // checked and unwound below.
    unsafe {
        let egl = Egl::load()?;
        let gbm = Gbm::load()?;
        let dev = (gbm.create_device)(node.as_raw_fd());
        if dev.is_null() { return Err("gbm_create_device failed".into()); }

        let cleanup_all = |display: EGLDisplay, ctx: EGLContext| {
            if !ctx.is_null() {
                (egl.egl_make_current)(display, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
                (egl.egl_destroy_context)(display, ctx);
            }
            if !display.is_null() { (egl.egl_terminate)(display); }
            (gbm.destroy_device)(dev);
        };

        let display = if let Some(get_platform) = egl.egl_get_platform_display {
            get_platform(EGL_PLATFORM_GBM_KHR, dev, std::ptr::null())
        } else {
            (egl.egl_get_display)(dev)
        };
        if display.is_null() { cleanup_all(std::ptr::null_mut(), std::ptr::null_mut()); return Err("eglGetDisplay failed".into()); }
        let (mut major, mut minor) = (0, 0);
        if (egl.egl_initialize)(display, &mut major, &mut minor) == 0 {
            cleanup_all(display, std::ptr::null_mut());
            return Err("eglInitialize failed".into());
        }
        let ext_ptr = (egl.egl_query_string)(display, EGL_EXTENSIONS);
        let extensions = if ext_ptr.is_null() { String::new() } else { CStr::from_ptr(ext_ptr).to_string_lossy().into_owned() };
        let supports_modifiers = extensions.contains("EGL_EXT_image_dma_buf_import_modifiers");
        if !extensions.contains("EGL_KHR_image_base") || !extensions.contains("EGL_EXT_image_dma_buf_import") || egl.egl_create_image.is_none() {
            cleanup_all(display, std::ptr::null_mut());
            return Err("EGL dmabuf image import unsupported".into());
        }
        if (egl.egl_bind_api)(EGL_OPENGL_ES_API) == 0 {
            cleanup_all(display, std::ptr::null_mut());
            return Err("eglBindAPI failed".into());
        }
        let mut config: EGLConfig = std::ptr::null_mut();
        let mut count: EGLint = 0;
        let cfg_attrs = [EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT, EGL_NONE];
        if (egl.egl_choose_config)(display, cfg_attrs.as_ptr(), &mut config, 1, &mut count) == 0 || count < 1 {
            cleanup_all(display, std::ptr::null_mut());
            return Err("no EGL config".into());
        }
        let ctx_attrs = [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE];
        let gl_ctx = (egl.egl_create_context)(display, config, std::ptr::null_mut(), ctx_attrs.as_ptr());
        if gl_ctx.is_null() {
            cleanup_all(display, std::ptr::null_mut());
            return Err("eglCreateContext failed".into());
        }
        if (egl.egl_make_current)(display, std::ptr::null_mut(), std::ptr::null_mut(), gl_ctx) == 0 {
            cleanup_all(display, gl_ctx);
            return Err("eglMakeCurrent failed".into());
        }

        let mut init = mpv_opengl_init_params { get_proc_address: get_proc, get_proc_address_ctx: (&egl as *const Egl) as *mut c_void };
        let api = c"opengl";
        let mut params = [
            mpv_render_param { type_: MPV_RENDER_PARAM_API_TYPE, data: api.as_ptr() as *mut c_void },
            mpv_render_param { type_: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS, data: (&mut init as *mut mpv_opengl_init_params).cast() },
            mpv_render_param { type_: MPV_RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
        ];
        let mut rctx = std::ptr::null_mut();
        let rc = mpv_render_context_create(&mut rctx, mpv.0, params.as_mut_ptr());
        if rc < 0 || rctx.is_null() {
            cleanup_all(display, gl_ctx);
            return Err(format!("mpv OpenGL render: {}", if rc < 0 { error(rc) } else { "no context".into() }));
        }
        mpv_render_context_set_update_callback(rctx, Some(super::on_update), Arc::as_ptr(&wake) as *mut c_void);

        if debug {
            eprintln!(
                "splice: Linux dmabuf video on {} (EGL {}.{}, {} formats)",
                node_path,
                major, minor, candidates.len()
            );
        }
        let _ = ready.send(Ok(()));

        let mut slots: Vec<Slot> = Vec::new();
        let mut retired: Vec<Slot> = Vec::new();
        let mut size = (0i32, 0i32);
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

            let dim = |k: &str| get(&mpv, k).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
            let (mut w, mut h) = (dim("dwidth"), dim("dheight"));
            if w <= 0 || h <= 0 { continue; }
            if w > 3840 { h = (h as i64 * 3840 / w as i64) as i32; w = 3840; }
            w &= !1;
            h &= !1;
            if w <= 0 || h <= 0 { continue; }

            if size != (w, h) {
                retired.append(&mut slots);
                size = (w, h);
            }
            // Destroy buffers Rune has finished with.
            let mut kept = Vec::new();
            for slot in retired.drain(..) {
                if slot.busy.load(Ordering::Acquire) { kept.push(slot); }
                else { destroy_slot(&egl, &gbm, display, &slot); }
            }
            retired = kept;

            // Find a free slot, creating one (up to 3) for the current size.
            let idx = slots.iter().position(|s| !s.busy.load(Ordering::Acquire));
            let idx = match idx {
                Some(i) => i,
                None if slots.len() < 3 => match create_slot(&egl, &gbm, dev, display, supports_modifiers, &candidates, w, h) {
                    Ok(slot) => { slots.push(slot); slots.len() - 1 }
                    Err(e) => {
                        if debug { eprintln!("splice: Linux dmabuf buffer creation failed: {e}"); }
                        mpv_render_context_report_swap(rctx);
                        continue;
                    }
                },
                None => {
                    // Rune still holds every buffer; skip this frame rather than overwrite one.
                    mpv_render_context_report_swap(rctx);
                    continue;
                }
            };

            let slot = &mut slots[idx];
            (egl.gl_bind_framebuffer)(GL_FRAMEBUFFER, slot.fbo);
            (egl.gl_clear_color)(0.0, 0.0, 0.0, 1.0);
            (egl.gl_clear)(GL_COLOR_BUFFER_BIT);
            let mut fbo = mpv_opengl_fbo { fbo: slot.fbo as i32, w, h, internal_format: GL_RGBA8 };
            // FBO rows are top-down like the imported dmabuf, matching the macOS path.
            let mut flip: i32 = 0;
            let mut rp = [
                mpv_render_param { type_: MPV_RENDER_PARAM_OPENGL_FBO, data: (&mut fbo as *mut mpv_opengl_fbo).cast() },
                mpv_render_param { type_: MPV_RENDER_PARAM_FLIP_Y, data: (&mut flip as *mut i32).cast() },
                mpv_render_param { type_: MPV_RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
            ];
            let rc = mpv_render_context_render(rctx, rp.as_mut_ptr());
            if rc < 0 {
                (egl.gl_bind_framebuffer)(GL_FRAMEBUFFER, 0);
                mpv_render_context_report_swap(rctx);
                continue;
            }
            (egl.gl_finish)();
            (egl.gl_bind_framebuffer)(GL_FRAMEBUFFER, 0);

            // Duplicate the dmabuf fd for Rune; each frame owns its descriptor.
            let dup_fd = libc::dup(slot.fd);
            if dup_fd < 0 {
                mpv_render_context_report_swap(rctx);
                continue;
            }
            // SAFETY: `dup_fd` is a fresh descriptor owned by this OwnedFd.
            let fd = OwnedFd::from_raw_fd(dup_fd);
            let plane = DmabufPlane { fd, offset: slot.offset, stride: slot.stride, modifier: slot.modifier };
            let frame = match DmabufBuffer::new(plane, [w as u32, h as u32], slot.fourcc) {
                Ok(buffer) => {
                    slot.busy.store(true, Ordering::Release);
                    let guard = SlotGuard(slot.busy.clone());
                    Some(Dmabuf::new(Arc::new(buffer)).on_read(move |_result| { drop(guard); }))
                }
                Err(e) => {
                    if debug { eprintln!("splice: Linux dmabuf buffer rejected: {e}"); }
                    None
                }
            };
            if let Some(frame) = frame {
                frame_id += 1;
                let _ = surface.push_dmabuf(frame, frame_id);
            }
            mpv_render_context_report_swap(rctx);
        }

        // Tear down GL resources before the render context frees the GL target, then the EGL
        // context/display and GBM device.
        for slot in slots.drain(..).chain(retired.drain(..)) {
            destroy_slot(&egl, &gbm, display, &slot);
        }
        mpv_render_context_free(rctx);
        cleanup_all(display, gl_ctx);
    }
    Ok(())
}
