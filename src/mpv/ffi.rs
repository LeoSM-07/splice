//! The slice of libmpv, OpenGL/CGL and CoreVideo this app calls. Linked in `build.rs`.
#![allow(non_camel_case_types, non_upper_case_globals, dead_code)]

use std::ffi::{c_char, c_double, c_int, c_void};

// ── libmpv (client.h, render.h, render_gl.h) ────────────────────────────────────────

pub type mpv_handle = c_void;
pub type mpv_render_context = c_void;

pub const MPV_FORMAT_NONE: c_int = 0;
pub const MPV_FORMAT_STRING: c_int = 1;
pub const MPV_FORMAT_FLAG: c_int = 3;
pub const MPV_FORMAT_INT64: c_int = 4;
pub const MPV_FORMAT_DOUBLE: c_int = 5;
pub const MPV_FORMAT_NODE_ARRAY: c_int = 7;
pub const MPV_FORMAT_NODE_MAP: c_int = 8;
pub const MPV_FORMAT_BYTE_ARRAY: c_int = 9;

pub const MPV_EVENT_NONE: c_int = 0;
pub const MPV_EVENT_SHUTDOWN: c_int = 1;
pub const MPV_EVENT_END_FILE: c_int = 7;
pub const MPV_EVENT_FILE_LOADED: c_int = 8;
pub const MPV_EVENT_PLAYBACK_RESTART: c_int = 21;
pub const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;

pub const MPV_END_FILE_REASON_EOF: c_int = 0;
pub const MPV_END_FILE_REASON_ERROR: c_int = 4;

#[repr(C)]
pub union mpv_node_u {
    pub string: *mut c_char,
    pub flag: c_int,
    pub int64: i64,
    pub double_: c_double,
    pub list: *mut mpv_node_list,
    pub ba: *mut mpv_byte_array,
}

#[repr(C)]
pub struct mpv_node {
    pub u: mpv_node_u,
    pub format: c_int,
}

#[repr(C)]
pub struct mpv_node_list {
    pub num: c_int,
    pub values: *mut mpv_node,
    pub keys: *mut *mut c_char,
}

#[repr(C)]
pub struct mpv_byte_array {
    pub data: *mut c_void,
    pub size: usize,
}

