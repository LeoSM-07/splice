//! Jellyfin over blocking HTTP (`ureq`), and the saved session on disk.
//! Every call here runs off the UI thread (or inline in headless scenes).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;

const CLIENT: &str = "Splice";
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// An environment variable as a string.
pub fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// An environment variable read as a flag/OS string.
pub fn env_os(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name)
}

/// Page size for library grids (`SPLICE_PAGE` overrides, for testing paging).
pub fn page() -> usize {
    env_var("SPLICE_PAGE").and_then(|v| v.parse().ok()).unwrap_or(100)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    pub server: String,
    pub server_name: String,
    pub device_id: String,
    pub token: Option<String>,
    pub user_id: String,
    pub user_name: String,
    /// The Jellyfin user's `EnableNextEpisodeAutoPlay` (true when the server doesn't say).
    #[serde(default = "default_true")]
    pub auto_play: bool,
}

fn default_true() -> bool { true }

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Item {
    pub id: String,
    pub kind: String,
    pub series_id: Option<String>,
    pub season_id: Option<String>,
    pub title: String,
    pub sub: String,
    /// (item id whose Primary image to show, its tag)
    pub image: Option<(String, String)>,
    /// The backdrop (the series' for an episode) and logo, for prefetching the detail page.
    #[serde(default)]
    pub backdrop: Option<(String, String)>,
    #[serde(default)]
    pub logo: Option<(String, String)>,
    #[serde(default)]
    pub year: String,
    /// The user's marks, for the card's menu and its progress bar.
    #[serde(default)]
    pub played: bool,
    #[serde(default)]
    pub favorite: bool,
    /// Seconds to resume from (0 when not started).
    #[serde(default)]
    pub position: f64,
    /// 0..1 when partly watched.
    #[serde(default)]
    pub progress: Option<f64>,
    #[serde(default)]
    pub can_delete: bool,
    /// "Season 1" for an episode.
    #[serde(default)]
    pub season_name: Option<String>,
    /// BlurHashes for `image` and `backdrop`, drawn until the pictures arrive.
    #[serde(default)]
    pub image_hash: Option<String>,
    #[serde(default)]
    pub backdrop_hash: Option<String>,
    #[serde(default)]
    pub original: String,
    /// Runtime in seconds (0 when the server doesn't say).
    #[serde(default)]
    pub runtime_secs: f64,
    /// An episode's own still (Primary image), for landscape cards on person pages.
    #[serde(default)]
    pub still: Option<(String, String)>,
    #[serde(default)]
    pub still_hash: Option<String>,
}

/// One movie or series, for the detail page.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Info {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub year: String,
    pub rating: Option<String>,
    pub score: Option<f64>,
    pub runtime: Option<String>,
    pub genres: Vec<String>,
    pub overview: String,
    pub poster: Option<(String, String)>,
    pub backdrop: Option<(String, String)>,
    pub logo: Option<(String, String)>,
    /// Seconds to resume from (0 when not started).
    pub resume: f64,
    /// The user's marks, so a detail page's menu knows which way they toggle.
    #[serde(default)]
    pub played: bool,
    #[serde(default)]
    pub favorite: bool,
    /// Whether the server would let this user delete the item.
    #[serde(default)]
    pub can_delete: bool,
    #[serde(default)]
    pub poster_hash: Option<String>,
    #[serde(default)]
    pub backdrop_hash: Option<String>,
    /// Cast and crew from the item's `People` field (actors first, Jellyfin's order).
    #[serde(default)]
    pub people: Vec<Person>,
    /// Studio / network names from the item's `Studios` field.
    #[serde(default)]
    pub studios: Vec<String>,
}

/// One person's detail page: bio, dates, links and filmography from the library.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct PersonInfo {
    pub id: String,
    pub name: String,
    pub overview: String,
    /// ISO date (YYYY-MM-DD) from `PremiereDate`.
    #[serde(default)]
    pub birth_date: Option<String>,
    /// ISO date (YYYY-MM-DD) from `EndDate`.
    #[serde(default)]
    pub death_date: Option<String>,
    #[serde(default)]
    pub birth_place: Option<String>,
    #[serde(default)]
    pub image: Option<(String, String)>,
    #[serde(default)]
    pub backdrop: Option<(String, String)>,
    #[serde(default)]
    pub backdrop_hash: Option<String>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub imdb: Option<String>,
    #[serde(default)]
    pub tmdb: Option<String>,
    #[serde(default)]
    pub movies: Vec<Item>,
    #[serde(default)]
    pub shows: Vec<Item>,
    #[serde(default)]
    pub episodes: Vec<Item>,
}

/// What kind of hub page a genre/studio/network name opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HubKind { Genre, Studio, Network }

impl HubKind {
    /// The Jellyfin collection segment for this hub's images and detail endpoint.
    pub fn collection(self) -> &'static str {
        match self { HubKind::Genre => "Genres", HubKind::Studio | HubKind::Network => "Studios" }
    }
    pub fn label(self) -> &'static str {
        match self { HubKind::Genre => "Genre", HubKind::Studio => "Studio", HubKind::Network => "Network" }
    }
    pub fn id(self) -> &'static str {
        match self { HubKind::Genre => "genre", HubKind::Studio => "studio", HubKind::Network => "network" }
    }
}

/// A genre/studio page's optional brand art.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct HubMeta {
    pub name: String,
    pub logo: Option<(String, String)>,
    pub backdrop: Option<(String, String)>,
    pub backdrop_hash: Option<String>,
}

/// The movies and shows tagged with one genre or studio, with their totals.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct HubResults {
    #[serde(default)]
    pub movies: Vec<Item>,
    #[serde(default)]
    pub shows: Vec<Item>,
    #[serde(default)]
    pub movie_total: usize,
    #[serde(default)]
    pub show_total: usize,
}

