//! The app's tiny HTTP surface in a browser: `fetch` awaited on the current JSPI task fiber, so
//! the blocking `api.rs` code above it runs unchanged. Every call must come from a `rune_core::task` task
//! work (which `crate::task::spawn` and `rune::Latest` use); elsewhere `fetch` can't be awaited
//! and the request fails with a clear message instead of freezing the page.

use serde::{Serialize, de::DeserializeOwned};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(inline_js = r#"
// Server/API calls time out after this long. A public https page can have its requests to a LAN
// http:// Jellyfin held (Chrome's Local Network Access) or dropped without an answer; without a
// deadline the UI would sit on "Connecting…" indefinitely. Media never goes through this path,
// so a slow transcode or a buffering stream is unaffected.
const API_TIMEOUT_MS = 10000;

export function spliceFetch(method, url, headersJson, body) {
    const controller = new AbortController();
    let timedOut = false;
    const timer = setTimeout(() => { timedOut = true; controller.abort(); }, API_TIMEOUT_MS);
    const init = {
        method, headers: JSON.parse(headersJson), mode: 'cors', credentials: 'omit',
        cache: 'no-store', signal: controller.signal,
    };
    if (body !== undefined && body !== null) init.body = body;
    return fetch(url, init).then(async (response) => {
        const bytes = new Uint8Array(await response.arrayBuffer());
        return { status: response.status, body: bytes };
    }).catch((error) => {
        if (timedOut) {
            let server = url;
            try { server = new URL(url).origin; } catch (e) {}
            const timeout = new Error(server);
            timeout.name = 'SpliceTimeout';
            throw timeout;
        }
        throw error;
    }).finally(() => clearTimeout(timer));
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = spliceFetch)]
    fn splice_fetch(method: &str, url: &str, headers: &str, body: JsValue) -> js_sys::Promise;
}

/// What went wrong, in the terms `api::describe` speaks.
pub enum Error {
    /// The server answered a 4xx/5xx.
    Status(u16),
    /// No answer within the API deadline: the carrier is the server origin, for the message.
    Timeout(String),
    /// The request never reached an answer (CORS, mixed content, offline, DNS).
    Transport(String),
}

pub struct Request {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
}

pub struct Response {
    status: u16,
    body: Vec<u8>,
}

impl Response {
    pub fn status(&self) -> u16 { self.status }

    pub fn into_json<T: DeserializeOwned>(self) -> Result<T, String> {
        serde_json::from_slice(&self.body).map_err(|e| e.to_string())
    }

    pub fn into_bytes(self) -> Result<Vec<u8>, String> { Ok(self.body) }
}

impl Request {
    pub fn set(mut self, key: &str, value: &str) -> Self {
        self.headers.push((key.into(), value.into()));
        self
    }

    pub fn call(self) -> Result<Response, Error> { self.send(None) }

    pub fn send_json(self, body: impl Serialize) -> Result<Response, Error> {
        let bytes = serde_json::to_vec(&body).map_err(|e| Error::Transport(e.to_string()))?;
        self.set("Content-Type", "application/json").send(Some(bytes))
    }

    pub fn send_bytes(self, body: &[u8], content_type: &str) -> Result<Response, Error> {
        self.set("Content-Type", content_type).send(Some(body.to_vec()))
    }

    fn send(self, body: Option<Vec<u8>>) -> Result<Response, Error> {
        if !rune_core::task::can_wait() {
            return Err(Error::Transport("a browser request must run in a rune task".into()));
        }
        let headers = serde_json::to_string(&self.headers).map_err(|e| Error::Transport(e.to_string()))?;
        let body: JsValue = match body {
            Some(bytes) => {
                let array = js_sys::Uint8Array::new_with_length(bytes.len() as u32);
                array.copy_from(&bytes);
                array.into()
            }
            None => JsValue::UNDEFINED,
        };
        let promise = splice_fetch(&self.method, &self.url, &headers, body);
        match rune_core::task::wait(&promise) {
            Some(Ok(value)) => {
                let field = |name: &str| js_sys::Reflect::get(&value, &JsValue::from_str(name)).ok();
                let status = field("status").and_then(|v| v.as_f64()).unwrap_or(0.0) as u16;
                let body = field("body")
                    .and_then(|v| v.dyn_into::<js_sys::Uint8Array>().ok())
                    .map(|bytes| bytes.to_vec())
                    .unwrap_or_default();
                // Native `ureq` answers a 4xx/5xx with an error; keep that shape so `describe`
                // says "Wrong username or password" instead of a JSON parse failure.
                if (400..600).contains(&status) { Err(Error::Status(status)) }
                else if status == 0 { Err(Error::Transport("the browser returned no response".into())) }
                else { Ok(Response { status, body }) }
            }
            Some(Err(error)) => {
                let name = js_sys::Reflect::get(&error, &JsValue::from_str("name")).ok().and_then(|v| v.as_string());
                if name.as_deref() == Some("SpliceTimeout") {
                    Err(Error::Timeout(describe_js(&error)))
                } else {
                    Err(Error::Transport(describe_js(&error)))
                }
            }
            None => Err(Error::Transport("JSPI is unavailable in this browser".into())),
        }
    }
}

fn describe_js(value: &JsValue) -> String {
    let text = value.as_string().or_else(|| {
        value.dyn_ref::<js_sys::Error>().map(|e| String::from(e.message()))
    }).unwrap_or_else(|| "network error".into());
    // Chromium/Firefox report every blocked or unreachable fetch as a bare TypeError. Say what
    // the reader can act on instead: the common causes for a page like this one.
    let lower = text.to_ascii_lowercase();
    if lower.contains("failed to fetch") || lower.contains("networkerror") || lower.contains("load failed") {
        "the browser blocked the request (the server may be offline, may not allow cross-origin requests, or the page and server may be mixed content)".into()
    } else {
        text
    }
}

pub fn get(url: &str) -> Request { request("GET", url) }

pub fn post(url: &str) -> Request { request("POST", url) }

pub fn request(method: &str, url: &str) -> Request {
    Request { method: method.into(), url: url.into(), headers: Vec::new() }
}
