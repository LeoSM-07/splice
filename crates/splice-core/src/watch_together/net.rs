//! Real Jellyfin transport for Watch Together: HTTP calls, websocket receive and clock sampling.
//!
//! This is the only part of Watch Together that touches the network. The engine only sees
//! `HttpRequest` / `Effect`s, which keeps the sync logic testable with a simulated network.

use super::clock::ClockSample;
use super::engine::{HttpOutcome, HttpRequest};
use super::now_ms;
use super::protocol::{parse_utc_time, parse_ws_message, Inbound, field};
use crate::api::Session;
use serde_json::Value;

/// Executes one engine HTTP request against Jellyfin and returns the parsed outcome.
///
/// Every call has a hard deadline so a wedged connection cannot stall the retry/ack loop, and
/// `/GetUtcTime` is sampled with local send/receive timestamps measured around the request.
pub fn execute_http(session: &Session, req: &HttpRequest) -> HttpOutcome {
    let url = format!("{}{}", session.server.trim_end_matches('/'), req.path);
    let auth = crate::api::auth(&session.device_id, session.token.as_deref());
    let is_utc = matches!(req.kind, super::HttpKind::UtcTime);
    let t0 = now_ms();
    let result = call(&url, &auth, &req.method, req.body.as_ref());
    let t3 = now_ms();
    match result {
        Ok((status, value)) => {
            let mut out = HttpOutcome { result: Ok(value.clone()), status: Some(status), clock_sample: None };
            if is_utc && let Some((t1, t2)) = parse_utc_time(&value) {
                out.clock_sample = Some(ClockSample { t0, t1: t1 as f64, t2: t2 as f64, t3 });
            }
            out
        }
        Err((message, status)) => HttpOutcome { result: Err(message), status, clock_sample: None },
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn call(url: &str, auth: &str, method: &str, body: Option<&Value>) -> Result<(u16, Value), (String, Option<u16>)> {
    use std::sync::OnceLock;
    use std::time::Duration;
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    let agent = AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(2))
            .timeout_read(Duration::from_secs(4))
            .timeout_write(Duration::from_secs(4))
            .build()
    });
    let request = agent.request(method, url).set("Authorization", auth);
    let response = match body {
        Some(b) => request.send_json(b.clone()),
        None => request.call(),
    };
    match response {
        Ok(r) => {
            let status = r.status();
            // Empty 204 responses (and endpoints with no body) parse as null.
            let value: Value = r.into_json().unwrap_or(Value::Null);
            Ok((status, value))
        }
        Err(ureq::Error::Status(code, r)) => {
            let text = r.into_string().unwrap_or_default();
            let message = if text.is_empty() { format!("The server answered {code}.") } else { format!("The server answered {code}: {}", text.chars().take(120).collect::<String>()) };
            Err((message, Some(code)))
        }
        Err(ureq::Error::Transport(t)) => Err((format!("Couldn't reach the server ({}).", t.kind()), None)),
    }
}

#[cfg(target_arch = "wasm32")]
fn call(url: &str, auth: &str, method: &str, body: Option<&Value>) -> Result<(u16, Value), (String, Option<u16>)> {
    let request = crate::http::request(method, url).set("Authorization", auth);
    let result = match body {
        Some(b) => request.send_json(b.clone()),
        None => request.call(),
    };
    match result {
        Ok(r) => {
            let status = r.status();
            let value: Value = r.into_json().unwrap_or(Value::Null);
            Ok((status, value))
        }
        Err(crate::http::Error::Status(code)) => Err((format!("The server answered {code}."), Some(code))),
        Err(e) => Err((crate::api::describe(e), None)),
    }
}

/// Websocket lifecycle events delivered by the transport.
#[derive(Clone, Debug)]
pub enum WsEvent {
    Connected,
    Text(String),
    Disconnected(String),
}

/// Builds the authenticated Jellyfin websocket URL (`/socket?api_key=…&deviceId=…`).
pub fn ws_url(session: &Session) -> String {
    let base = session.server.trim_end_matches('/');
    let mut ws = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        format!("ws://{base}")
    };
    ws.push_str("/socket?deviceId=");
    ws.push_str(&url_encode(&session.device_id));
    if let Some(token) = &session.token {
        ws.push_str("&api_key=");
        ws.push_str(&url_encode(token));
    }
    ws
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Turns a raw websocket text frame into a protocol message (exposed for the transport poller).
pub fn parse_text(text: &str) -> Inbound {
    parse_ws_message(text)
}

/// Checks an HTTP response code/body for a successful JSON object/array (used by transport tests
/// and callers that want to validate a response shape).
pub fn has_field(v: &Value, name: &str) -> bool {
    field(v, name).is_some()
}