/// A person on an item's `People` list, for the detail page's Cast & Crew row.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Person {
    pub id: String,
    pub name: String,
    /// The character or job, e.g. "Actor" or "Director".
    #[serde(default)]
    pub role: Option<String>,
    /// Jellyfin's `Type` on the person ("Actor", "Director", …).
    #[serde(default)]
    pub kind: String,
    /// (person id, primary image tag), for the round avatar.
    #[serde(default)]
    pub image: Option<(String, String)>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Season { pub id: String, pub name: String }

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Episode {
    pub id: String,
    pub number: Option<u64>,
    pub title: String,
    pub runtime: Option<String>,
    pub overview: String,
    pub still: Option<(String, String)>,
    pub played: bool,
    /// 0..1 when partly watched.
    pub progress: Option<f64>,
    pub resume: f64,
    pub season: Option<u64>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub can_delete: bool,
    #[serde(default)]
    pub still_hash: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Library {
    pub id: String,
    pub name: String,
    pub kind: String,
}

pub fn auth(device_id: &str, token: Option<&str>) -> String {
    let os = if cfg!(target_arch = "wasm32") { "Web" } else { std::env::consts::OS };
    let mut h = format!(
        r#"MediaBrowser Client="{CLIENT}", Device="{}", DeviceId="{device_id}", Version="{VERSION}""#,
        os
    );
    if let Some(t) = token {
        h.push_str(&format!(r#", Token="{t}""#));
    }
    h
}

pub fn describe(e: crate::http::Error) -> String {
    match e {
        crate::http::Error::Status(401) => "Wrong username or password.".into(),
        crate::http::Error::Status(code) => format!("The server answered {code}."),
        // The browser's `fetch` path has a deadline; name the server and the likely cause, since
        // Chrome's Local Network Access prompt is the usual reason a LAN address never answers.
        #[cfg(target_arch = "wasm32")]
        crate::http::Error::Timeout(server) => format!(
            "Couldn't reach {server}. If it's on your local network, your browser may be blocking it. \
             Allow local network access for this site, or use an https address."
        ),
        crate::http::Error::Transport(t) => format!("Couldn't reach the server ({t})."),
    }
}

pub fn normalize(url: &str) -> String {
    let u = url.trim().trim_end_matches('/');
    if u.starts_with("http://") || u.starts_with("https://") { u.into() } else { format!("http://{u}") }
}

/// Whether the page itself is served over HTTPS: media and `fetch` from an http:// server are
/// then blocked as mixed content, before Jellyfin can answer.
#[cfg(target_arch = "wasm32")]
fn page_is_https() -> bool {
    js_sys::Reflect::get(&js_sys::global(), &"location".into()).ok()
        .and_then(|l| js_sys::Reflect::get(&l, &"protocol".into()).ok())
        .and_then(|p| p.as_string())
        .is_some_and(|p| p == "https:")
}

/// A loopback address: browsers treat `http://localhost`, `127.0.0.1` and `[::1]` as potentially
/// trustworthy, so they are not mixed content even on an https page (the preview deploy and the
/// local fixture rely on this).
#[cfg(target_arch = "wasm32")]
fn is_loopback(server: &str) -> bool {
    let Some(rest) = server.strip_prefix("http://") else { return false };
    let host = rest.split('/').next().unwrap_or(rest);
    // Keep a bracketed IPv6 host whole; a host:port drops the port.
    let host = if host.starts_with('[') {
        host.split(']').next().map_or(host, |h| &host[..h.len() + 1])
    } else {
        host.rsplit_once(':').map_or(host, |(h, port)| {
            if port.chars().all(|c| c.is_ascii_digit()) { h } else { host }
        })
    };
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

/// Checks `/System/Info/Public`; returns (normalized URL, server name).
pub fn check_server(url: &str) -> Result<(String, String), String> {
    let server = normalize(url);
    #[cfg(target_arch = "wasm32")]
    if server.starts_with("http://") && !is_loopback(&server) && page_is_https() {
        return Err(format!(
            "This page is served over HTTPS, so the browser blocks the http:// server {server}. \
             Use an https:// server address, or a localhost address."
        ));
    }
    let v: Value = crate::http::get(&format!("{server}/System/Info/Public")).call().map_err(describe)?
        .into_json().map_err(|_| "That doesn't look like a Jellyfin server.".to_string())?;
    let name = v["ServerName"].as_str().ok_or("That doesn't look like a Jellyfin server.")?;
    Ok((server, name.to_string()))
}

pub fn sign_in(server: &str, server_name: &str, user: &str, pw: &str) -> Result<Session, String> {
    let device_id = new_device_id();
    let v: Value = crate::http::post(&format!("{server}/Users/AuthenticateByName"))
        .set("Authorization", &auth(&device_id, None))
        .send_json(serde_json::json!({ "Username": user, "Pw": pw })).map_err(describe)?
        .into_json().map_err(|e| e.to_string())?;
    Ok(Session {
        server: server.into(),
        server_name: server_name.into(),
        device_id,
        token: v["AccessToken"].as_str().map(Into::into),
        user_id: v["User"]["Id"].as_str().unwrap_or_default().into(),
        user_name: v["User"]["Name"].as_str().unwrap_or(user).into(),
        auto_play: v["User"]["Configuration"]["EnableNextEpisodeAutoPlay"].as_bool().unwrap_or(true),
    })
}

pub fn sign_out(s: &Session) {
    let _ = crate::http::post(&format!("{}/Sessions/Logout", s.server))
        .set("Authorization", &auth(&s.device_id, s.token.as_deref())).call();
}

pub fn get(s: &Session, path: &str) -> Result<Value, String> {
    crate::http::get(&format!("{}{path}", s.server))
        .set("Authorization", &auth(&s.device_id, s.token.as_deref()))
        .call().map_err(describe)?.into_json().map_err(|e| e.to_string())
}

fn items(v: &Value) -> Vec<Item> {
    let list = v.get("Items").unwrap_or(v).as_array().cloned().unwrap_or_default();
    list.iter().map(item).collect()
}

fn item(v: &Value) -> Item {
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    let episode = s("Type") == "Episode";
    let year = v["ProductionYear"].as_u64().map(|y| y.to_string()).unwrap_or_default();
    let kind = s("Type");
    let (title, sub) = if episode {
        let se = match (v["ParentIndexNumber"].as_u64(), v["IndexNumber"].as_u64()) {
            (Some(a), Some(b)) => format!("S{a}:E{b} · "),
            _ => String::new(),
        };
        (s("SeriesName"), format!("{se}{}", s("Name")))
    } else if kind == "Audio" {
        let artist = v["Artists"].get(0).and_then(|x| x.as_str()).filter(|x| !x.is_empty())
            .or_else(|| v["AlbumArtist"].as_str()).unwrap_or_default();
        let album = v["Album"].as_str().unwrap_or_default();
        let sub = [artist, album].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
        (s("Name"), sub)
    } else {
        (s("Name"), year.clone())
    };
    let own = v["ImageTags"]["Primary"].as_str().map(|t| (s("Id"), t.to_string()));
    let series = v["SeriesPrimaryImageTag"].as_str().map(|t| (s("SeriesId"), t.to_string()));
    let still = if episode { own.clone() } else { None };
    let still_hash = still.as_ref().and_then(|(_, t)| blur(v, "Primary", t));
    let image = if episode { series.or(own) } else { own };
    let opt = |k: &str| v[k].as_str().map(String::from);
    let backdrop = v["BackdropImageTags"][0].as_str().map(|t| (s("Id"), t.to_string()))
        .or_else(|| Some((v["ParentBackdropItemId"].as_str()?.to_string(), v["ParentBackdropImageTags"][0].as_str()?.to_string())));
    let logo = v["ImageTags"]["Logo"].as_str().map(|t| (s("Id"), t.to_string()))
        .or_else(|| Some((v["ParentLogoItemId"].as_str()?.to_string(), v["ParentLogoImageTag"].as_str()?.to_string())));
    let year = match (v["ProductionYear"].as_u64(), s("Type").as_str()) {
        (Some(y), "Series") => match (v["Status"].as_str(), v["EndDate"].as_str()) {
            (Some("Continuing"), _) => format!("{y}–"),
            (_, Some(end)) if end.len() >= 4 && !end.starts_with(&y.to_string()) => format!("{y}–{}", &end[..4]),
            _ => y.to_string(),
        },
        (Some(y), _) => y.to_string(),
        _ => String::new(),
    };
    let image_hash = image.as_ref().and_then(|(_, t)| blur(v, "Primary", t));
    let backdrop_hash = backdrop.as_ref().and_then(|(_, t)| blur(v, "Backdrop", t));
    let ud = &v["UserData"];
    let season_name = opt("SeasonName").or_else(|| v["ParentIndexNumber"].as_u64().map(|n| format!("Season {n}")));
    Item {
        id: s("Id"), kind: s("Type"), series_id: opt("SeriesId"), season_id: opt("SeasonId"), title, sub, image, backdrop, logo, year,
        image_hash, backdrop_hash, original: s("OriginalTitle"),
        played: ud["Played"].as_bool().unwrap_or(false),
        favorite: ud["IsFavorite"].as_bool().unwrap_or(false),
        position: ticks(&ud["PlaybackPositionTicks"]),
        progress: ud["PlayedPercentage"].as_f64().filter(|p| *p > 0.0).map(|p| p / 100.0),
        can_delete: v["CanDelete"].as_bool().unwrap_or(false),
        season_name,
        runtime_secs: ticks(&v["RunTimeTicks"]),
        still, still_hash,
    }
}

/// The BlurHash Jellyfin sent for an image of `kind` with `tag` (related items' images, a
/// series' poster for its episode, sit in the same map).
fn blur(v: &Value, kind: &str, tag: &str) -> Option<String> {
    v["ImageBlurHashes"][kind][tag].as_str().map(String::from)
}

/// The people Jellyfin returns with an item's `Fields=People`.
fn people(v: &Value) -> Vec<Person> {
    v["People"].as_array().cloned().unwrap_or_default().iter().map(|p| {
        let id = p["Id"].as_str().unwrap_or_default().to_string();
        let tag = p["PrimaryImageTag"].as_str().or_else(|| p["ImageTags"]["Primary"].as_str());
        Person {
            image: tag.map(|t| (id.clone(), t.to_string())),
            id,
            name: p["Name"].as_str().unwrap_or_default().to_string(),
            role: p["Role"].as_str().filter(|r| !r.is_empty()).map(String::from),
            kind: p["Type"].as_str().unwrap_or_default().to_string(),
        }
    }).collect()
}

fn runtime(v: &Value) -> Option<String> {
    let min = v["RunTimeTicks"].as_u64()? / 600_000_000;
    Some(if min >= 60 { format!("{}h {}m", min / 60, min % 60) } else { format!("{min}m") })
}

pub fn tag(v: &Value, id: &str, kind: &str) -> Option<(String, String)> {
    v["ImageTags"][kind].as_str().map(|t| (id.to_string(), t.to_string()))
}

pub fn info(s: &Session, id: &str) -> Result<Info, String> {
    let v = get(s, &format!("/Items/{}?userId={}&Fields=Genres,Overview,ChildCount,People,Studios,CanDelete", enc(id), enc(&s.user_id)))?;
    Ok(info_from_dto(id, &v))
}

/// The detail-page `Info` parsed from a full Jellyfin item DTO (`/Users/{userId}/Items/{id}`).
pub fn info_from_dto(id: &str, v: &Value) -> Info {
    let str_ = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    let kind = str_("Type");
    let year = match (v["ProductionYear"].as_u64(), v["EndDate"].as_str(), v["Status"].as_str()) {
        (Some(y), _, Some("Continuing")) if kind == "Series" => format!("{y}–"),
        (Some(y), Some(end), _) if kind == "Series" && !end.starts_with(&y.to_string()) => format!("{y}–{}", &end[..4]),
        (Some(y), _, _) => y.to_string(),
        _ => String::new(),
    };
    let backdrop = v["BackdropImageTags"][0].as_str().map(|t| (id.to_string(), t.to_string()))
        .or_else(|| Some((v["ParentBackdropItemId"].as_str()?.to_string(), v["ParentBackdropImageTags"][0].as_str()?.to_string())));
    Info {
        id: id.into(),
        title: str_("Name"),
        year,
        rating: v["OfficialRating"].as_str().map(Into::into),
        score: v["CommunityRating"].as_f64(),
        runtime: if kind == "Series" { None } else { runtime(&v) },
        genres: v["Genres"].as_array().map(|g| g.iter().filter_map(|x| x.as_str().map(Into::into)).collect()).unwrap_or_default(),
        overview: str_("Overview"),
        poster: tag(&v, id, "Primary"),
        logo: tag(&v, id, "Logo"),
        backdrop,
        resume: ticks(&v["UserData"]["PlaybackPositionTicks"]),
        played: v["UserData"]["Played"].as_bool().unwrap_or(false),
        favorite: v["UserData"]["IsFavorite"].as_bool().unwrap_or(false),
        can_delete: v["CanDelete"].as_bool().unwrap_or(false),
        poster_hash: v["ImageTags"]["Primary"].as_str().and_then(|t| blur(&v, "Primary", t)),
        backdrop_hash: v["BackdropImageTags"][0].as_str().or(v["ParentBackdropImageTags"][0].as_str()).and_then(|t| blur(&v, "Backdrop", t)),
        people: people(&v),
        studios: v["Studios"].as_array().map(|a| a.iter().filter_map(|x| x["Name"].as_str().filter(|n| !n.is_empty()).map(String::from)).collect()).unwrap_or_default(),
        kind,
    }
}

/// One person's details and filmography (movies, shows, episodes) for the person page.
pub fn person(s: &Session, id: &str) -> Result<PersonInfo, String> {
    let v = get(s, &format!("/Items/{}?userId={}&Fields=Overview,ProviderIds,ProductionLocations", enc(id), enc(&s.user_id)))?;
    let s_str = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    let date = |k: &str| v[k].as_str().and_then(|d| {
        let d = d.trim();
        (d.len() >= 10 && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-').then(|| d[..10].to_string())
    });
    let providers = v["ProviderIds"].as_object();
    let provider = |key: &str| providers.and_then(|m| m.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).and_then(|(_, val)| val.as_str().map(String::from)));
    let birth_place = v["ProductionLocations"].as_array()
        .and_then(|a| a.iter().filter_map(|x| x.as_str()).find(|x| !x.trim().is_empty()).map(String::from))
        .or_else(|| v["PlaceOfBirth"].as_str().filter(|x| !x.trim().is_empty()).map(String::from));
    let image = tag(&v, id, "Primary");
    let backdrop = v["BackdropImageTags"][0].as_str().map(|t| (id.to_string(), t.to_string()));
    let backdrop_hash = v["BackdropImageTags"][0].as_str().and_then(|t| blur(&v, "Backdrop", t));
    let field = "Fields=ProductionYear,Status,EndDate,OriginalTitle,PrimaryImageAspectRatio,ParentIndexNumber,IndexNumber,SeriesName,SeasonName&EnableImageTypes=Primary,Backdrop,Logo&ImageTypeLimit=1";
    let filmography = |ty: &str, limit: usize| -> Result<Vec<Item>, String> {
        let sort = if ty == "Episode" { "PremiereDate,ProductionYear,SeriesSortName,IndexNumber" } else { "PremiereDate,ProductionYear,SortName" };
        let v = get(s, &format!(
            "/Items?userId={}&PersonIds={}&Recursive=true&IncludeItemTypes={ty}&SortBy={sort}&SortOrder=Descending&StartIndex=0&Limit={limit}&{field}",
            enc(&s.user_id), enc(id)
        ))?;
        Ok(items(&v))
    };
    Ok(PersonInfo {
        id: id.to_string(),
        name: s_str("Name"),
        overview: s_str("Overview"),
        birth_date: date("PremiereDate"),
        death_date: date("EndDate"),
        birth_place,
        image,
        backdrop,
        backdrop_hash,
        favorite: v["UserData"]["IsFavorite"].as_bool().unwrap_or(false),
        imdb: provider("IMDb"),
        tmdb: provider("Tmdb").or_else(|| provider("TMDb")),
        movies: filmography("Movie", 120)?,
        shows: filmography("Series", 120)?,
        episodes: filmography("Episode", 120)?,
    })
}

/// A studio or genre's optional logo/backdrop. Missing brand art is not an error.
pub fn hub_meta(s: &Session, kind: HubKind, name: &str) -> HubMeta {
    let mut meta = HubMeta { name: name.to_string(), ..Default::default() };
    let Ok(v) = get(s, &format!("/{}/{}?userId={}", kind.collection(), enc(name), enc(&s.user_id))) else { return meta; };
    let tag = v["ImageTags"]["Logo"].as_str().or_else(|| v["ImageTags"]["Primary"].as_str());
    if let Some(t) = tag { meta.logo = Some((name.to_string(), t.to_string())); }
    if let Some(t) = v["BackdropImageTags"][0].as_str() {
        meta.backdrop = Some((name.to_string(), t.to_string()));
        meta.backdrop_hash = v["ImageBlurHashes"]["Backdrop"][t].as_str().map(String::from);
    }
    meta
}

fn hub_query(s: &Session, kind: HubKind, name: &str, ty: &str, sort_by: &str, sort_order: &str, watched: Option<crate::filters::WatchedState>, favorites: bool) -> Result<(Vec<Item>, usize), String> {
    let mut path = format!(
        "/Items?userId={}&IncludeItemTypes={ty}&Recursive=true&SortBy={sort_by}&SortOrder={sort_order}&StartIndex=0&Limit=500&{FIELDS}",
        enc(&s.user_id)
    );
    match kind {
        HubKind::Genre => path.push_str(&format!("&Genres={}", enc(name))),
        HubKind::Studio | HubKind::Network => path.push_str(&format!("&Studios={}", enc(name))),
    }
    use crate::filters::WatchedState;
    match watched {
        Some(WatchedState::Unwatched) => path.push_str("&Filters=IsUnplayed"),
        Some(WatchedState::InProgress) => path.push_str("&Filters=IsResumable"),
        Some(WatchedState::Watched) => path.push_str("&IsPlayed=true"),
        None => {}
    }
    if favorites { path.push_str("&IsFavorite=true"); }
    let v = get(s, &path)?;
    Ok((items(&v), v["TotalRecordCount"].as_u64().unwrap_or(0) as usize))
}

/// The movies and shows on a genre/studio page, sorted and filtered like a library view.
pub fn hub_items(s: &Session, kind: HubKind, name: &str, sort: crate::filters::Sort, watched: Option<crate::filters::WatchedState>, favorites: bool) -> Result<HubResults, String> {
    let wire = if sort.key == crate::filters::SortKey::Random { "SortName" } else { sort.key.wire() };
    let order = sort.dir.wire();
    let (mut movies, movie_total) = hub_query(s, kind, name, "Movie", wire, order, watched, favorites)?;
    let (mut shows, show_total) = hub_query(s, kind, name, "Series", wire, order, watched, favorites)?;
    if sort.key == crate::filters::SortKey::Random {
        crate::filters::shuffle_deterministic(&mut movies, &format!("hub-{}-{name}-movies", kind.id()));
        crate::filters::shuffle_deterministic(&mut shows, &format!("hub-{}-{name}-shows", kind.id()));
    }
    Ok(HubResults { movies, shows, movie_total, show_total })
}

/// A resolved display name and Jellyfin type for one item, for the saved-shows list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemName {
    pub id: String,
    pub name: String,
    pub kind: String,
}

/// Resolves names and types for a batch of item ids with one `/Items?Ids=…` request.
pub fn item_names(s: &Session, ids: &[String]) -> Result<Vec<ItemName>, String> {
    let mut out = Vec::new();
    for chunk in ids.chunks(80) {
        let joined = chunk.join(",");
        let v = get(s, &format!("/Items?userId={}&Ids={}&Recursive=true&EnableImages=false&EnableUserData=false", s.user_id, joined))?;
        for item in v.get("Items").and_then(|x| x.as_array()).into_iter().flatten() {
            let id = item["Id"].as_str().unwrap_or_default();
            if id.is_empty() { continue; }
            out.push(ItemName {
                id: id.to_string(),
                name: item["Name"].as_str().unwrap_or_default().to_string(),
                kind: item["Type"].as_str().unwrap_or_default().to_string(),
            });
        }
    }
    Ok(out)
}

/// "More Like This" for a movie or series, as portrait cards on the detail page.
pub fn similar(s: &Session, id: &str) -> Result<Vec<Item>, String> {
    let v = get(s, &format!("/Items/{id}/Similar?userId={}&Limit=24&{FIELDS}", s.user_id))?;
    Ok(items(&v))
}

pub fn seasons(s: &Session, series: &str) -> Result<Vec<Season>, String> {
    let v = get(s, &format!("/Shows/{series}/Seasons?userId={}", s.user_id))?;
    Ok(v["Items"].as_array().cloned().unwrap_or_default().iter().map(|x| Season {
        id: x["Id"].as_str().unwrap_or_default().into(),
        name: x["Name"].as_str().unwrap_or_default().into(),
    }).collect())
}

pub fn episodes(s: &Session, series: &str, season: &str) -> Result<Vec<Episode>, String> {
    let v = get(s, &format!("/Shows/{series}/Episodes?userId={}&seasonId={season}&Fields=Overview,CanDelete", s.user_id))?;
    Ok(v["Items"].as_array().cloned().unwrap_or_default().iter().map(|x| {
        let id = x["Id"].as_str().unwrap_or_default().to_string();
        let ud = &x["UserData"];
        Episode {
            number: x["IndexNumber"].as_u64(),
            title: x["Name"].as_str().unwrap_or_default().into(),
            runtime: runtime(x),
            overview: x["Overview"].as_str().unwrap_or_default().into(),
            still: tag(x, &id, "Primary"),
            played: ud["Played"].as_bool().unwrap_or(false),
            progress: ud["PlayedPercentage"].as_f64().filter(|p| *p > 0.0).map(|p| p / 100.0),
            resume: ticks(&ud["PlaybackPositionTicks"]),
            season: x["ParentIndexNumber"].as_u64(),
            favorite: ud["IsFavorite"].as_bool().unwrap_or(false),
            can_delete: x["CanDelete"].as_bool().unwrap_or(false),
            still_hash: x["ImageTags"]["Primary"].as_str().and_then(|t| blur(x, "Primary", t)),
            id,
        }
    }).collect())
}

const FIELDS: &str = "Fields=PrimaryImageAspectRatio,CanDelete&EnableImageTypes=Primary,Backdrop,Logo&ImageTypeLimit=1";

pub fn home(s: &Session) -> Result<Vec<(String, Vec<Item>)>, String> {
    let u = &s.user_id;
    let watching = items(&get(s, &format!("/UserItems/Resume?userId={u}&Limit=24&MediaTypes=Video&{FIELDS}"))?);
    // `enableResumable=false` is what jellyfin-web's Home row sends: without it the server's
    // next-up episode for a show is the one in progress, so it shows in both rows.
    let mut next = items(&get(s, &format!(
        "/Shows/NextUp?userId={u}&Limit=24&enableResumable=false&enableRewatching=false&{FIELDS}"
    ))?);
    // A safety net for servers that ignore the flag: no item in both rows.
    next.retain(|n| !watching.iter().any(|w| w.id == n.id));
    Ok(vec![
        ("Continue Watching".into(), watching),
        ("Next Up".into(), next),
        ("Recently Added".into(), items(&get(s, &format!("/Items/Latest?userId={u}&Limit=24&{FIELDS}"))?)),
    ])
}

/// Every movie and series the user can see, lightly (names, years, poster tags and hashes):
/// the palette searches it locally while the server answers.
pub fn index(s: &Session) -> Result<Vec<Item>, String> {
    let v = get(s, &format!(
        "/Items?userId={}&IncludeItemTypes=Movie,Series&Recursive=true&SortBy=SortName&Fields=OriginalTitle,Status,EndDate&EnableImageTypes=Primary&ImageTypeLimit=1&EnableUserData=false",
        s.user_id
    ))?;
    Ok(items(&v))
}

/// Movies and series whose names match `term` (the ⌘K palette).
pub fn search(s: &Session, term: &str) -> Result<Vec<Item>, String> {
    let q: String = term.bytes().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
        _ => format!("%{b:02X}"),
    }).collect();
    let v = get(s, &format!(
        "/Items?userId={}&searchTerm={q}&IncludeItemTypes=Movie,Series&Recursive=true&Limit=24&Fields=PrimaryImageAspectRatio,Status,EndDate,OriginalTitle&EnableImageTypes=Primary,Backdrop,Logo&ImageTypeLimit=1",
        s.user_id
    ))?;
    Ok(items(&v))
}

/// Movies, series and episodes whose names match `term` (the native Search tab). Same query as
/// [`search`] plus episodes, which the desktop palette leaves out.
pub fn search_media(s: &Session, term: &str) -> Result<Vec<Item>, String> {
    let q: String = term.bytes().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
        _ => format!("%{b:02X}"),
    }).collect();
    let v = get(s, &format!(
        "/Items?userId={}&searchTerm={q}&IncludeItemTypes=Movie,Series,Episode&Recursive=true&Limit=40&Fields=PrimaryImageAspectRatio,Status,EndDate,OriginalTitle&EnableImageTypes=Primary,Backdrop,Logo&ImageTypeLimit=1",
        s.user_id
    ))?;
    Ok(items(&v))
}

