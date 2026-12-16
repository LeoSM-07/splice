//! Profiles and servers: every server this Mac knows, the users signed in on each with their own
//! token, and the profile last in use per server. Switching is instant: the profile's cache
//! (`cache::Store` is per server+user) shows at once and refreshes behind it; a playing video
//! stops first, its stop reported with the old profile's token.
//!
//! Stored in `profiles.json` in the support directory, readable by this user only (0600, its
//! directory 0700). Not the Keychain: the app is ad-hoc signed, so every new build is another
//! identity to the Keychain and would ask for the login password at launch.
//!
//! The file is a list of servers. Before servers were a list it was one server's fields; that
//! shape (and the even older `session.json`) is migrated on load, so an existing install opens
//! on the same server with no user action.

use crate::api::{self, Session};
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Profile {
    pub user_id: String,
    pub name: String,
    pub image_tag: Option<String>,
    pub token: String,
    pub device_id: String,
}

/// One known server: its address, the name it reports, the profiles signed in on it and the one
/// last in use.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Server {
    pub url: String,
    pub name: String,
    #[serde(default)]
    pub list: Vec<Profile>,
    #[serde(default)]
    pub active: Option<String>,
}

impl Server {
    pub fn get(&self, user_id: &str) -> Option<&Profile> { self.list.iter().find(|p| p.user_id == user_id) }

    pub fn session(&self, user_id: &str) -> Option<Session> {
        let p = self.get(user_id)?;
        Some(Session {
            server: self.url.clone(), server_name: self.name.clone(), device_id: p.device_id.clone(),
            token: Some(p.token.clone()), user_id: p.user_id.clone(), user_name: p.name.clone(),
            auto_play: true,
        })
    }

    pub fn active_session(&self) -> Option<Session> { self.session(self.active.as_deref()?) }
}

/// Every server this Mac knows, and the one in use. Each server keeps its own list of profiles,
/// so switching never mixes tokens and each keeps its last active profile.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Profiles {
    #[serde(default)]
    pub servers: Vec<Server>,
    /// The address of the server in use.
    #[serde(default)]
    pub current: Option<String>,
}

/// `profiles.json` before servers were a list: one server and its profiles, flat.
#[derive(Deserialize)]
struct Legacy {
    #[serde(default)]
    server: String,
    #[serde(default)]
    server_name: String,
    #[serde(default)]
    list: Vec<Profile>,
    #[serde(default)]
    active: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
fn file() -> PathBuf { crate::paths::storage_root().join("profiles.json") }

impl Profiles {
    /// `profiles.json` in either shape, else the single session saved before profiles (then
    /// removed: it held the token in a file anyone could read). Migrating writes the new shape.
    /// A file this app can't read is left untouched (nothing is ever overwritten half-understood).
    pub fn load() -> Profiles {
        let existing = crate::store::read("profiles.json");
        let (mut p, readable) = match &existing {
            Some(b) => match serde_json::from_slice::<Value>(b) {
                Ok(v) if v.get("servers").is_some() => match serde_json::from_value::<Profiles>(v) {
                    Ok(p) => (p, true),
                    Err(_) => (Profiles::default(), false),
                },
                Ok(v) => match serde_json::from_value::<Legacy>(v) {
                    // The flat, single-server file.
                    Ok(old) => (Profiles::from_legacy(old), true),
                    Err(_) => (Profiles::default(), false),
                },
                Err(_) => (Profiles::default(), false),
            },
            None => (Profiles::default(), false),
        };
        let mut had_session = false;
        if p.servers.is_empty() && let Some(old) = api::load_session() {
            p.merge_session(old);
            had_session = true;
        }
        p.normalize();
        // A file this app can't read is never overwritten: migrating into a fresh one is only
        // safe when there was no file, or when the file was understood.
        if readable || existing.is_none() { p.save(); }
        // The pre-profiles session file held a token in a world-readable file: drop it once its
        // server is in `profiles.json`.
        if readable || (had_session && existing.is_none()) {
            crate::store::remove("session.json");
        }
        p
    }

    fn from_legacy(old: Legacy) -> Profiles {
        let mut p = Profiles::default();
        if !old.server.is_empty() {
            p.current = Some(old.server.clone());
            p.servers.push(Server { url: old.server, name: old.server_name, list: old.list, active: old.active });
        }
        p
    }

    fn merge_session(&mut self, old: Session) {
        if old.server.is_empty() { return; }
        let mut server = Server { url: old.server.clone(), name: old.server_name, ..Default::default() };
        if let Some(token) = old.token {
            server.list.push(Profile { user_id: old.user_id.clone(), name: old.user_name, image_tag: None, token, device_id: old.device_id });
            server.active = Some(old.user_id);
        }
        self.servers.push(server);
        self.current = Some(old.server);
    }