// ── Native websocket thread ─────────────────────────────────────────────────────────────

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::WsEvent;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    /// Handle to one receive-only websocket connection. Dropping it asks the thread to close.
    pub struct WsConnection {
        stop: Arc<AtomicBool>,
    }

    impl Drop for WsConnection {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
        }
    }

    impl WsConnection {
        pub fn close(&self) {
            self.stop.store(true, Ordering::Relaxed);
        }
    }

    /// Connects to Jellyfin's websocket and delivers `WsEvent`s until closed or stopped.
    /// Reconnection policy lives in the engine; this handles exactly one connection.
    pub fn spawn(url: &str, auth: &str, on_event: impl Fn(WsEvent) + Send + 'static) -> WsConnection {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let url = url.to_string();
        let auth = auth.to_string();
        let _ = std::thread::Builder::new().name("splice-watch-ws".into()).spawn(move || {
            use tungstenite::Message;
            use tungstenite::stream::MaybeTlsStream;
            let request = match tungstenite::client::IntoClientRequest::into_client_request(url.as_str()) {
                Ok(mut r) => {
                    if let Ok(v) = auth.parse() {
                        r.headers_mut().insert("Authorization", v);
                    }
                    r
                }
                Err(e) => {
                    on_event(WsEvent::Disconnected(e.to_string()));
                    return;
                }
            };
            let mut ws = match tungstenite::connect(request) {
                Ok((ws, _)) => ws,
                Err(e) => {
                    on_event(WsEvent::Disconnected(e.to_string()));
                    return;
                }
            };
            // Wake periodically so the stop flag is noticed while idle.
            match ws.get_mut() {
                MaybeTlsStream::Plain(s) => {
                    let _ = s.set_read_timeout(Some(Duration::from_millis(400)));
                }
                MaybeTlsStream::Rustls(s) => {
                    let _ = s.get_ref().set_read_timeout(Some(Duration::from_millis(400)));
                }
                _ => {}
            }
            on_event(WsEvent::Connected);
            loop {
                if stop_thread.load(Ordering::Relaxed) {
                    let _ = ws.close(None);
                    break;
                }
                match ws.read() {
                    Ok(Message::Text(text)) => on_event(WsEvent::Text(text.as_str().to_string())),
                    Ok(Message::Binary(_)) => {}
                    Ok(Message::Ping(payload)) => {
                        let _ = ws.send(Message::Pong(payload));
                    }
                    Ok(Message::Pong(_)) | Ok(Message::Frame(_)) => {}
                    Ok(Message::Close(_)) => {
                        on_event(WsEvent::Disconnected("closed by server".into()));
                        return;
                    }
                    Err(tungstenite::Error::Io(e))
                        if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) =>
                    {
                        continue;
                    }
                    Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                        on_event(WsEvent::Disconnected("connection closed".into()));
                        return;
                    }
                    Err(e) => {
                        on_event(WsEvent::Disconnected(e.to_string()));
                        return;
                    }
                }
            }
        });
        WsConnection { stop }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::{WsConnection, spawn as spawn_ws};

// ── Browser websocket bridge ────────────────────────────────────────────────────────────

#[cfg(target_arch = "wasm32")]
mod web {
    use super::WsEvent;
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen(inline_js = r#"
const watches = new Map();
export function watchWsOpen(id, url) {
    try {
        const ws = new WebSocket(url);
        const entry = { ws, events: [] };
        watches.set(id, entry);
        ws.onopen = () => entry.events.push({ k: 'open', d: '' });
        ws.onmessage = (ev) => entry.events.push({ k: 'text', d: String(ev.data) });
        ws.onerror = () => entry.events.push({ k: 'err', d: 'websocket error' });
        ws.onclose = (ev) => entry.events.push({ k: 'closed', d: 'closed ' + (ev.code || '') });
    } catch (e) {
        watches.set(id, { ws: null, events: [{ k: 'closed', d: String(e) }] });
    }
}
export function watchWsPoll(id) {
    const entry = watches.get(id);
    if (!entry) return '[]';
    const out = entry.events.splice(0, entry.events.length);
    return JSON.stringify(out);
}
export function watchWsClose(id) {
    const entry = watches.get(id);
    if (entry) {
        watches.delete(id);
        try { entry.ws && entry.ws.close(); } catch (e) {}
    }
}
"#)]
    extern "C" {
        #[wasm_bindgen(js_name = watchWsOpen)]
        fn js_open(id: u32, url: &str);
        #[wasm_bindgen(js_name = watchWsPoll)]
        fn js_poll(id: u32) -> String;
        #[wasm_bindgen(js_name = watchWsClose)]
        fn js_close(id: u32);
    }

    pub fn open(id: u32, url: &str) {
        js_open(id, url);
    }

    pub fn close(id: u32) {
        js_close(id);
    }

    pub fn poll(id: u32) -> Vec<WsEvent> {
        let raw = js_poll(id);
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else { return Vec::new() };
        let Some(arr) = v.as_array() else { return Vec::new() };
        arr.iter()
            .filter_map(|e| {
                let k = e.get("k")?.as_str()?;
                let d = e.get("d").and_then(|x| x.as_str()).unwrap_or("").to_string();
                Some(match k {
                    "open" => WsEvent::Connected,
                    "text" => WsEvent::Text(d),
                    "err" => WsEvent::Disconnected(d),
                    "closed" => WsEvent::Disconnected(d),
                    _ => return None,
                })
            })
            .collect()
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::{open as web_ws_open, close as web_ws_close, poll as web_ws_poll};