pub fn libraries(s: &Session) -> Result<Vec<Library>, String> {
    let v = get(s, &format!("/UserViews?userId={}", s.user_id))?;
    Ok(v["Items"].as_array().cloned().unwrap_or_default().iter().filter_map(|l| {
        let kind = l["CollectionType"].as_str()?;
        (kind == "movies" || kind == "tvshows").then(|| Library {
            id: l["Id"].as_str().unwrap_or_default().into(),
            name: l["Name"].as_str().unwrap_or_default().into(),
            kind: kind.into(),
        })
    }).collect())
}

/// The server-side part of a library grid query: every filter Jellyfin's `/Items` endpoint
/// understands. Filters the server can't express (runtime, HDR, random order) are layered on
/// top in `filters` from the lightweight index.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LibraryQuery {
    pub genres: Vec<String>,
    pub years: Vec<u32>,
    pub official_ratings: Vec<String>,
    pub min_community_rating: Option<u8>,
    /// Jellyfin `Filters` tokens, comma-delimited: IsUnplayed, IsResumable, …
    pub filters: Vec<&'static str>,
    pub is_played: Option<bool>,
    pub is_favorite: Option<bool>,
    pub is_4k: Option<bool>,
    pub is_hd: Option<bool>,
    pub studios: Vec<String>,
    /// Jellyfin `SeriesStatus` values, comma-delimited: Continuing, Ended.
    pub series_status: Vec<&'static str>,
    pub sort_by: &'static str,
    pub sort_order: &'static str,
}

/// Percent-encodes a query value (unreserved RFC 3986 characters stay literal).
fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// One page of a library's movies or series matching `q`: (items, total matching). Counts the
/// full server-side match before paging, so `total` is the filtered total.
pub fn library_items(s: &Session, lib: &Library, q: &LibraryQuery, start: usize, limit: usize) -> Result<(Vec<Item>, usize), String> {
    let ty = if lib.kind == "movies" { "Movie" } else { "Series" };
    let sort_by = if q.sort_by.is_empty() { "SortName" } else { q.sort_by };
    let sort_order = if q.sort_order.is_empty() { "Ascending" } else { q.sort_order };
    let mut path = format!(
        "/Items?userId={}&ParentId={}&IncludeItemTypes={ty}&Recursive=true&SortBy={sort_by}&SortOrder={sort_order}&StartIndex={start}&Limit={limit}&{FIELDS}",
        enc(&s.user_id), enc(&lib.id)
    );
    let mut push = |key: &str, value: String| {
        if value.is_empty() { return; }
        path.push('&');
        path.push_str(key);
        path.push('=');
        path.push_str(&value);
    };
    // Jellyfin's binders: Genres/OfficialRatings/Studios are pipe-delimited; Years,
    // Filters and SeriesStatus are comma-delimited.
    push("Genres", if q.genres.is_empty() { String::new() } else { enc(&q.genres.join("|")) });
    push("Years", if q.years.is_empty() { String::new() } else { enc(&q.years.iter().map(|y| y.to_string()).collect::<Vec<_>>().join(",")) });
    push("OfficialRatings", if q.official_ratings.is_empty() { String::new() } else { enc(&q.official_ratings.join("|")) });
    push("MinCommunityRating", q.min_community_rating.map(|v| v.to_string()).unwrap_or_default());
    push("Filters", if q.filters.is_empty() { String::new() } else { enc(&q.filters.join(",")) });
    push("IsPlayed", q.is_played.map(|b| b.to_string()).unwrap_or_default());
    push("IsFavorite", q.is_favorite.map(|b| b.to_string()).unwrap_or_default());
    push("Is4K", q.is_4k.map(|b| b.to_string()).unwrap_or_default());
    push("IsHd", q.is_hd.map(|b| b.to_string()).unwrap_or_default());
    push("Studios", if q.studios.is_empty() { String::new() } else { enc(&q.studios.join("|")) });
    push("SeriesStatus", if q.series_status.is_empty() { String::new() } else { enc(&q.series_status.join(",")) });
    let v = get(s, &path)?;
    Ok((items(&v), v["TotalRecordCount"].as_u64().unwrap_or(0) as usize))
}

/// The values a library's filters can pick from (Jellyfin's legacy `/Items/Filters` facets).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LibraryFacets {
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub official_ratings: Vec<String>,
    #[serde(default)]
    pub years: Vec<u32>,
}

/// `/Items/Filters`: the genres, content ratings and production years present in a library.
pub fn library_facets(s: &Session, lib: &Library) -> Result<LibraryFacets, String> {
    let ty = if lib.kind == "movies" { "Movie" } else { "Series" };
    let v = get(s, &format!(
        "/Items/Filters?userId={}&ParentId={}&IncludeItemTypes={ty}&Recursive=true",
        enc(&s.user_id), enc(&lib.id)
    ))?;
    let strings = |key: &str| -> Vec<String> {
        let mut out: Vec<String> = v[key].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)).collect()).unwrap_or_default();
        out.sort_by_key(|s| s.to_lowercase());
        out.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        out
    };
    let mut years: Vec<u32> = v["Years"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64().map(|n| n as u32).or_else(|| x.as_str().and_then(|s| s.parse().ok()))).filter(|y| *y > 0).collect()).unwrap_or_default();
    years.sort_unstable();
    years.dedup();
    Ok(LibraryFacets { genres: strings("Genres"), official_ratings: strings("OfficialRatings"), years })
}

/// One library item's lightweight index record: everything the filters need that a plain
/// `/Items` page doesn't carry in the query params (runtime, resolution, HDR, studios).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct IndexRow {
    pub id: String,
    /// Runtime in whole seconds (RunTimeTicks / 10^7).
    #[serde(default)]
    pub runtime: u64,
    /// Largest video stream height in pixels (0 when unknown).
    #[serde(default)]
    pub height: u32,
    /// Any video stream is HDR (HDR10/HLG/Dolby Vision/…).
    #[serde(default)]
    pub hdr: bool,
    #[serde(default)]
    pub studios: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LibIndex {
    pub rows: std::collections::HashMap<String, IndexRow>,
}

fn is_hdr_type(kind: &str) -> bool {
    let k = kind.to_ascii_lowercase();
    k.contains("hdr") || k.contains("dovi") || k == "hlg"
}

/// The whole library's lightweight index, fetched once and cached: ids + runtime + video
/// resolution/HDR + studios, with no images or user data.
pub fn library_index(s: &Session, lib: &Library) -> Result<LibIndex, String> {
    let ty = if lib.kind == "movies" { "Movie" } else { "Series" };
    let v = get(s, &format!(
        "/Items?userId={}&ParentId={}&IncludeItemTypes={ty}&Recursive=true&SortBy=SortName&SortOrder=Ascending&Fields=RunTimeTicks,Studios,MediaStreams&EnableImages=false&EnableUserData=false",
        enc(&s.user_id), enc(&lib.id)
    ))?;
    let list = v.get("Items").unwrap_or(&v).as_array().cloned().unwrap_or_default();
    let mut rows = std::collections::HashMap::with_capacity(list.len());
    for x in &list {
        let id = x["Id"].as_str().unwrap_or_default().to_string();
        if id.is_empty() { continue; }
        let runtime = x["RunTimeTicks"].as_u64().unwrap_or(0) / 10_000_000;
        let mut height = x["Height"].as_u64().unwrap_or(0) as u32;
        let mut hdr = false;
        let streams = x["MediaStreams"].as_array()
            .or_else(|| x["MediaSources"][0]["MediaStreams"].as_array());
        if let Some(streams) = streams {
            for st in streams {
                if st["Type"].as_str() == Some("Video") {
                    height = height.max(st["Height"].as_u64().unwrap_or(0) as u32);
                    let range = st["VideoRange"].as_str().unwrap_or("");
                    let range_type = st["VideoRangeType"].as_str().unwrap_or("");
                    if range.eq_ignore_ascii_case("HDR") || is_hdr_type(range_type) { hdr = true; }
                }
            }
        }
        let studios: Vec<String> = x["Studios"].as_array().map(|a| {
            let mut out: Vec<String> = a.iter().filter_map(|st| st["Name"].as_str().filter(|n| !n.is_empty()).map(String::from)).collect();
            out.sort_by_key(|s| s.to_lowercase());
            out.dedup();
            out
        }).unwrap_or_default();
        rows.insert(id.clone(), IndexRow { id, runtime, height, hdr, studios });
    }
    Ok(LibIndex { rows })
}