    /// A valid `current` (the first server when it's missing or names one that's gone) and no
    /// duplicate addresses.
    fn normalize(&mut self) {
        let mut seen: Vec<String> = Vec::new();
        self.servers.retain(|v| !v.url.is_empty() && seen.iter().all(|u| u != &v.url) && { seen.push(v.url.clone()); true });
        for v in &mut self.servers {
            // A profile signed out in one place left the other's pointer dangling.
            if v.active.as_ref().is_some_and(|a| v.get(a).is_none()) { v.active = None; }
        }
        if self.current.as_ref().is_none_or(|c| !self.servers.iter().any(|v| &v.url == c)) {
            self.current = self.servers.first().map(|v| v.url.clone());
        }
    }

    pub fn current(&self) -> Option<&Server> {
        let c = self.current.as_deref()?;
        self.servers.iter().find(|v| v.url == c)
    }

    pub fn current_mut(&mut self) -> Option<&mut Server> {
        let c = self.current.clone()?;
        self.servers.iter_mut().find(|v| v.url == c)
    }

    pub fn url(&self) -> &str { self.current().map(|v| v.url.as_str()).unwrap_or("") }
    pub fn server_name(&self) -> &str { self.current().map(|v| v.name.as_str()).unwrap_or("") }
    pub fn list(&self) -> &[Profile] { self.current().map(|v| v.list.as_slice()).unwrap_or(&[]) }
    pub fn active(&self) -> Option<&str> { self.current().and_then(|v| v.active.as_deref()) }

    pub fn get(&self, user_id: &str) -> Option<&Profile> { self.current()?.get(user_id) }

    /// The current server's `user_id` session.
    pub fn session(&self, user_id: &str) -> Option<Session> { self.current()?.session(user_id) }

    pub fn active_session(&self) -> Option<Session> { self.current()?.active_session() }

    /// Makes sure `url` is a known server (named `name`), makes it the one in use and returns it.
    pub fn ensure(&mut self, url: &str, name: &str) -> &mut Server {
        match self.servers.iter_mut().find(|v| v.url == url) {
            Some(v) => v.name = name.to_string(),
            None => self.servers.push(Server { url: url.into(), name: name.into(), ..Default::default() }),
        }
        self.current = Some(url.into());
        self.servers.iter_mut().find(|v| v.url == url).expect("just ensured")
    }

    /// Forgets `url`. When it was the one in use, `current` is cleared (the caller picks the next
    /// server through `switch_server`, or goes to first-run setup when none remain).
    pub fn remove(&mut self, url: &str) -> bool {
        let before = self.servers.len();
        self.servers.retain(|v| v.url != url);
        if self.servers.len() == before { return false; }
        if self.current.as_deref() == Some(url) { self.current = None; }
        true
    }

    /// Renames the server at `url` and returns the new name when it was found.
    pub fn rename(&mut self, url: &str, name: &str) -> Option<String> {
        let name = name.trim();
        if name.is_empty() { return None; }
        let v = self.servers.iter_mut().find(|v| v.url == url)?;
        v.name = name.to_string();
        Some(v.name.clone())
    }

    /// Moves the server at `old` to `new`. Refused when `new` is empty or already another
    /// server's address; the caller saves. The profiles and their tokens are untouched.
    pub fn set_url(&mut self, old: &str, new: &str) -> bool {
        let new = new.trim().trim_end_matches('/');
        if new.is_empty() || old == new || self.servers.iter().any(|v| v.url == new) { return false; }
        if !self.servers.iter().any(|v| v.url == old) { return false; }
        let was_current = self.current.as_deref() == Some(old);
        if let Some(v) = self.servers.iter_mut().find(|v| v.url == old) { v.url = new.to_string(); }
        if was_current { self.current = Some(new.to_string()); }
        true
    }

    /// Written to a temp file created 0600, then renamed over the old one. A browser has no file
    /// modes; `localStorage` in `store` stands in for the file.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn save(&self) {
        let path = file();
        let dir = path.parent().unwrap();
        let _ = std::fs::create_dir_all(dir);
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let bytes = serde_json::to_vec_pretty(self).unwrap_or_default();
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
            let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp) else { return };
            let ok = std::io::Write::write_all(&mut f, &bytes).is_ok();
            drop(f);
            if ok { let _ = std::fs::rename(&tmp, &path); } else { let _ = std::fs::remove_file(&tmp); }
        }
        #[cfg(not(unix))]
        {
            let ok = std::fs::write(&tmp, &bytes).is_ok();
            if ok { let _ = std::fs::rename(&tmp, &path); } else { let _ = std::fs::remove_file(&tmp); }
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub fn save(&self) {
        crate::store::write("profiles.json", &serde_json::to_vec_pretty(self).unwrap_or_default());
    }
}

