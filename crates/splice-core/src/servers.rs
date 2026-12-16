//! Server reachability model shared by the desktop picker and native clients.

/// Whether a server answered the last time it was checked. Kept in memory only: it is about the
/// network now, not something to trust from last launch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Reach {
    #[default]
    Unknown,
    Checking,
    Online,
    Offline,
}

/// Synchronous reachability probe (`GET /System/Info/Public`) for one server URL.
pub fn probe(url: &str) -> Reach {
    if crate::api::check_server(url).is_ok() { Reach::Online } else { Reach::Offline }
}