/// One page of a library's movies or series in the default order (Title ascending).
#[allow(dead_code)]
pub fn library_page(s: &Session, lib: &Library, start: usize, limit: usize) -> Result<(Vec<Item>, usize), String> {
    let q = LibraryQuery { sort_by: "SortName", sort_order: "Ascending", ..Default::default() };
    library_items(s, lib, &q, start, if limit == 0 { page() } else { limit })
}

/// JPEG/WebP quality requested for Jellyfin images. 80 is visually clean at the on-screen
/// sizes the app asks for and meaningfully smaller than Jellyfin's default 90.
// ── Collections (BoxSets) and Playlists ──────────────────────────────────────────────

/// One cover tile for a collection/playlist mosaic.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Cover {
    #[serde(default)]
    pub image: Option<(String, String)>,
    #[serde(default)]
    pub hash: Option<String>,
}

/// A collection (Jellyfin BoxSet) or playlist card in the browse grids.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct MediaSummary {
    pub id: String,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub overview: String,
    #[serde(default)]
    pub child_count: usize,
    #[serde(default)]
    pub poster: Option<(String, String)>,
    #[serde(default)]
    pub backdrop: Option<(String, String)>,
    #[serde(default)]
    pub poster_hash: Option<String>,
    #[serde(default)]
    pub backdrop_hash: Option<String>,
    /// The first four items' covers, for the mosaic card art.
    #[serde(default)]
    pub covers: Vec<Cover>,
    /// Every contained media item id (in order; duplicates kept for playlists).
    #[serde(default)]
    pub item_ids: Vec<String>,
    /// Total runtime of the contained items, in seconds.
    #[serde(default)]
    pub runtime_secs: f64,
    /// Counts by broad type, for "4 films" / "3 series" / "6 titles" subtitles.
    #[serde(default)]
    pub film_count: usize,
    #[serde(default)]
    pub series_count: usize,
    /// The first few contained item names, for the detail-page collection card.
    #[serde(default)]
    pub names: Vec<String>,
}

fn fill_covers(summary: &mut MediaSummary, items: &[Item]) {
    summary.child_count = items.len();
    summary.item_ids = items.iter().map(|i| i.id.clone()).collect();
    summary.runtime_secs = items.iter().map(|i| i.runtime_secs).sum();
    summary.film_count = items.iter().filter(|i| i.kind == "Movie").count();
    summary.series_count = items.iter().filter(|i| i.kind == "Series").count();
    summary.covers = items.iter().take(4).map(|i| Cover { image: i.image.clone(), hash: i.image_hash.clone() }).collect();
    summary.names = items.iter().take(4).map(|i| i.title.clone()).collect();
}

fn summary(v: &Value) -> MediaSummary {
    let id = v["Id"].as_str().unwrap_or_default().to_string();
    let poster = v["ImageTags"]["Primary"].as_str().map(|t| (id.clone(), t.to_string()));
    let backdrop = v["BackdropImageTags"][0].as_str().map(|t| (id.clone(), t.to_string()));
    MediaSummary {
        id,
        name: v["Name"].as_str().unwrap_or_default().to_string(),
        kind: v["Type"].as_str().unwrap_or_default().to_string(),
        overview: v["Overview"].as_str().unwrap_or_default().to_string(),
        child_count: v["ChildCount"].as_u64().unwrap_or(0) as usize,
        poster_hash: poster.as_ref().and_then(|(_, t)| blur(v, "Primary", t)),
        backdrop_hash: backdrop.as_ref().and_then(|(_, t)| blur(v, "Backdrop", t)),
        poster,
        backdrop,
        ..Default::default()
    }
}

fn summaries(v: &Value) -> Vec<MediaSummary> {
    let list = v.get("Items").unwrap_or(v).as_array().cloned().unwrap_or_default();
    list.iter().map(summary).collect()
}

/// Every collection (BoxSet) visible to the signed-in user, with its first covers.
pub fn collections(s: &Session) -> Result<Vec<MediaSummary>, String> {
    let v = get(s, &format!("/Collections?userId={}&Fields=PrimaryImageAspectRatio,Overview,ChildCount", enc(&s.user_id)))?;
    let mut list = summaries(&v);
    for m in &mut list {
        if let Ok(items) = collection_items(s, &m.id) { fill_covers(m, &items); }
    }
    Ok(list)
}

/// The items inside a collection, in the collection's displayed order.
pub fn collection_items(s: &Session, id: &str) -> Result<Vec<Item>, String> {
    let v = get(s, &format!("/Items?userId={}&ParentId={}&Recursive=true&SortBy=SortName&{FIELDS}", enc(&s.user_id), enc(id)))?;
    Ok(items(&v))
}

/// One entry in a playlist: the media item plus the playlist entry id used to move/remove it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct PlaylistEntry {
    pub entry_id: String,
    pub item: Item,
}

/// Every playlist visible to the signed-in user, with its first covers.
pub fn playlists(s: &Session) -> Result<Vec<MediaSummary>, String> {
    let v = get(s, &format!("/Playlists?userId={}&Fields=PrimaryImageAspectRatio,Overview", enc(&s.user_id)))?;
    let mut list = summaries(&v);
    for m in &mut list {
        if let Ok(entries) = playlist_items(s, &m.id) {
            let items: Vec<Item> = entries.into_iter().map(|e| e.item).collect();
            fill_covers(m, &items);
        }
    }
    Ok(list)
}

/// A playlist's entries, in playlist order (mixed audio/video allowed).
pub fn playlist_items(s: &Session, id: &str) -> Result<Vec<PlaylistEntry>, String> {
    let v = get(s, &format!(
        "/Playlists/{}/Items?userId={}&Fields=PrimaryImageAspectRatio,CanDelete,Overview&EnableImageTypes=Primary,Backdrop,Logo&ImageTypeLimit=1",
        enc(id), enc(&s.user_id)
    ))?;
    let list = v.get("Items").unwrap_or(&v).as_array().cloned().unwrap_or_default();
    let mut out = Vec::with_capacity(list.len());
    for x in &list {
        let item = item(x);
        let entry_id = x["PlaylistItemId"].as_str().filter(|x| !x.is_empty()).unwrap_or(&item.id).to_string();
        out.push(PlaylistEntry { entry_id, item });
    }
    Ok(out)
}

fn response(s: &Session, method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    let req = crate::http::request(method, &format!("{}{path}", s.server))
        .set("Authorization", &auth(&s.device_id, s.token.as_deref()));
    let resp = match body { Some(b) => req.send_json(b), None => req.call() }.map_err(describe)?;
    Ok(rune_json_or_null(resp))
}

fn rune_json_or_null(resp: crate::http::Response) -> Value {
    resp.into_json::<Value>().unwrap_or(Value::Null)
}

fn created_id(v: &Value) -> Option<String> {
    v.get("Id").and_then(|x| x.as_str())
        .or_else(|| v.get("ItemId").and_then(|x| x.as_str()))
        .or_else(|| v.as_str())
        .filter(|x| !x.is_empty())
        .map(String::from)
}

/// Creates an empty collection and returns its id.
pub fn create_collection(s: &Session, name: &str) -> Result<String, String> {
    let v = response(s, "POST", &format!("/Collections?name={}", enc(name)), None)?;
    if let Some(id) = created_id(&v) { return Ok(id); }
    let found = collections(s)?.into_iter().rev().find(|c| c.name == name).map(|c| c.id);
    found.ok_or_else(|| "The server created the collection but didn't say which one it is.".into())
}

/// Renames a collection. Jellyfin 10.11 has no collection-update route; a BoxSet is renamed
/// through the generic item metadata endpoint, which expects the item's full BaseItemDto, so
/// fetch it, change Name, and post it back (preserving the rest of the item's metadata).
pub fn rename_collection(s: &Session, id: &str, name: &str) -> Result<(), String> {
    let mut item = get(s, &format!("/Items/{}?userId={}", enc(id), enc(&s.user_id)))?;
    if let Some(obj) = item.as_object_mut() {
        obj.insert("Name".into(), Value::String(name.to_string()));
    }
    send(s, "POST", &format!("/Items/{}", enc(id)), Some(item))
}

/// Deletes a collection (its titles stay in the library). Collections have no dedicated delete
/// route in Jellyfin 10.11; deleting the BoxSet item removes it.
pub fn delete_collection(s: &Session, id: &str) -> Result<(), String> {
    send(s, "DELETE", &format!("/Items/{}", enc(id)), None)
}

/// Adds items to a collection.
pub fn add_to_collection(s: &Session, id: &str, ids: &[String]) -> Result<(), String> {
    let ids = ids.iter().map(|x| enc(x)).collect::<Vec<_>>().join(",");
    send(s, "POST", &format!("/Collections/{}/Items?ids={ids}", enc(id)), None)
}

/// Removes items from a collection (not from the library).
pub fn remove_from_collection(s: &Session, id: &str, ids: &[String]) -> Result<(), String> {
    let ids = ids.iter().map(|x| enc(x)).collect::<Vec<_>>().join(",");
    send(s, "DELETE", &format!("/Collections/{}/Items?ids={ids}", enc(id)), None)
}

/// Creates a playlist (optionally seeded with items) and returns its id. `media_type` is
/// Jellyfin's "Video" or "Audio" (or empty to let the server decide).
pub fn create_playlist(s: &Session, name: &str, ids: &[String], media_type: &str) -> Result<String, String> {
    let mut body = json!({ "Name": name, "Ids": ids, "UserId": s.user_id });
    if !media_type.is_empty() { body["MediaType"] = json!(media_type); }
    let v = response(s, "POST", "/Playlists", Some(body))?;
    if let Some(id) = created_id(&v) { return Ok(id); }
    let found = playlists(s)?.into_iter().rev().find(|c| c.name == name).map(|c| c.id);
    found.ok_or_else(|| "The server created the playlist but didn't say which one it is.".into())
}

/// Renames a playlist.
pub fn rename_playlist(s: &Session, id: &str, name: &str) -> Result<(), String> {
    send(s, "POST", &format!("/Playlists/{}", enc(id)), Some(json!({ "Name": name })))
}

/// Deletes a playlist.
pub fn delete_playlist(s: &Session, id: &str) -> Result<(), String> {
    send(s, "DELETE", &format!("/Playlists/{}", enc(id)), None)
}

/// Appends items to a playlist.
pub fn add_to_playlist(s: &Session, id: &str, ids: &[String]) -> Result<(), String> {
    let ids = ids.iter().map(|x| enc(x)).collect::<Vec<_>>().join(",");
    send(s, "POST", &format!("/Playlists/{}/Items?ids={ids}", enc(id)), None)
}

/// Removes playlist entries (by entry id, not media id).
pub fn remove_from_playlist(s: &Session, id: &str, entry_ids: &[String]) -> Result<(), String> {
    let ids = entry_ids.iter().map(|x| enc(x)).collect::<Vec<_>>().join(",");
    send(s, "DELETE", &format!("/Playlists/{}/Items?entryIds={ids}", enc(id)), None)
}

/// Moves a playlist entry to a new zero-based position.
pub fn move_playlist_item(s: &Session, id: &str, entry_id: &str, new_index: usize) -> Result<(), String> {
    send(s, "POST", &format!("/Playlists/{}/Items/{}/Move/{}", enc(id), enc(entry_id), new_index), None)
}

pub const QUALITY_POSTER: u32 = 80;
pub const QUALITY_BACKDROP: u32 = 80;
pub const QUALITY_STILL: u32 = 80;
pub const QUALITY_AVATAR: u32 = 80;
pub const QUALITY_LOGO: u32 = 85;
/// A quick, cheap stand-in decoded while the full backdrop is on its way.
pub const QUALITY_LOW: u32 = 60;

/// `kind` is Primary, Backdrop or Logo; `width`/`height` are the box in pixels. `fillWidth` +
/// `fillHeight` let Jellyfin scale and crop server-side to the exact pixels the view draws, and
/// `tag` keeps the URL stable for the browser/disk cache until the image changes.
pub fn image_url(s: &Session, kind: &str, (id, tag): &(String, String), width: u32, height: u32, quality: u32) -> String {
    let size = if height > 0 {
        format!("fillWidth={width}&fillHeight={height}")
    } else {
        format!("fillWidth={width}")
    };
    format!("{}/Items/{id}/Images/{kind}?{size}&quality={quality}&tag={tag}", s.server)
}

/// A studio/genre image at `/{Collection}/{name}/Images/{kind}` (brand art lives on the named
/// hub item rather than under `/Items`).
pub fn hub_image_url(s: &Session, hub: HubKind, kind: &str, (name, tag): &(String, String), width: u32, height: u32, quality: u32) -> String {
    let size = if height > 0 { format!("fillWidth={width}&fillHeight={height}") } else { format!("fillWidth={width}") };
    format!("{}/{}/{}/Images/{kind}?{size}&quality={quality}&tag={tag}", s.server, hub.collection(), enc(name))
}