#[repr(C)]
pub struct mpv_event {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct mpv_event_end_file {
    pub reason: c_int,
    pub error: c_int,
    pub playlist_entry_id: i64,
    pub playlist_insert_id: i64,
    pub playlist_insert_num_entries: c_int,
}

pub const MPV_RENDER_PARAM_INVALID: c_int = 0;
pub const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
pub const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
pub const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
pub const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;
pub const MPV_RENDER_PARAM_ADVANCED_CONTROL: c_int = 10;
pub const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
pub const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
pub const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
pub const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;
pub const MPV_RENDER_PARAM_D3D11_INIT_PARAMS: c_int = 21;
pub const MPV_RENDER_PARAM_D3D11_FBO: c_int = 22;
pub const MPV_RENDER_UPDATE_FRAME: u64 = 1;

#[repr(C)]
pub struct mpv_render_param {
    pub type_: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct mpv_opengl_init_params {
    pub get_proc_address: unsafe extern "C" fn(ctx: *mut c_void, name: *const c_char) -> *mut c_void,
    pub get_proc_address_ctx: *mut c_void,
}

/// `MPV_RENDER_API_TYPE_SW` (software renderer into an in-memory surface).
pub const MPV_RENDER_API_TYPE_SW: &std::ffi::CStr = c"sw";
/// `MPV_RENDER_API_TYPE_OPENGL` (used by the macOS backend).
pub const MPV_RENDER_API_TYPE_OPENGL: &std::ffi::CStr = c"opengl";
/// `MPV_RENDER_API_TYPE_D3D11` (upstream Direct3D 11 render API, adapted from `render_d3d11.h`).
pub const MPV_RENDER_API_TYPE_D3D11: &std::ffi::CStr = c"d3d11";

#[repr(C)]
pub struct mpv_d3d11_init_params {
    pub device: *mut c_void,
}

#[repr(C)]
pub struct mpv_d3d11_fbo {
    pub tex: *mut c_void,
}

#[repr(C)]
pub struct mpv_opengl_fbo {
    pub fbo: c_int,
    pub w: c_int,
    pub h: c_int,
    pub internal_format: c_int,
}

#[cfg_attr(not(target_os = "windows"), link(name = "mpv"))]
#[cfg_attr(target_os = "windows", link(name = "libmpv-2", kind = "raw-dylib"))]
unsafe extern "C" {
    pub fn mpv_create() -> *mut mpv_handle;
    pub fn mpv_initialize(ctx: *mut mpv_handle) -> c_int;
    pub fn mpv_terminate_destroy(ctx: *mut mpv_handle);
    pub fn mpv_set_option_string(ctx: *mut mpv_handle, name: *const c_char, data: *const c_char) -> c_int;
    pub fn mpv_set_property_string(ctx: *mut mpv_handle, name: *const c_char, data: *const c_char) -> c_int;
    pub fn mpv_get_property_string(ctx: *mut mpv_handle, name: *const c_char) -> *mut c_char;
    pub fn mpv_free(data: *mut c_void);
    pub fn mpv_command(ctx: *mut mpv_handle, args: *mut *const c_char) -> c_int;
    pub fn mpv_command_async(ctx: *mut mpv_handle, reply_userdata: u64, args: *mut *const c_char) -> c_int;
    pub fn mpv_command_node(ctx: *mut mpv_handle, args: *mut mpv_node, result: *mut mpv_node) -> c_int;
    pub fn mpv_free_node_contents(node: *mut mpv_node);
    pub fn mpv_observe_property(ctx: *mut mpv_handle, reply_userdata: u64, name: *const c_char, format: c_int) -> c_int;
    pub fn mpv_wait_event(ctx: *mut mpv_handle, timeout: c_double) -> *mut mpv_event;
    pub fn mpv_wakeup(ctx: *mut mpv_handle);
    pub fn mpv_error_string(error: c_int) -> *const c_char;

    pub fn mpv_render_context_create(res: *mut *mut mpv_render_context, mpv: *mut mpv_handle, params: *mut mpv_render_param) -> c_int;
    pub fn mpv_render_context_set_update_callback(
        ctx: *mut mpv_render_context,
        callback: Option<unsafe extern "C" fn(cb_ctx: *mut c_void)>,
        callback_ctx: *mut c_void,
    );
    pub fn mpv_render_context_update(ctx: *mut mpv_render_context) -> u64;
    pub fn mpv_render_context_render(ctx: *mut mpv_render_context, params: *mut mpv_render_param) -> c_int;
    pub fn mpv_render_context_report_swap(ctx: *mut mpv_render_context);
    pub fn mpv_render_context_free(ctx: *mut mpv_render_context);
}

#[cfg(target_os = "macos")]
mod mac_ffi {
use super::*;

// ── CGL / OpenGL ─────────────────────────────────────────────────────────────────────

pub type CGLContextObj = *mut c_void;
pub type CGLPixelFormatObj = *mut c_void;
pub const kCGLPFAAccelerated: c_int = 73;
pub const kCGLPFAAllowOfflineRenderers: c_int = 96;
pub const kCGLPFAOpenGLProfile: c_int = 99;
pub const kCGLOGLPVersion_3_2_Core: c_int = 0x3200;

pub const GL_TEXTURE_RECTANGLE: u32 = 0x84F5;
pub const GL_RGBA: u32 = 0x1908;
pub const GL_RGBA8: u32 = 0x8058;
pub const GL_RGBA16F: u32 = 0x881A;
pub const GL_HALF_FLOAT: u32 = 0x140B;
pub const GL_BGRA: u32 = 0x80E1;
pub const GL_UNSIGNED_INT_8_8_8_8_REV: u32 = 0x8367;
pub const GL_FRAMEBUFFER: u32 = 0x8D40;
pub const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
pub const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;

#[link(name = "OpenGL", kind = "framework")]
unsafe extern "C" {
    pub fn CGLChoosePixelFormat(attribs: *const c_int, pix: *mut CGLPixelFormatObj, npix: *mut c_int) -> c_int;
    pub fn CGLCreateContext(pix: CGLPixelFormatObj, share: CGLContextObj, ctx: *mut CGLContextObj) -> c_int;
    pub fn CGLDestroyPixelFormat(pix: CGLPixelFormatObj) -> c_int;
    pub fn CGLDestroyContext(ctx: CGLContextObj) -> c_int;
    pub fn CGLSetCurrentContext(ctx: CGLContextObj) -> c_int;
    pub fn CGLTexImageIOSurface2D(
        ctx: CGLContextObj, target: u32, internal_format: u32, width: i32, height: i32,
        format: u32, type_: u32, io_surface: *mut c_void, plane: u32,
    ) -> c_int;

    pub fn glGenTextures(n: i32, textures: *mut u32);
    pub fn glDeleteTextures(n: i32, textures: *const u32);
    pub fn glBindTexture(target: u32, texture: u32);
    pub fn glGenFramebuffers(n: i32, ids: *mut u32);
    pub fn glDeleteFramebuffers(n: i32, ids: *const u32);
    pub fn glBindFramebuffer(target: u32, fb: u32);
    pub fn glFramebufferTexture2D(target: u32, attachment: u32, textarget: u32, texture: u32, level: i32);
    pub fn glCheckFramebufferStatus(target: u32) -> u32;
    pub fn glFinish();
}

unsafe extern "C" {
    pub fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    pub fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}
pub const RTLD_LAZY: c_int = 1;

// ── CoreFoundation / CoreVideo / IOSurface ───────────────────────────────────────────

pub type CFTypeRef = *const c_void;
pub type CFStringRef = *const c_void;
pub type CFDictionaryRef = *const c_void;
pub type CVPixelBufferRef = *mut c_void;
pub type CVPixelBufferPoolRef = *mut c_void;
pub type IOSurfaceRef = *mut c_void;

pub const kCFNumberSInt32Type: c_int = 3;
pub const kCVPixelFormatType_32BGRA: u32 = 0x4247_5241;
/// CoreVideo `'RGhA'`: 16-bit half-float RGBA, 8 bytes per pixel (`kCVPixelFormatType_64RGBAHalf`).
pub const kCVPixelFormatType_64RGBAHalf: u32 = 0x5247_6841;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    pub static kCFTypeDictionaryKeyCallBacks: c_void;
    pub static kCFTypeDictionaryValueCallBacks: c_void;
    pub static kCFBooleanTrue: CFTypeRef;
    pub fn CFNumberCreate(alloc: *const c_void, the_type: c_int, value: *const c_void) -> CFTypeRef;
    pub fn CFDictionaryCreate(
        alloc: *const c_void, keys: *const CFTypeRef, values: *const CFTypeRef, n: isize,
        key_cb: *const c_void, value_cb: *const c_void,
    ) -> CFDictionaryRef;
    pub fn CFRelease(cf: CFTypeRef);
}

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    pub static kCVPixelBufferPixelFormatTypeKey: CFStringRef;
    pub static kCVPixelBufferWidthKey: CFStringRef;
    pub static kCVPixelBufferHeightKey: CFStringRef;
    pub static kCVPixelBufferIOSurfacePropertiesKey: CFStringRef;
    pub static kCVPixelBufferOpenGLCompatibilityKey: CFStringRef;
    pub static kCVPixelBufferMetalCompatibilityKey: CFStringRef;
    pub fn CVPixelBufferPoolCreate(alloc: *const c_void, pool_attrs: CFDictionaryRef, pb_attrs: CFDictionaryRef, out: *mut CVPixelBufferPoolRef) -> i32;
    pub fn CVPixelBufferPoolCreatePixelBuffer(alloc: *const c_void, pool: CVPixelBufferPoolRef, out: *mut CVPixelBufferRef) -> i32;
    pub fn CVPixelBufferPoolRelease(pool: CVPixelBufferPoolRef);
    pub fn CVPixelBufferGetIOSurface(pb: CVPixelBufferRef) -> IOSurfaceRef;
    pub fn CVPixelBufferRelease(pb: CVPixelBufferRef);
}

#[link(name = "IOSurface", kind = "framework")]
unsafe extern "C" {
    pub fn IOSurfaceGetID(s: IOSurfaceRef) -> u32;
}

}

#[cfg(target_os = "macos")]
pub use mac_ffi::*;
