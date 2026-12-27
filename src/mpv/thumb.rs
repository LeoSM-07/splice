//! Headless libmpv for grabbing still frames: a second mpv instance with `vo=null` and no audio,
//! paused, seeking keyframe to keyframe and asking `screenshot-raw` for each frame. Used by the
//! local trickplay generator; it never opens a window, a render context or an audio device.

use super::ffi::*;
use super::{Handle, cstr, error, get};
use std::ffi::{CStr, CString};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A decoded frame, packed as RGB8 rows (top to bottom, no padding).
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

pub struct Thumbnailer {
    mpv: Handle,
    duration: f64,
    /// Alternates the fallback threshold so each seek reinitializes the decoder (and its
    /// VideoToolbox session); see `Player::seek`.
    reinit_toggle: AtomicBool,
}

impl Thumbnailer {
    pub fn open(path: &Path) -> Result<Thumbnailer, String> {
        let raw = unsafe { mpv_create() };
        if raw.is_null() { return Err("Couldn't start mpv for thumbnails.".into()); }
        let mpv = Handle(raw);
        let set = |k: &str, v: &str| unsafe { mpv_set_option_string(mpv.0, cstr(k).as_ptr(), cstr(v).as_ptr()) };
        set("vo", "null");
        set("hwdec", "auto-safe");
        set("ao", "null");
        set("audio", "no");
        set("sub", "no");
        set("sub-auto", "no");
        set("audio-display", "no");
        set("pause", "yes");
        set("keep-open", "yes");
        set("hr-seek", "no");
        set("untimed", "yes");
        set("hr-seek-framedrop", "no");
        if super::matroska_is_h264(path) { set("demuxer", "lavf"); }
        set("idle", "yes");
        set("terminal", "no");
        set("input-default-bindings", "no");
        set("input-vo-keyboard", "no");
        set("osc", "no");
        set("osd-level", "0");
        set("vf", "scale=320:-2");
        set("user-agent", "Splice");
        let rc = unsafe { mpv_initialize(raw) };
        if rc < 0 {
            unsafe { mpv_terminate_destroy(raw) };
            return Err(format!("mpv thumbnails: {}", error(rc)));
        }
        let path = path.to_string_lossy();
        if let Err(e) = command(&mpv, &["loadfile", &path, "replace"]) {
            unsafe { mpv_terminate_destroy(raw) };
            return Err(e);
        }
        let stop = AtomicBool::new(false);
        if let Err(e) = wait_event(&mpv, MPV_EVENT_FILE_LOADED, Duration::from_secs(15), &stop) {
            unsafe { mpv_terminate_destroy(raw) };
            return Err(e);
        }
        // Let the initial decode settle, then drop any events queued by loading so the next
        // playback-restart belongs to our first seek.
        std::thread::sleep(Duration::from_millis(40));
        drain_events(&mpv);
        let duration = get(&mpv, "duration").and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
        if !(duration > 0.0) {
            unsafe { mpv_terminate_destroy(raw) };
            return Err("No video duration for thumbnails.".into());
        }
        Ok(Thumbnailer { mpv, duration, reinit_toggle: AtomicBool::new(false) })
    }

    pub fn duration(&self) -> f64 { self.duration }

    /// Grabs the frame at `secs`, downscaled by mpv's `vf` filter.
    pub fn grab(&self, secs: f64, stop: &AtomicBool) -> Result<Frame, String> {
        if stop.load(Ordering::Relaxed) { return Err("stopped".into()); }
        drain_events(&self.mpv);
        let t = format!("{secs:.3}");
        // Let the decoder from the previous grab settle before reinitializing it; doing this
        // immediately after its playback restart makes VideoToolbox fail.
        std::thread::sleep(Duration::from_millis(30));
        let fallback = if self.reinit_toggle.fetch_xor(true, Ordering::Relaxed) { "3" } else { "2" };
        command_async(&self.mpv, &["set", "hwdec-software-fallback", fallback]);
        command_async(&self.mpv, &["seek", &t, "absolute+exact"]);
        wait_event(&self.mpv, MPV_EVENT_PLAYBACK_RESTART, Duration::from_secs(8), stop)?;
        if stop.load(Ordering::Relaxed) { return Err("stopped".into()); }
        screenshot_raw(&self.mpv)
    }
}

fn drain_events(mpv: &Handle) {
    loop {
        let ev = unsafe { &*mpv_wait_event(mpv.0, 0.0) };
        if ev.event_id == MPV_EVENT_NONE { break; }
    }
}

fn wait_event(mpv: &Handle, want: i32, timeout: Duration, stop: &AtomicBool) -> Result<(), String> {
    let start = Instant::now();
    loop {
        if stop.load(Ordering::Relaxed) { return Err("stopped".into()); }
        let ev = unsafe { &*mpv_wait_event(mpv.0, 0.05) };
        if ev.event_id == want { return Ok(()); }
        if ev.event_id == MPV_EVENT_SHUTDOWN { return Err("mpv shut down".into()); }
        if ev.event_id == MPV_EVENT_END_FILE {
            let end = unsafe { &*(ev.data as *const mpv_event_end_file) };
            if end.reason == MPV_END_FILE_REASON_ERROR {
                return Err(format!("mpv thumbnails: {}", error(end.error)));
            }
            if end.reason == MPV_END_FILE_REASON_EOF { return Err("end of file".into()); }
        }
        if start.elapsed() > timeout { return Err("mpv thumbnails: timed out".into()); }
    }
}