pub fn ticks(v: &Value) -> f64 { v.as_f64().unwrap_or(0.0) / 10_000_000.0 }

/// A media source's streams, enough to map mpv's selected tracks back to Jellyfin's indices, for
/// the browser player to build its audio and subtitle menus, and to describe what the server is
/// converting.
#[derive(Clone, Debug, Serialize)]
pub struct MediaStream {
    pub index: i64,
    /// "Video", "Audio" or "Subtitle", as Jellyfin spells it.
    pub kind: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub channels: Option<u32>,
    pub profile: Option<String>,
    pub video_range: Option<String>,
    /// Dolby Vision profile/level (`DvProfile`, `DvLevel`).
    pub dv_profile: Option<u32>,
    pub dv_level: Option<u32>,
    /// `Hdr10PlusPresentFlag` from Jellyfin's stream metadata.
    pub hdr10_plus: bool,
    /// `ColorTransfer`, e.g. "smpte2084" (PQ) or "arib-std-b67" (HLG).
    pub color_transfer: Option<String>,
    /// A text subtitle (mpv's own tracks, and the ones the server can burn in).
    pub text: bool,
    /// A sidecar subtitle file beside the media (`IsExternal`), as opposed to one embedded in it.
    pub is_external: bool,
    /// A forced subtitle stream (`IsForced`).
    pub forced: bool,
    /// An SDH / hearing-impaired subtitle stream (`IsHearingImpaired`, or a title saying so).
    pub hearing_impaired: bool,
    /// How the server delivers a subtitle for this playback ("Hls", "Embed", "Encode",
    /// "External"), when it says. (iOS picks AVFoundation's options from these.)
    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    pub delivery: Option<String>,
    /// Where an `External` subtitle is served, with the API token attached (mpv's `sub-add`).
    #[cfg_attr(any(target_os = "ios", target_arch = "wasm32"), allow(dead_code))]
    pub delivery_url: Option<String>,
    /// The sidecar file's basename (`Path`), only for safe disambiguation in menus.
    pub file_name: Option<String>,
}

/// How the server is delivering a stream: direct play (the original file), direct stream (the
/// container is repackaged around the same video and audio), or a full transcode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub enum PlayMethod {
    #[default]
    DirectPlay,
    DirectStream,
    Transcode,
}

/// What the server told us about a converted stream when it answered `PlaybackInfo`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct TranscodeInfo {
    /// Jellyfin's `TranscodeReasons`, by name (from the source, the URL or the live session).
    pub reasons: Vec<String>,
    /// The source container, as the server named it (e.g. "mkv").
    pub source_container: String,
    /// The output container the server repackages/transcodes into, when it says.
    pub output_container: Option<String>,
    /// The output the server's transcoding URL asks for.
    pub output_video_codec: Option<String>,
    pub output_audio_codec: Option<String>,
    pub output_width: Option<u32>,
    pub output_height: Option<u32>,
    pub output_audio_channels: Option<u32>,
    /// Whether the video/audio are copied rather than re-encoded, when we could tell.
    pub video_direct: Option<bool>,
    pub audio_direct: Option<bool>,
}

/// The live `TranscodingInfo` from `/Sessions` while a transcode is playing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveTranscode {
    pub video_direct: Option<bool>,
    pub audio_direct: Option<bool>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<u32>,
    pub bitrate: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub reasons: Vec<String>,
    pub hardware_acceleration: Option<String>,
}

/// How to ask for an item's stream: the quality cap, where to start and the tracks known to be
/// selected (Jellyfin stream indices).
#[derive(Clone, Debug, Default)]
pub struct StreamOpts {
    /// Max bits/s (0 for Auto: no cap).
    pub max_bitrate: u64,
    /// An output height cap, for the capped qualities.
    pub max_height: Option<u32>,
    /// Seconds to start at (the resume point).
    pub start: f64,
    pub audio_index: Option<i64>,
    pub subtitle_index: Option<i64>,
    /// The source to keep: a quality change shouldn't switch to a sibling version.
    pub source_id: Option<String>,
}

/// What playing an item needs: the URL to hand mpv and the ids reports name.
#[derive(Clone, Debug, Serialize)]
pub struct Playback {
    pub item_id: String,
    pub url: String,
    pub media_source_id: String,
    pub play_session_id: String,
    /// The server is transcoding to HLS rather than sending the original file.
    pub transcode: bool,
    /// Direct play, direct stream (remux) or transcode.
    pub play_method: PlayMethod,
    /// Details of the conversion, for the player's transcode badge and info popover.
    pub transcode_info: TranscodeInfo,
    pub streams: Vec<MediaStream>,
    /// The audio and subtitle streams the server picked from the user's preferences (Jellyfin
    /// indices into `streams`). mpv applies the user's preferences itself; iOS selects these.
    #[cfg_attr(not(any(target_os = "ios", target_os = "tvos")), allow(dead_code))]
    pub default_audio: Option<i64>,
    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    pub default_subtitle: Option<i64>,
}

/// Jellyfin's "no limit": high enough that Auto never caps a stream.
const NO_BITRATE_LIMIT: u64 = 1_000_000_000;

/// What mpv plays itself, so the original file goes straight through (`DirectPlay`). A superset
/// of the common cases: an unlisted codec here would make Auto transcode a file mpv plays fine.
#[allow(dead_code)]
const DIRECT_CONTAINERS: &str = "mkv,mp4,m4v,mov,ts,m2ts,webm,avi,flv,wmv,mpg,mpeg,ogv,3gp";
#[allow(dead_code)]
const DIRECT_VIDEO: &str = "h264,hevc,av1,vp8,vp9,mpeg1video,mpeg2video,mpeg4,vc1,wmv2,wmv3,h263";
#[allow(dead_code)]
const DIRECT_AUDIO: &str = "aac,ac3,eac3,dts,truehd,mlp,flac,alac,mp1,mp2,mp3,opus,vorbis,pcm,pcm_s16le,pcm_s24le,pcm_s32le,pcm_f32le";

/// The device profile for iOS's AVPlayer, which plays far less than mpv: MP4/MOV with
/// H.264/HEVC and AAC/AC-3/E-AC-3/ALAC/FLAC/MP3 go straight through, and everything else (MKV,
/// AVI, DTS, TrueHD, VC-1…) becomes HLS in fragmented MP4. The server copies whichever streams
/// already fit (a remux, `AllowVideoStreamCopy`) and encodes the rest; H.264 is listed first so a
/// re-encode lands in H.264, which every server can encode. Text subtitles come as WebVTT
/// renditions in the HLS playlist (AVKit's subtitle menu); bitmap ones are burned in.
fn apple_mobile_device_profile(o: &StreamOpts) -> Value {
    let cap = if o.max_bitrate == 0 { NO_BITRATE_LIMIT } else { o.max_bitrate };
    let mut codecs = vec![
        // AVFoundation decodes 8-bit H.264 only (no Hi10P).
        json!({
            "Type": "Video",
            "Codec": "h264",
            "Conditions": [
                { "Condition": "LessThanEqual", "Property": "VideoBitDepth", "Value": "8", "IsRequired": false },
                { "Condition": "LessThanEqual", "Property": "VideoLevel", "Value": "52", "IsRequired": false }
            ]
        }),
        // HEVC in MP4 must be tagged `hvc1` (or Dolby Vision's `dvh1`) for AVFoundation; a
        // `hev1` file is remuxed by the server rather than played as is.
        json!({
            "Type": "Video",
            "Codec": "hevc",
            "Conditions": [
                { "Condition": "EqualsAny", "Property": "VideoCodecTag", "Value": "hvc1|dvh1", "IsRequired": false },
                { "Condition": "LessThanEqual", "Property": "VideoBitDepth", "Value": "10", "IsRequired": false }
            ]
        }),
    ];
    if let Some(height) = o.max_height {
        let width = (height * 16 / 9 + 1) & !1;
        for c in &mut codecs {
            if let Some(list) = c["Conditions"].as_array_mut() {
                list.push(json!({ "Condition": "LessThanEqual", "Property": "Width", "Value": width.to_string(), "IsRequired": false }));
                list.push(json!({ "Condition": "LessThanEqual", "Property": "Height", "Value": height.to_string(), "IsRequired": false }));
            }
        }
    }
    json!({
        "Name": crate::config::app_name(),
        "MaxStreamingBitrate": cap,
        "MaxStaticBitrate": cap,
        "MusicStreamingTranscodingBitrate": 384_000,
        "MaxStaticMusicBitrate": cap,
        "DirectPlayProfiles": [{
            "Container": "mp4,m4v,mov",
            "Type": "Video",
            "VideoCodec": "h264,hevc",
            "AudioCodec": "aac,ac3,eac3,alac,flac,mp3"
        }],
        "TranscodingProfiles": [{
            "Container": "mp4",
            "Type": "Video",
            "VideoCodec": "h264,hevc",
            "AudioCodec": "aac,ac3,eac3",
            "Protocol": "hls",
            "Context": "Streaming",
            "MaxAudioChannels": "6",
            "MinSegments": 2,
            "BreakOnNonKeyFrames": true
        }],
        "ContainerProfiles": [],
        "CodecProfiles": codecs,
        "SubtitleProfiles": [
            { "Format": "vtt", "Method": "Hls" },
            { "Format": "mov_text", "Method": "Embed" }
        ]
    })
}

/// The device profile a native Jellyfin client would send: mpv direct plays nearly everything,
/// and the server transcodes to HLS (h264/aac stereo) only when a quality cap needs it.
#[allow(dead_code)]
fn desktop_device_profile(o: &StreamOpts) -> Value {
    let cap = if o.max_bitrate == 0 { NO_BITRATE_LIMIT } else { o.max_bitrate };
    // mpv renders every subtitle format itself, embedded or sidecar, so the server never needs
    // to burn one into the video. Text tracks (and PGS, which Jellyfin 10.9+ can extract as
    // .sup) also come as External files so they survive an HLS transcode for another reason.
    let text = ["srt", "subrip", "ass", "ssa", "vtt", "webvtt", "mov_text", "ttml", "dfxp", "sub", "microdvd", "smi", "sami"];
    let embed = [text.as_slice(), &["pgssub", "dvdsub", "dvbsub"]].concat();
    let external = [text.as_slice(), &["pgssub"]].concat();
    let mut subtitles: Vec<Value> = embed.iter().map(|f| json!({ "Format": f, "Method": "Embed" })).collect();
    subtitles.extend(external.iter().map(|f| json!({ "Format": f, "Method": "External" })));
    let mut profile = json!({
        "Name": crate::config::app_name(),
        "MaxStreamingBitrate": cap,
        "MaxStaticBitrate": cap,
        "MusicStreamingTranscodingBitrate": 320_000,
        "MaxStaticMusicBitrate": cap,
        "DirectPlayProfiles": [{
            "Container": DIRECT_CONTAINERS,
            "VideoCodec": DIRECT_VIDEO,
            "AudioCodec": DIRECT_AUDIO,
            "Type": "Video"
        }],
        "TranscodingProfiles": [{
            "Container": "ts",
            "Type": "Video",
            "VideoCodec": "h264",
            "AudioCodec": "aac",
            "Protocol": "hls",
            "Context": "Streaming",
            "MaxAudioChannels": "2",
            "MinSegments": 1,
            "BreakOnNonKeyFrames": true
        }],
        "SubtitleProfiles": subtitles
    });
    // A resolution cap rides on the h264 codec profile; the server scales the transcode output
    // to fit it (`IsRequired` false, so it never blocks a direct play on its own).
    if let Some(height) = o.max_height {
        let width = (height * 16 / 9 + 1) & !1;
        profile["CodecProfiles"] = json!([{
            "Type": "Video",
            "Codec": "h264",
            "Container": "ts",
            "Conditions": [
                { "Condition": "LessThanEqual", "Property": "Width", "Value": width.to_string(), "IsRequired": false },
                { "Condition": "LessThanEqual", "Property": "Height", "Value": height.to_string(), "IsRequired": false }
            ]
        }]);
    }
    profile
}

/// What the browser's media stack can decode and play, asked of it before PlaybackInfo is sent.
/// `hls` is true when the browser plays `.m3u8` natively (Safari) or has MediaSource for hls.js
/// (Chrome, Firefox, Edge).
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
#[derive(Clone, Copy, Debug)]
pub struct BrowserCaps {
    /// HEVC/H.265 in MP4 (Safari on recent hardware), so the server needn't transcode it.
    pub hevc: bool,
    /// AV1 in MP4 or WebM.
    pub av1: bool,
    /// VP8/VP9 in WebM.
    pub webm: bool,
    /// Some HLS path exists: native, or MediaSource for hls.js.
    pub hls: bool,
    /// The page itself is served over HTTPS (so http:// media is blocked as mixed content).
    pub page_https: bool,
}

