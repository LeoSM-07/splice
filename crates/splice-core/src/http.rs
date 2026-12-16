//! The app's tiny HTTP surface on the desktop: a thin wrapper over `ureq` so `api.rs` reads the
//! same on both targets. The browser version lives in `http_web.rs`.

use serde::{Serialize, de::DeserializeOwned};
use std::io::Read;
use std::sync::OnceLock;

/// What went wrong, in the terms `api::describe` speaks.
pub enum Error {
    /// The server answered a 4xx/5xx.
    Status(u16),
    /// The request never reached an answer (DNS, connection, TLS, cancel).
    Transport(String),
}

pub struct Request(ureq::Request);

pub struct Response(ureq::Response);

impl Response {
    pub fn status(&self) -> u16 { self.0.status() }

    pub fn into_json<T: DeserializeOwned>(self) -> Result<T, String> {
        self.0.into_json().map_err(|e| e.to_string())
    }

    pub fn into_bytes(self) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        Read::read_to_end(&mut self.0.into_reader(), &mut out).map_err(|e| e.to_string())?;
        Ok(out)
    }
}

fn map(e: ureq::Error) -> Error {
    match e {
        ureq::Error::Status(code, _) => Error::Status(code),
        ureq::Error::Transport(t) => Error::Transport(t.to_string()),
    }
}

impl Request {
    pub fn set(self, key: &str, value: &str) -> Self { Self(self.0.set(key, value)) }

    pub fn call(self) -> Result<Response, Error> { self.0.call().map(Response).map_err(map) }

    pub fn send_json(self, body: impl Serialize) -> Result<Response, Error> {
        self.0.send_json(body).map(Response).map_err(map)
    }

    pub fn send_bytes(self, body: &[u8], content_type: &str) -> Result<Response, Error> {
        self.0.set("Content-Type", content_type).send_bytes(body).map(Response).map_err(map)
    }
}

/// One shared agent, so keep-alive connections to the Jellyfin server are reused across the
/// image pool's workers instead of opening a fresh TCP/TLS connection for every poster.
fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(15)).build())
}

pub fn get(url: &str) -> Request { Request(agent().get(url)) }

pub fn post(url: &str) -> Request { Request(agent().post(url)) }

pub fn request(method: &str, url: &str) -> Request { Request(agent().request(method, url)) }