impl Drop for Thumbnailer {
    fn drop(&mut self) {
        unsafe { mpv_terminate_destroy(self.mpv.0) };
    }
}

fn command_async(mpv: &Handle, args: &[&str]) {
    let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
    let mut ptrs: Vec<*const std::ffi::c_char> = owned.iter().map(|c| c.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    unsafe { mpv_command_async(mpv.0, 0, ptrs.as_mut_ptr()) };
}

fn command(mpv: &Handle, args: &[&str]) -> Result<(), String> {
    let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
    let mut ptrs: Vec<*const std::ffi::c_char> = owned.iter().map(|c| c.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    let rc = unsafe { mpv_command(mpv.0, ptrs.as_mut_ptr()) };
    if rc < 0 { Err(format!("mpv thumbnails: {}", error(rc))) } else { Ok(()) }
}

fn screenshot_raw(mpv: &Handle) -> Result<Frame, String> {
    let cmd = cstr("screenshot-raw");
    let flag = cstr("video");
    let mut values = [
        mpv_node { u: mpv_node_u { string: cmd.as_ptr() as *mut std::ffi::c_char }, format: MPV_FORMAT_STRING },
        mpv_node { u: mpv_node_u { string: flag.as_ptr() as *mut std::ffi::c_char }, format: MPV_FORMAT_STRING },
    ];
    let mut list = mpv_node_list { num: values.len() as i32, values: values.as_mut_ptr(), keys: std::ptr::null_mut() };
    let mut args = mpv_node { u: mpv_node_u { list: &mut list }, format: MPV_FORMAT_NODE_ARRAY };
    let mut result: mpv_node = unsafe { std::mem::zeroed() };
    let rc = unsafe { mpv_command_node(mpv.0, &mut args, &mut result) };
    if rc < 0 { return Err(format!("mpv thumbnails: {}", error(rc))); }
    let out = parse_screenshot(&result);
    unsafe { mpv_free_node_contents(&mut result) };
    out
}

fn parse_screenshot(node: &mpv_node) -> Result<Frame, String> {
    if node.format != MPV_FORMAT_NODE_MAP || unsafe { node.u.list.is_null() } {
        return Err("mpv screenshot: unexpected result".into());
    }
    let list = unsafe { &*node.u.list };
    let mut width = 0u32;
    let mut height = 0u32;
    let mut stride = 0u32;
    let mut format = String::new();
    let mut data: Option<(usize, usize)> = None; // (ptr, len)
    for i in 0..list.num.max(0) as usize {
        let node = unsafe { &*list.values.add(i) };
        let key = if list.keys.is_null() { "" } else {
            let p = unsafe { *list.keys.add(i) };
            if p.is_null() { "" } else { unsafe { CStr::from_ptr(p) }.to_str().unwrap_or("") }
        };
        match key {
            "w" if node.format == MPV_FORMAT_INT64 => width = unsafe { node.u.int64 }.max(0) as u32,
            "h" if node.format == MPV_FORMAT_INT64 => height = unsafe { node.u.int64 }.max(0) as u32,
            "stride" if node.format == MPV_FORMAT_INT64 => stride = unsafe { node.u.int64 }.max(0) as u32,
            "format" if node.format == MPV_FORMAT_STRING => {
                let p = unsafe { node.u.string };
                format = if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() };
            }
            "data" if node.format == MPV_FORMAT_BYTE_ARRAY => {
                let ba = unsafe { &*node.u.ba };
                data = Some((ba.data as usize, ba.size));
            }
            _ => {}
        }
    }
    let (ptr, len) = data.ok_or_else(|| "mpv screenshot: no pixels".to_string())?;
    if width == 0 || height == 0 || stride < width * 4 {
        return Err("mpv screenshot: empty frame".into());
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
    let stride = stride as usize;
    let need = (height as usize - 1) * stride + width as usize * 4;
    if bytes.len() < need { return Err("mpv screenshot: short pixel buffer".into()); }
    let mut rgb = vec![0u8; width as usize * height as usize * 3];
    for y in 0..height as usize {
        let row = &bytes[y * stride..y * stride + width as usize * 4];
        let out = &mut rgb[y * width as usize * 3..(y + 1) * width as usize * 3];
        for x in 0..width as usize {
            let p = &row[x * 4..x * 4 + 4];
            let (r, g, b) = match format.as_str() {
                "bgr0" | "bgra" => (p[2], p[1], p[0]),
                "rgb0" | "rgba" => (p[0], p[1], p[2]),
                "0bgr" | "abgr" => (p[3], p[2], p[1]),
                "0rgb" | "argb" => (p[1], p[2], p[3]),
                _ => return Err(format!("mpv screenshot: unsupported pixel format {format}")),
            };
            out[x * 3] = r;
            out[x * 3 + 1] = g;
            out[x * 3 + 2] = b;
        }
    }
    Ok(Frame { width, height, rgb })
}