/// The device profile a browser can honour: MP4 with H.264/AAC direct plays nearly everywhere,
/// WebM and (when probed as supported) AV1/HEVC are added, and anything else is transcoded to HLS
/// (H.264/AAC stereo, in MPEG-TS) for hls.js or Safari's native HLS player. Subtitle profiles
/// ask the server to burn text subtitles into that transcode, since a captured video frame has
/// no browser-drawn captions in it.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn browser_device_profile(o: &StreamOpts, caps: BrowserCaps) -> Value {
    let cap = if o.max_bitrate == 0 { NO_BITRATE_LIMIT } else { o.max_bitrate };
    let mut direct = vec![
        json!({ "Container": "mp4,m4v,mov", "VideoCodec": "h264", "AudioCodec": "aac,mp3", "Type": "Video" }),
    ];
    if caps.webm {
        direct.push(json!({ "Container": "webm", "VideoCodec": "vp8,vp9", "AudioCodec": "vorbis,opus", "Type": "Video" }));
    }
    if caps.av1 {
        direct.push(json!({ "Container": "mp4,webm", "VideoCodec": "av1", "AudioCodec": "aac,opus,vorbis,flac", "Type": "Video" }));
    }
    if caps.hevc {
        direct.push(json!({ "Container": "mp4,m4v,mov", "VideoCodec": "hevc", "AudioCodec": "aac,mp3,ac3,eac3", "Type": "Video" }));
    }
    let mut profile = json!({
        "Name": crate::config::app_name(),
        "MaxStreamingBitrate": cap,
        "MaxStaticBitrate": cap,
        "MusicStreamingTranscodingBitrate": 320_000,
        "MaxStaticMusicBitrate": cap,
        "DirectPlayProfiles": direct,
        "TranscodingProfiles": [{
            "Container": "ts",
            "Type": "Video",
            "VideoCodec": "h264",
            "AudioCodec": "aac",
            "Protocol": "hls",
            "Context": "Streaming",
            "MaxAudioChannels": "2",
            "MinSegments": 1,
            "BreakOnNonKeyFrames": true
        }],
        "SubtitleProfiles": [
            { "Format": "vtt", "Method": "Encode" },
            { "Format": "webvtt", "Method": "Encode" },
            { "Format": "srt", "Method": "Encode" },
            { "Format": "subrip", "Method": "Encode" },
            { "Format": "ass", "Method": "Encode" },
            { "Format": "ssa", "Method": "Encode" },
            { "Format": "pgssub", "Method": "Encode" },
            { "Format": "dvdsub", "Method": "Encode" },
            { "Format": "dvbsub", "Method": "Encode" }
        ]
    });
    if let Some(height) = o.max_height {
        let width = (height * 16 / 9 + 1) & !1;
        profile["CodecProfiles"] = json!([{
            "Type": "Video",
            "Codec": "h264",
            "Container": "ts",
            "Conditions": [
                { "Condition": "LessThanEqual", "Property": "Width", "Value": width.to_string(), "IsRequired": false },
                { "Condition": "LessThanEqual", "Property": "Height", "Value": height.to_string(), "IsRequired": false }
            ]
        }]);
    }
    profile
}

/// The device profile for Apple TV's AVPlayer: the AVFoundation baseline (MP4/MOV with
/// H.264/HEVC, AAC/AC-3/E-AC-3/ALAC/FLAC/MP3) plus 4K, 10-bit HEVC/Dolby Vision and up to 7.1
/// E-AC-3/Atmos. Everything else (MKV, DTS, TrueHD, VC-1, VP9, AV1, PGS) is remuxed/transcoded
/// to HLS fragmented MP4, with WebVTT subtitle renditions and bitmap subtitle burn-in.
fn apple_tv_device_profile(o: &StreamOpts) -> Value {
    let cap = if o.max_bitrate == 0 { NO_BITRATE_LIMIT } else { o.max_bitrate };
    let mut codecs = vec![
        json!({
            "Type": "Video",
            "Codec": "h264",
            "Conditions": [
                { "Condition": "LessThanEqual", "Property": "VideoBitDepth", "Value": "8", "IsRequired": false },
                { "Condition": "LessThanEqual", "Property": "VideoLevel", "Value": "52", "IsRequired": false }
            ]
        }),
        json!({
            "Type": "Video",
            "Codec": "hevc",
            "Conditions": [
                { "Condition": "EqualsAny", "Property": "VideoCodecTag", "Value": "hvc1|dvh1", "IsRequired": false },
                { "Condition": "LessThanEqual", "Property": "VideoBitDepth", "Value": "10", "IsRequired": false },
                { "Condition": "LessThanEqual", "Property": "Width", "Value": "3840", "IsRequired": false },
                { "Condition": "LessThanEqual", "Property": "Height", "Value": "2160", "IsRequired": false }
            ]
        }),
    ];
    if let Some(height) = o.max_height {
        let width = (height * 16 / 9 + 1) & !1;
        for c in &mut codecs {
            if let Some(list) = c["Conditions"].as_array_mut() {
                list.push(json!({ "Condition": "LessThanEqual", "Property": "Width", "Value": width.to_string(), "IsRequired": false }));
                list.push(json!({ "Condition": "LessThanEqual", "Property": "Height", "Value": height.to_string(), "IsRequired": false }));
            }
        }
    }
    json!({
        "Name": crate::config::app_name(),
        "MaxStreamingBitrate": cap,
        "MaxStaticBitrate": cap,
        "MusicStreamingTranscodingBitrate": 384_000,
        "MaxStaticMusicBitrate": cap,
        "DirectPlayProfiles": [{
            "Container": "mp4,m4v,mov",
            "Type": "Video",
            "VideoCodec": "h264,hevc",
            "AudioCodec": "aac,ac3,eac3,alac,flac,mp3"
        }],
        "TranscodingProfiles": [{
            "Container": "mp4",
            "Type": "Video",
            "VideoCodec": "h264,hevc",
            "AudioCodec": "aac,ac3,eac3",
            "Protocol": "hls",
            "Context": "Streaming",
            "MaxAudioChannels": "8",
            "MinSegments": 2,
            "BreakOnNonKeyFrames": true
        }],
        "ContainerProfiles": [],
        "CodecProfiles": codecs,
        "SubtitleProfiles": [
            { "Format": "vtt", "Method": "Hls" },
            { "Format": "mov_text", "Method": "Embed" }
        ]
    })
}

/// Which client's capabilities a `PlaybackInfo` request advertises. Desktop (mpv) is the
/// default for the Rune desktop app; `Browser` is for web play; `AppleMobile` keeps the existing
/// iOS AVFoundation profile bit-for-bit; `AppleTv` extends it for 4K/HDR/Dolby Vision/Atmos.
#[derive(Clone, Copy, Debug)]
pub enum DeviceProfile {
    Desktop,
    Browser(BrowserCaps),
    AppleMobile,
    AppleTv,
}

/// The profile used by [`playback`] for the current build target, matching the existing
/// desktop/web/iOS editions.
pub fn default_device_profile() -> DeviceProfile {
    #[cfg(target_os = "ios")]
    { DeviceProfile::AppleMobile }
    #[cfg(target_os = "tvos")]
    { DeviceProfile::AppleTv }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    { DeviceProfile::Desktop }
}

/// `PlaybackInfo` picks the media source and the play method. A direct play keeps today's
/// `static=true` URL (mpv plays the original file); otherwise mpv gets the server's HLS stream.
pub fn playback(s: &Session, item: &str, o: &StreamOpts) -> Result<Playback, String> {
    playback_with_profile(s, item, o, default_device_profile())
}

/// [`playback`] with an explicit device profile, for native clients (Swift/FFI) and tests.
pub fn playback_with_profile(s: &Session, item: &str, o: &StreamOpts, profile: DeviceProfile) -> Result<Playback, String> {
    let json = match profile {
        DeviceProfile::Desktop => desktop_device_profile(o),
        DeviceProfile::Browser(caps) => browser_device_profile(o, caps),
        DeviceProfile::AppleMobile => apple_mobile_device_profile(o),
        DeviceProfile::AppleTv => apple_tv_device_profile(o),
    };
    playback_info(s, item, o, json)
}

/// [`playback`] with the browser-aware profile: a direct play when the browser's codecs cover the
/// file, otherwise the server's HLS (which Safari plays natively and Chrome/Firefox through
/// hls.js). The server is told to burn text subtitles into a transcode.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub fn playback_browser(s: &Session, item: &str, o: &StreamOpts, caps: BrowserCaps) -> Result<Playback, String> {
    playback_info(s, item, o, browser_device_profile(o, caps))
}

fn playback_info(s: &Session, item: &str, o: &StreamOpts, profile: Value) -> Result<Playback, String> {
    let mut body = json!({
        "UserId": s.user_id,
        "MaxStreamingBitrate": if o.max_bitrate == 0 { NO_BITRATE_LIMIT } else { o.max_bitrate },
        "DeviceProfile": profile,
        "EnableDirectPlay": true,
        "EnableDirectStream": true,
        "EnableTranscoding": true,
        "AllowVideoStreamCopy": true,
        "AllowAudioStreamCopy": true,
        "AutoOpenLiveStream": true,
    });
    if o.start > 0.5 { body["StartTimeTicks"] = json!((o.start * 10_000_000.0).round() as i64); }
    if let Some(i) = o.audio_index { body["AudioStreamIndex"] = json!(i); }
    if let Some(i) = o.subtitle_index { body["SubtitleStreamIndex"] = json!(i); }
    if let Some(id) = &o.source_id { body["MediaSourceId"] = json!(id); }
    let v: Value = crate::http::post(&format!("{}/Items/{item}/PlaybackInfo?userId={}", s.server, s.user_id))
        .set("Authorization", &auth(&s.device_id, s.token.as_deref()))
        .send_json(body).map_err(describe)?
        .into_json().map_err(|e| e.to_string())?;
    let source = &v["MediaSources"][0];
    let ms = source["Id"].as_str().ok_or("This item has nothing to play.")?.to_string();
    let session = v["PlaySessionId"].as_str().unwrap_or_default().to_string();
    let small_u32 = |x: &Value, k: &str| x[k].as_u64().or_else(|| x[k].as_str().and_then(|s| s.parse().ok())).map(|v| v as u32);
    let streams: Vec<MediaStream> = source["MediaStreams"].as_array().cloned().unwrap_or_default().iter().filter_map(|x| Some(MediaStream {
        index: x["Index"].as_i64()?,
        kind: x["Type"].as_str().unwrap_or_default().to_string(),
        language: x["Language"].as_str().filter(|l| !l.is_empty()).map(String::from),
        title: x["Title"].as_str().filter(|t| !t.is_empty()).map(String::from),
        codec: x["Codec"].as_str().map(String::from),
        width: x["Width"].as_u64().map(|v| v as u32),
        height: x["Height"].as_u64().map(|v| v as u32),
        channels: x["Channels"].as_u64().map(|v| v as u32),
        profile: x["Profile"].as_str().filter(|p| !p.is_empty()).map(String::from),
        video_range: x["VideoRangeType"].as_str().or_else(|| x["VideoRange"].as_str()).filter(|r| !r.is_empty()).map(String::from),
        dv_profile: small_u32(x, "DvProfile"),
        dv_level: small_u32(x, "DvLevel"),
        hdr10_plus: x["Hdr10PlusPresentFlag"].as_bool().unwrap_or(false),
        color_transfer: x["ColorTransfer"].as_str().filter(|t| !t.is_empty()).map(String::from),
        text: x["IsTextSubtitleStream"].as_bool().unwrap_or(false),
        is_external: x["IsExternal"].as_bool().unwrap_or(false),
        forced: x["IsForced"].as_bool().unwrap_or(false),
        hearing_impaired: x["IsHearingImpaired"].as_bool().unwrap_or(false),
        delivery: x["DeliveryMethod"].as_str().map(String::from),
        delivery_url: x["DeliveryUrl"].as_str().filter(|u| !u.is_empty()).map(String::from),
        file_name: x["Path"].as_str()
            .and_then(|p| p.rsplit(['/', '\\']).next())
            .filter(|n| !n.is_empty()).map(String::from),
    })).collect();
    let mut streams: Vec<MediaStream> = streams;
    // Jellyfin sometimes omits DeliveryUrl on an External subtitle (or hands back a server-side
    // file path); every external text subtitle is still served at the standard subtitle route.
    for stream in &mut streams {
        if stream.kind.eq_ignore_ascii_case("Subtitle") {
            stream.delivery_url = subtitle_delivery_url(s, item, &ms, stream);
        }
    }
    // A stream index is unique in a media source; keep the first if the server repeats one.
    {
        let mut seen = std::collections::HashSet::new();
        streams.retain(|st| seen.insert(st.index));
    }
    let pick = |k: &str| source[k].as_i64().filter(|i| *i >= 0);
    let (default_audio, default_subtitle) = (pick("DefaultAudioStreamIndex"), pick("DefaultSubtitleStreamIndex"));
    let direct = source["SupportsDirectPlay"].as_bool().unwrap_or(false);
    let raw_transcode_url = source["TranscodingUrl"].as_str().filter(|u| !u.is_empty());
    let transcode_url = raw_transcode_url.map(|u| with_auth(s, absolute(s, u)));
    let transcode = !direct && transcode_url.is_some();
    let streams_video = streams.iter().find(|m| m.kind.eq_ignore_ascii_case("video"));
    let streams_audio = streams.iter().find(|m| m.kind.eq_ignore_ascii_case("audio"));
    let params = raw_transcode_url.map(query_params).unwrap_or_default();
    let param = |k: &str| params.get(k).map(String::as_str).filter(|v| !v.is_empty());
    let is_copy = |v: &str| v.eq_ignore_ascii_case("copy");
    let query_video_copy = param("videocodec").is_some_and(is_copy);
    let query_audio_copy = param("audiocodec").is_some_and(is_copy);
    let output_video_codec = param("videocodec").filter(|v| !is_copy(v)).map(String::from);
    let output_audio_codec = param("audiocodec").filter(|v| !is_copy(v)).map(String::from);
    let output_width = param("maxwidth").or_else(|| param("width")).and_then(|v| v.parse().ok());
    let output_height = param("maxheight").or_else(|| param("height")).and_then(|v| v.parse().ok());
    let output_audio_channels = param("maxaudiochannels").or_else(|| param("audiochannels")).and_then(|v| v.parse().ok());
    let output_container = source["TranscodingContainer"].as_str().filter(|c| !c.is_empty())
        .or_else(|| param("segmentcontainer")).map(String::from);
    let mut reasons = parse_reasons(source.get("TranscodeReasons"));
    for r in parse_reasons(v.get("TranscodeReasons")) { if !reasons.contains(&r) { reasons.push(r); } }
    if let Some(rs) = param("transcodereasons") {
        for r in parse_reason_list(rs) { if !reasons.contains(&r) { reasons.push(r); } }
    }
    let video_reason = reasons.iter().any(|r| video_transcode_reason(r));
    let audio_reason = reasons.iter().any(|r| audio_transcode_reason(r));
    let mut video_direct = if query_video_copy { Some(true) } else if video_reason { Some(false) } else if !reasons.is_empty() { Some(true) } else { None };
    let mut audio_direct = if query_audio_copy { Some(true) } else if audio_reason { Some(false) } else if !reasons.is_empty() { Some(true) } else { None };
    let video_same = match (&output_video_codec, streams_video.and_then(|m| m.codec.as_deref())) {
        (None, _) => true,
        (Some(out), Some(src)) => out.eq_ignore_ascii_case(src),
        _ => false,
    };
    let audio_same = match (&output_audio_codec, streams_audio.and_then(|m| m.codec.as_deref())) {
        (None, _) => true,
        (Some(out), Some(src)) => out.eq_ignore_ascii_case(src),
        _ => false,
    };
    if transcode && reasons.is_empty() {
        let supports_direct_stream = source["SupportsDirectStream"].as_bool().unwrap_or(false);
        let remux = supports_direct_stream && o.max_bitrate == 0 && video_same && audio_same
            && (query_video_copy || output_video_codec.is_none() || video_same)
            && (query_audio_copy || output_audio_codec.is_none() || audio_same);
        if remux {
            video_direct = Some(true);
            audio_direct = Some(true);
        } else {
            if video_direct.is_none() { video_direct = Some(false); }
            if audio_direct.is_none() { audio_direct = Some(false); }
        }
    }
    let play_method = if !transcode { PlayMethod::DirectPlay }
        else if video_direct == Some(true) && audio_direct == Some(true) { PlayMethod::DirectStream }
        else { PlayMethod::Transcode };
    let transcode_info = TranscodeInfo {
        reasons,
        source_container: source["Container"].as_str().unwrap_or_default().to_string(),
        output_container,
        output_video_codec,
        output_audio_codec,
        output_width,
        output_height,
        output_audio_channels,
        video_direct,
        audio_direct,
    };
    // AVFoundation goes by the URL's extension as well as the MIME type: name the MP4 family.
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    let stream = if source["Container"].as_str().is_some_and(|c| c.split(',').any(|c| c == "m4v")) { "stream.m4v" } else { "stream.mp4" };
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    let stream = "stream";
    let url = match transcode_url {
        Some(u) if transcode => u,
        // Direct play, or a server with transcoding off: the original as is.
        _ => format!(
            "{}/Videos/{item}/{stream}?static=true&mediaSourceId={ms}&PlaySessionId={session}&DeviceId={}&api_key={}",
            s.server, s.device_id, s.token.as_deref().unwrap_or_default()
        ),
    };
    Ok(Playback { item_id: item.into(), url, media_source_id: ms, play_session_id: session, transcode, play_method, transcode_info, streams, default_audio, default_subtitle })
}

/// The query parameters of a server URL, with lower-cased names and percent-decoded values.
fn query_params(url: &str) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    let Some((_, query)) = url.split_once('?') else { return out };
    let query = query.split('#').next().unwrap_or(query);
    for pair in query.split('&') {
        if pair.is_empty() { continue; }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        out.insert(percent_decode(k).to_ascii_lowercase(), percent_decode(v));
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = |c: u8| (c as char).to_digit(16);
                if let (Some(a), Some(b)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    out.push((a * 16 + b) as u8);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b'+' => { out.push(b' '); i += 1; }
            b => { out.push(b); i += 1; }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `TranscodeReasons` from a JSON value: an array of names, a comma-separated string, or the
/// numeric flag values some server versions send.
fn parse_reasons(v: Option<&Value>) -> Vec<String> {
    let Some(v) = v else { return Vec::new() };
    let mut out = Vec::new();
    let mut push = |r: String| if !r.is_empty() && !out.contains(&r) { out.push(r); };
    match v {
        Value::Array(arr) => {
            for x in arr {
                if let Some(s) = x.as_str() { for r in parse_reason_list(s) { push(r); } }
                else if let Some(n) = x.as_u64() { if let Some(r) = reason_from_number(n) { push(r.into()); } }
            }
        }
        Value::String(s) => for r in parse_reason_list(s) { push(r); },
        Value::Number(n) => if let Some(r) = n.as_u64().and_then(reason_from_number) { push(r.into()); },
        _ => {}
    }
    out
}

fn parse_reason_list(s: &str) -> Vec<String> {
    s.split(',').map(str::trim).filter(|r| !r.is_empty()).map(String::from).collect()
}

fn reason_from_number(n: u64) -> Option<&'static str> {
    Some(match n {
        0 => "ContainerNotSupported",
        1 => "VideoCodecNotSupported",
        2 => "AudioCodecNotSupported",
        4 => "VideoProfileNotSupported",
        8 => "AudioProfileNotSupported",
        16 => "VideoLevelNotSupported",
        32 => "AudioLevelNotSupported",
        64 => "AudioChannelsNotSupported",
        128 => "VideoResolutionNotSupported",
        256 => "VideoBitDepthNotSupported",
        512 => "VideoFramerateNotSupported",
        1024 => "VideoRotationNotSupported",
        2048 => "VideoBitrateNotSupported",
        4096 => "AudioBitrateNotSupported",
        8192 => "AudioSampleRateNotSupported",
        16384 => "AudioBitDepthNotSupported",
        32768 => "ContainerBitrateExceedsLimit",
        65536 => "VideoCodecTagNotSupported",
        131072 => "SubtitleCodecNotSupported",
        262144 => "VideoRangeTypeNotSupported",
        _ => return None,
    })
}

/// Reasons that force the video (or subtitle burn-in) to be encoded again.
pub fn video_transcode_reason(r: &str) -> bool {
    matches!(r,
        "VideoCodecNotSupported" | "VideoProfileNotSupported" | "VideoLevelNotSupported"
        | "VideoResolutionNotSupported" | "VideoBitDepthNotSupported" | "VideoFramerateNotSupported"
        | "VideoRotationNotSupported" | "VideoBitrateNotSupported" | "VideoCodecTagNotSupported"
        | "VideoRangeTypeNotSupported" | "VideoHdrNotSupported" | "SubtitleCodecNotSupported"
        | "SubtitleFormatNotSupported" | "ContainerBitrateExceedsLimit")
}

/// Reasons that force the audio to be encoded again.
pub fn audio_transcode_reason(r: &str) -> bool {
    matches!(r,
        "AudioCodecNotSupported" | "AudioProfileNotSupported" | "AudioLevelNotSupported"
        | "AudioChannelsNotSupported" | "AudioBitrateNotSupported" | "AudioSampleRateNotSupported"
        | "AudioBitDepthNotSupported" | "ContainerBitrateExceedsLimit")
}

/// The live `TranscodingInfo` for this playback from `/Sessions?deviceId=…`, when the server
/// has one. Returns `Ok(None)` when the session isn't listed or isn't transcoding yet.
pub fn live_transcode(s: &Session, item_id: &str, play_session_id: &str) -> Result<Option<LiveTranscode>, String> {
    let v = get(s, &format!("/Sessions?deviceId={}", s.device_id))?;
    let Some(sessions) = v.as_array() else { return Ok(None) };
    let session = sessions.iter().find(|x| {
        let sid = x["PlaySessionId"].as_str().or_else(|| x["PlayState"]["PlaySessionId"].as_str());
        if let Some(sid) = sid { return sid == play_session_id; }
        x["NowPlayingItem"]["Id"].as_str() == Some(item_id)
    }).or_else(|| sessions.iter().find(|x| {
        x["DeviceId"].as_str() == Some(s.device_id.as_str())
            && x["NowPlayingItem"]["Id"].as_str() == Some(item_id)
    }));
    let Some(info) = session.and_then(|x| x.get("TranscodingInfo")).filter(|v| v.is_object()) else { return Ok(None) };
    let codec = |k: &str| info[k].as_str().filter(|s| !s.is_empty()).map(String::from);
    Ok(Some(LiveTranscode {
        video_direct: info["IsVideoDirect"].as_bool(),
        audio_direct: info["IsAudioDirect"].as_bool(),
        video_codec: codec("VideoCodec"),
        audio_codec: codec("AudioCodec"),
        audio_channels: info["AudioChannels"].as_u64().map(|v| v as u32)
            .or_else(|| info["AudioChannels"].as_str().and_then(|s| s.parse().ok())),
        bitrate: info["Bitrate"].as_u64().filter(|b| *b > 0),
        width: info["Width"].as_u64().map(|v| v as u32),
        height: info["Height"].as_u64().map(|v| v as u32),
        reasons: parse_reasons(info.get("TranscodeReasons")),
        hardware_acceleration: codec("HardwareAccelerationType").or_else(|| codec("HardwareAcceleration")),
    }))
}

/// A server-relative transcoding URL against the server's base URL.
fn absolute(s: &Session, url: &str) -> String {
    if url.starts_with("http://") || url.starts_with("https://") { url.into() }
    else if url.starts_with('/') { format!("{}{url}", s.server) }
    else { format!("{}/{url}", s.server) }
}

/// Appends the query parameters the web client adds to a transcoding URL, when the server
/// didn't already put them there (`ApiKey` is the same parameter spelled differently).
fn with_auth(s: &Session, mut url: String) -> String {
    let lower = url.to_ascii_lowercase();
    if !lower.contains("api_key=") && !lower.contains("apikey=") {
        push_param(&mut url, "api_key", s.token.as_deref().unwrap_or_default());
    }
    if !lower.contains("deviceid=") { push_param(&mut url, "DeviceId", &s.device_id); }
    url
}

fn push_param(url: &mut String, key: &str, value: &str) {
    if !url.contains('?') { url.push('?'); } else if !url.ends_with('&') { url.push('&'); }
    url.push_str(key);
    url.push('=');
    url.push_str(value);
}

/// Best-effort: asks the server to stop an HLS job a stopped (or superseded) playback left
/// running. Failures are ignored: a job also dies on its own when its client goes quiet.
pub fn stop_transcode(s: &Session, play_session_id: &str) {
    if play_session_id.is_empty() { return; }
    let path = format!("/Videos/ActiveEncodings?deviceId={}&playSessionId={}", s.device_id, play_session_id);
    let _ = send(s, "DELETE", &path, None);
}

/// `Playing`, `Playing/Progress` or `Playing/Stopped`, as the web client sends them.
pub fn report(s: &Session, path: &str, body: Value) -> Result<(), String> {
    crate::http::post(&format!("{}/Sessions/{path}", s.server))
        .set("Authorization", &auth(&s.device_id, s.token.as_deref()))
        .send_json(body).map_err(describe)?;
    Ok(())
}

/// A `POST` with a JSON body whose JSON answer is needed (remote-search lookups, creates).
pub fn post(s: &Session, path: &str, body: Value) -> Result<Value, String> {
    let resp = crate::http::post(&format!("{}{path}", s.server))
        .set("Authorization", &auth(&s.device_id, s.token.as_deref()))
        .send_json(body).map_err(describe)?;
    let bytes = resp.into_bytes()?;
    if bytes.is_empty() { return Ok(Value::Null); }
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

/// A write (`POST` or `DELETE`, with an optional JSON body) whose answer isn't needed.
pub fn send(s: &Session, method: &str, path: &str, body: Option<Value>) -> Result<(), String> {
    let req = crate::http::request(method, &format!("{}{path}", s.server))
        .set("Authorization", &auth(&s.device_id, s.token.as_deref()));
    match body { Some(b) => req.send_json(b), None => req.call() }.map_err(describe)?;
    Ok(())
}

/// The `Authorization` header for `s`, for requests made outside this module (downloads).
#[cfg(not(target_arch = "wasm32"))]
pub fn auth_header(s: &Session) -> String { auth(&s.device_id, s.token.as_deref()) }

/// True when `e` (from `describe`) means the server couldn't be reached at all.
pub fn unreachable(e: &str) -> bool { e.starts_with("Couldn't reach") }

/// For downloads: no overall deadline (a file takes as long as it takes), only stalls fail.
#[cfg(not(target_arch = "wasm32"))]
pub fn download_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(10))
        .timeout_read(std::time::Duration::from_secs(30))
        .build()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn describe_error(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(401, _) => "Wrong username or password.".into(),
        ureq::Error::Status(code, _) => format!("The server answered {code}."),
        ureq::Error::Transport(t) => format!("Couldn't reach the server ({}).", t.kind()),
    }
}

/// What downloading an item needs: its media source, the file's extension and size, and the
/// external text subtitles worth saving beside it (embedded ones come with the file).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug)]
pub struct Source {
    pub media_source_id: String,
    pub ext: String,
    pub size: u64,
    /// (stream index, file extension, language)
    pub subs: Vec<(i64, String, String)>,
}

#[cfg(not(target_arch = "wasm32"))]
pub fn source(s: &Session, item: &str) -> Result<Source, String> {
    let v: Value = crate::http::post(&format!("{}/Items/{item}/PlaybackInfo?userId={}", s.server, s.user_id))
        .set("Authorization", &auth(&s.device_id, s.token.as_deref()))
        .send_json(serde_json::json!({ "UserId": s.user_id })).map_err(describe)?
        .into_json().map_err(|e| e.to_string())?;
    let src = &v["MediaSources"][0];
    let ms = src["Id"].as_str().ok_or("This item has nothing to download.")?.to_string();
    let from_path = src["Path"].as_str().and_then(|p| std::path::Path::new(p).extension()?.to_str().map(String::from));
    let container = src["Container"].as_str().and_then(|c| c.split(',').next()).map(String::from);
    let ext: String = from_path.or(container).unwrap_or_else(|| "mkv".into())
        .chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
    let subs = src["MediaStreams"].as_array().cloned().unwrap_or_default().iter()
        .filter(|x| x["Type"] == "Subtitle" && x["IsExternal"] == true && x["IsTextSubtitleStream"] == true)
        .filter_map(|x| {
            let ext = match x["Codec"].as_str()? { "subrip" | "srt" => "srt", "ass" => "ass", "ssa" => "ssa", "webvtt" | "vtt" => "vtt", _ => return None };
            Some((x["Index"].as_i64()?, ext.to_string(), x["Language"].as_str().unwrap_or("und").to_string()))
        }).collect();
    Ok(Source { media_source_id: ms, ext: if ext.is_empty() { "mkv".into() } else { ext }, size: src["Size"].as_u64().unwrap_or(0), subs })
}

/// What planning a download needs from PlaybackInfo: the server-reported file size, runtime and
/// bitrate (for estimates when the item will be transcoded).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, Default)]
pub struct Probe {
    pub size: Option<u64>,
    pub runtime: Option<f64>,
    pub bitrate: Option<u64>,
}

/// PlaybackInfo without a DeviceProfile: the server reports the media source's own `Size`,
/// runtime and bitrate. Used by travel-mode planning to weigh items against a size budget.
#[cfg(not(target_arch = "wasm32"))]
pub fn probe(s: &Session, item: &str) -> Result<Probe, String> {
    let v: Value = crate::http::post(&format!("{}/Items/{item}/PlaybackInfo?userId={}", s.server, s.user_id))
        .set("Authorization", &auth(&s.device_id, s.token.as_deref()))
        .send_json(serde_json::json!({ "UserId": s.user_id })).map_err(describe)?
        .into_json().map_err(|e| e.to_string())?;
    let src = &v["MediaSources"][0];
    let runtime = src["RunTimeTicks"].as_u64().or_else(|| v["RunTimeTicks"].as_u64())
        .map(|t| t as f64 / 10_000_000.0);
    let stream_bps: u64 = src["MediaStreams"].as_array().map(|a| a.iter().filter_map(|m| m["BitRate"].as_u64()).sum()).unwrap_or(0);
    let bitrate = src["Bitrate"].as_u64().filter(|b| *b > 0).or((stream_bps > 0).then_some(stream_bps));
    Ok(Probe {
        size: src["Size"].as_u64().filter(|n| *n > 0),
        runtime,
        bitrate,
    })
}

/// Target video bitrates (bits per second) for the lower download qualities.
#[cfg(not(target_arch = "wasm32"))]
pub fn quality_bitrate(height: u32) -> u64 {
    match height { 1080 => 5_000_000, 720 => 3_000_000, _ => 1_500_000 }
}

/// A transcoded download's HLS stream: the PlaybackInfo source id and the server's
/// `TranscodingUrl` for a device that can't direct play the original.
#[cfg(not(target_arch = "wasm32"))]
pub struct Transcode { pub media_source_id: String, pub url: String }

/// Asks the server to transcode `item` down to `height` as HLS. The device profile lists no
/// direct-play containers, so the server answers with a `TranscodingUrl` (as it does for a
/// client that needs a remux). The download worker turns the HLS playlist into one local file.
#[cfg(not(target_arch = "wasm32"))]
pub fn transcoded_source(s: &Session, item: &str, height: u32) -> Result<Transcode, String> {
    let bps = quality_bitrate(height);
    let body = serde_json::json!({
        "UserId": s.user_id,
        "DeviceProfile": {
            "DirectPlayProfiles": [],
            "TranscodingProfiles": [{
                "Type": "Video", "Protocol": "hls", "Container": "ts",
                "VideoCodec": "h264", "AudioCodec": "aac", "MaxHeight": height,
            }],
            "MaxStreamingBitrate": bps, "MaxStaticBitrate": bps,
        }
    });
    let v: Value = crate::http::post(&format!("{}/Items/{item}/PlaybackInfo?userId={}", s.server, s.user_id))
        .set("Authorization", &auth(&s.device_id, s.token.as_deref()))
        .send_json(body).map_err(describe)?
        .into_json().map_err(|e| e.to_string())?;
    let src = &v["MediaSources"][0];
    let media_source_id = src["Id"].as_str().ok_or("This item has nothing to download.")?.to_string();
    let url = src["TranscodingUrl"].as_str().ok_or("The server didn't offer a lower-quality download.")?.to_string();
    Ok(Transcode { media_source_id, url })
}

/// Favourites (the user's favourites list, movies and shows), for travel-mode priority.
pub fn favorites(s: &Session) -> Result<Vec<Item>, String> {
    let v = get(s, &format!(
        "/Items?userId={}&Filters=IsFavorite&Recursive=true&IncludeItemTypes=Movie,Series&SortBy=SortName&{FIELDS}",
        s.user_id
    ))?;
    Ok(items(&v))
}

/// The original file, as is (`static=true`): what downloads fetch, with HTTP ranges.
#[cfg(not(target_arch = "wasm32"))]
pub fn file_url(s: &Session, item: &str, ms: &str) -> String {
    format!("{}/Videos/{item}/stream?static=true&mediaSourceId={ms}&DeviceId={}", s.server, s.device_id)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn subtitle_url(s: &Session, item: &str, ms: &str, index: i64, ext: &str) -> String {
    format!("{}/Videos/{item}/{ms}/Subtitles/{index}/Stream.{ext}", s.server)
}

/// Whether a server-supplied subtitle URL is an HTTP address or an API path we can use directly
/// (not a local file path on the server).
fn usable_delivery_url(url: &str) -> bool {
    let u = url.trim();
    !u.is_empty() && (u.starts_with("http://") || u.starts_with("https://")
        || u.contains("/Videos/") || u.contains("/Subtitles/"))
}

/// The extension Jellyfin's subtitle route expects for a stream's codec.
fn subtitle_route_format(codec: Option<&str>) -> String {
    let c = codec.unwrap_or("").trim().to_ascii_lowercase();
    match c.as_str() {
        "" => "srt".into(),
        "webvtt" => "vtt".into(),
        "ssa" => "ass".into(),
        _ => c,
    }
}

/// The playable URL for an external subtitle stream: the server's `DeliveryUrl` when it is a
/// URL we can fetch, else Jellyfin's standard `/Videos/{item}/{source}/Subtitles/{index}/0/Stream.{format}`
/// route with the session token attached. Only `External` (or undecided, for a sidecar) streams
/// get one, so embedded tracks stay on the decoder's own tracks.
pub fn subtitle_delivery_url(s: &Session, item: &str, ms: &str, stream: &MediaStream) -> Option<String> {
    if !stream.kind.eq_ignore_ascii_case("Subtitle") { return None; }
    if let Some(raw) = stream.delivery_url.as_deref().filter(|u| usable_delivery_url(u)) {
        return Some(with_auth(s, absolute(s, raw)));
    }
    match stream.delivery.as_deref() {
        Some(d) if d.eq_ignore_ascii_case("External") => {}
        None if stream.is_external => {}
        _ => return None,
    }
    let fmt = subtitle_route_format(stream.codec.as_deref());
    let path = format!("/Videos/{item}/{ms}/Subtitles/{}/0/Stream.{fmt}", stream.index);
    Some(with_auth(s, absolute(s, &path)))
}

/// A URL safe to put in a debug log: everything from the query string on is dropped, so API
/// tokens (`ApiKey`/`api_key`) never reach the console.
pub fn redact_url(url: &str) -> String {
    match url.split_once('?') {
        Some((base, _)) => format!("{base}?…"),
        None => url.to_string(),
    }
}

pub fn bytes(url: &str) -> Result<Vec<u8>, String> {
    let resp = crate::http::get(url).call().map_err(describe)?;
    resp.into_bytes()
}

fn new_device_id() -> String {
    #[cfg(not(target_arch = "wasm32"))]
    let stamp = {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        format!("{:x}{:x}", t.as_nanos(), std::process::id())
    };
    // A page has no process id; a random suffix keeps two tabs from sharing a device id.
    #[cfg(target_arch = "wasm32")]
    let stamp = format!("{:x}{:x}", js_sys::Date::now() as u64, (js_sys::Math::random() * 1e12) as u64);
    format!("splice-{stamp}")
}

// ── Saved session ──────────────────────────────────────────────────────────────────────

/// The app's storage directory, injected by the host (`paths::set_storage_root`). The Rune
/// shell sets it to its platform support directory; Swift sets its Application Support folder.
#[cfg(not(target_arch = "wasm32"))]
pub fn support_dir() -> PathBuf {
    crate::paths::storage_root()
}

pub fn load_session() -> Option<Session> {
    serde_json::from_slice(&crate::store::read("session.json")?).ok()
}

// ── Profiles ───────────────────────────────────────────────────────────────────────────

/// The signed-in user's name and avatar tag (`/Users/Me`).
pub fn me(s: &Session) -> Result<(String, Option<String>), String> {
    let v = get(s, "/Users/Me")?;
    Ok((v["Name"].as_str().unwrap_or(&s.user_name).to_string(), v["PrimaryImageTag"].as_str().map(Into::into)))
}

/// A user's avatar, square, `size` pixels.
pub fn user_image_url(server: &str, user_id: &str, tag: &str, size: u32) -> String {
    format!("{server}/Users/{user_id}/Images/Primary?tag={tag}&fillWidth={size}&fillHeight={size}&quality={QUALITY_AVATAR}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("splice-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn desktop_profile_never_asks_for_subtitle_encoding() {
        let p = desktop_device_profile(&StreamOpts::default());
        let subs = p["SubtitleProfiles"].as_array().expect("SubtitleProfiles");
        let has = |f: &str, m: &str| subs.iter().any(|s| s["Format"] == f && s["Method"] == m);
        for f in ["srt", "subrip", "ass", "ssa", "vtt", "webvtt", "pgssub", "dvdsub", "dvbsub",
                  "mov_text", "ttml", "sub", "microdvd", "smi"] {
            assert!(has(f, "Embed"), "mpv plays embedded {f}");
        }
        for f in ["srt", "subrip", "ass", "ssa", "vtt", "webvtt", "mov_text", "ttml",
                  "sub", "microdvd", "smi", "pgssub"] {
            assert!(has(f, "External"), "the server can deliver {f} as a file");
        }
        assert!(!has("dvdsub", "External") && !has("dvbsub", "External"));
        assert!(subs.iter().all(|s| s["Method"] != "Encode" && s["Method"] != "Hls"));

        // The browser still burns subtitles into its transcode.
        let b = browser_device_profile(&StreamOpts::default(), BrowserCaps { hevc: false, av1: false, webm: false, hls: true, page_https: false });
        assert!(b["SubtitleProfiles"].as_array().unwrap().iter().all(|s| s["Method"] == "Encode"));
    }

}
