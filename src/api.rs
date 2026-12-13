//! Jellyfin over blocking HTTP (`ureq`), and the saved session on disk.
//! Every call here runs off the UI thread (or inline in headless scenes).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

const CLIENT: &str = "Playa Rune";
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Page size for library grids (`PLAYA_PAGE` overrides, for testing paging).
pub fn page() -> usize {
    std::env::var("PLAYA_PAGE").ok().and_then(|v| v.parse().ok()).unwrap_or(100)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    pub server: String,
    pub server_name: String,
    pub device_id: String,
    pub token: Option<String>,
    pub user_id: String,
    pub user_name: String,
}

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
    #[serde(default)]
    pub poster_hash: Option<String>,
    #[serde(default)]
    pub backdrop_hash: Option<String>,
    /// Cast and crew from the item's `People` field (actors first, Jellyfin's order).
    #[serde(default)]
    pub people: Vec<Person>,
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

pub(crate) fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(15)).build()
}

pub(crate) fn auth(device_id: &str, token: Option<&str>) -> String {
    let mut h = format!(
        r#"MediaBrowser Client="{CLIENT}", Device="{}", DeviceId="{device_id}", Version="{VERSION}""#,
        std::env::consts::OS
    );
    if let Some(t) = token {
        h.push_str(&format!(r#", Token="{t}""#));
    }
    h
}

pub(crate) fn describe(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(401, _) => "Wrong username or password.".into(),
        ureq::Error::Status(code, _) => format!("The server answered {code}."),
        ureq::Error::Transport(t) => format!("Couldn't reach the server ({}).", t.kind()),
    }
}

pub fn normalize(url: &str) -> String {
    let u = url.trim().trim_end_matches('/');
    if u.starts_with("http://") || u.starts_with("https://") { u.into() } else { format!("http://{u}") }
}

/// Checks `/System/Info/Public`; returns (normalized URL, server name).
pub fn check_server(url: &str) -> Result<(String, String), String> {
    let server = normalize(url);
    let v: Value = agent().get(&format!("{server}/System/Info/Public")).call().map_err(describe)?
        .into_json().map_err(|_| "That doesn't look like a Jellyfin server.".to_string())?;
    let name = v["ServerName"].as_str().ok_or("That doesn't look like a Jellyfin server.")?;
    Ok((server, name.to_string()))
}

pub fn sign_in(server: &str, server_name: &str, user: &str, pw: &str) -> Result<Session, String> {
    let device_id = new_device_id();
    let v: Value = agent().post(&format!("{server}/Users/AuthenticateByName"))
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
    })
}

pub fn sign_out(s: &Session) {
    let _ = agent().post(&format!("{}/Sessions/Logout", s.server))
        .set("Authorization", &auth(&s.device_id, s.token.as_deref())).call();
}

pub(crate) fn get(s: &Session, path: &str) -> Result<Value, String> {
    agent().get(&format!("{}{path}", s.server))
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
    let (title, sub) = if episode {
        let se = match (v["ParentIndexNumber"].as_u64(), v["IndexNumber"].as_u64()) {
            (Some(a), Some(b)) => format!("S{a}:E{b} · "),
            _ => String::new(),
        };
        (s("SeriesName"), format!("{se}{}", s("Name")))
    } else {
        (s("Name"), year)
    };
    let own = v["ImageTags"]["Primary"].as_str().map(|t| (s("Id"), t.to_string()));
    let series = v["SeriesPrimaryImageTag"].as_str().map(|t| (s("SeriesId"), t.to_string()));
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

pub(crate) fn tag(v: &Value, id: &str, kind: &str) -> Option<(String, String)> {
    v["ImageTags"][kind].as_str().map(|t| (id.to_string(), t.to_string()))
}

pub fn info(s: &Session, id: &str) -> Result<Info, String> {
    let v = get(s, &format!("/Items/{id}?userId={}&Fields=Genres,Overview,ChildCount,People", s.user_id))?;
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
    Ok(Info {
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
        poster_hash: v["ImageTags"]["Primary"].as_str().and_then(|t| blur(&v, "Primary", t)),
        backdrop_hash: v["BackdropImageTags"][0].as_str().or(v["ParentBackdropImageTags"][0].as_str()).and_then(|t| blur(&v, "Backdrop", t)),
        people: people(&v),
        kind,
    })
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
    Ok(vec![
        ("Continue Watching".into(), items(&get(s, &format!("/UserItems/Resume?userId={u}&Limit=24&MediaTypes=Video&{FIELDS}"))?)),
        ("Next Up".into(), items(&get(s, &format!("/Shows/NextUp?userId={u}&Limit=24&{FIELDS}"))?)),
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
        "/Items?userId={}&searchTerm={q}&IncludeItemTypes=Movie,Series&Recursive=true&Limit=24&Fields=PrimaryImageAspectRatio,Status,EndDate&EnableImageTypes=Primary,Backdrop,Logo&ImageTypeLimit=1",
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

/// One page of a library's movies or series: (items, total). `limit` 0 means a normal page.
pub fn library_page(s: &Session, lib: &Library, start: usize, limit: usize) -> Result<(Vec<Item>, usize), String> {
    let ty = if lib.kind == "movies" { "Movie" } else { "Series" };
    let v = get(s, &format!(
        "/Items?userId={}&ParentId={}&IncludeItemTypes={ty}&Recursive=true&SortBy=SortName&SortOrder=Ascending&StartIndex={start}&Limit={}&{FIELDS}",
        s.user_id, lib.id, if limit == 0 { page() } else { limit }
    ))?;
    Ok((items(&v), v["TotalRecordCount"].as_u64().unwrap_or(0) as usize))
}

/// `kind` is Primary, Backdrop or Logo; `width` in pixels.
pub fn image_url(s: &Session, kind: &str, (id, tag): &(String, String), width: u32) -> String {
    format!("{}/Items/{id}/Images/{kind}?fillWidth={width}&quality=90&tag={tag}", s.server)
}

pub(crate) fn ticks(v: &Value) -> f64 { v.as_f64().unwrap_or(0.0) / 10_000_000.0 }

/// What playing an item needs: the direct-play URL and the ids reports name.
#[derive(Clone, Debug)]
pub struct Playback {
    pub item_id: String,
    pub url: String,
    pub media_source_id: String,
    pub play_session_id: String,
}

/// `PlaybackInfo` picks the media source; mpv plays the original file as is (`static=true`).
pub fn playback(s: &Session, item: &str) -> Result<Playback, String> {
    let v: Value = agent().post(&format!("{}/Items/{item}/PlaybackInfo?userId={}", s.server, s.user_id))
        .set("Authorization", &auth(&s.device_id, s.token.as_deref()))
        .send_json(serde_json::json!({ "UserId": s.user_id })).map_err(describe)?
        .into_json().map_err(|e| e.to_string())?;
    let source = &v["MediaSources"][0];
    let ms = source["Id"].as_str().ok_or("This item has nothing to play.")?.to_string();
    let session = v["PlaySessionId"].as_str().unwrap_or_default().to_string();
    let url = format!(
        "{}/Videos/{item}/stream?static=true&mediaSourceId={ms}&PlaySessionId={session}&DeviceId={}&api_key={}",
        s.server, s.device_id, s.token.as_deref().unwrap_or_default()
    );
    Ok(Playback { item_id: item.into(), url, media_source_id: ms, play_session_id: session })
}

/// `Playing`, `Playing/Progress` or `Playing/Stopped`, as the web client sends them.
pub fn report(s: &Session, path: &str, body: Value) -> Result<(), String> {
    agent().post(&format!("{}/Sessions/{path}", s.server))
        .set("Authorization", &auth(&s.device_id, s.token.as_deref()))
        .send_json(body).map_err(describe)?;
    Ok(())
}

/// A write (`POST` or `DELETE`, with an optional JSON body) whose answer isn't needed.
pub fn send(s: &Session, method: &str, path: &str, body: Option<Value>) -> Result<(), String> {
    let req = agent().request(method, &format!("{}{path}", s.server))
        .set("Authorization", &auth(&s.device_id, s.token.as_deref()));
    match body { Some(b) => req.send_json(b), None => req.call() }.map_err(describe)?;
    Ok(())
}

/// The `Authorization` header for `s`, for requests made outside this module (downloads).
pub fn auth_header(s: &Session) -> String { auth(&s.device_id, s.token.as_deref()) }

/// True when `e` (from `describe`) means the server couldn't be reached at all.
pub fn unreachable(e: &str) -> bool { e.starts_with("Couldn't reach") }

/// For downloads: no overall deadline (a file takes as long as it takes), only stalls fail.
pub fn download_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(10))
        .timeout_read(std::time::Duration::from_secs(30))
        .build()
}

pub fn describe_error(e: ureq::Error) -> String { describe(e) }

/// What downloading an item needs: its media source, the file's extension and size, and the
/// external text subtitles worth saving beside it (embedded ones come with the file).
#[derive(Clone, Debug)]
pub struct Source {
    pub media_source_id: String,
    pub ext: String,
    pub size: u64,
    /// (stream index, file extension, language)
    pub subs: Vec<(i64, String, String)>,
}

pub fn source(s: &Session, item: &str) -> Result<Source, String> {
    let v: Value = agent().post(&format!("{}/Items/{item}/PlaybackInfo?userId={}", s.server, s.user_id))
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

/// The original file, as is (`static=true`): what downloads fetch, with HTTP ranges.
pub fn file_url(s: &Session, item: &str, ms: &str) -> String {
    format!("{}/Videos/{item}/stream?static=true&mediaSourceId={ms}&DeviceId={}", s.server, s.device_id)
}

pub fn subtitle_url(s: &Session, item: &str, ms: &str, index: i64, ext: &str) -> String {
    format!("{}/Videos/{item}/{ms}/Subtitles/{index}/Stream.{ext}", s.server)
}

pub fn bytes(url: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let resp = agent().get(url).call().map_err(describe)?;
    std::io::Read::read_to_end(&mut resp.into_reader(), &mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

fn new_device_id() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    format!("playa-rune-{:x}{:x}", t.as_nanos(), std::process::id())
}

// ── Saved session ──────────────────────────────────────────────────────────────────────

/// The app's support directory (`PLAYA_RUNE_HOME` overrides it).
pub fn support_dir() -> PathBuf {
    std::env::var_os("PLAYA_RUNE_HOME").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Application Support/playa-rune")
    })
}

fn store() -> PathBuf { support_dir().join("session.json") }

pub fn load_session() -> Option<Session> {
    serde_json::from_slice(&std::fs::read(store()).ok()?).ok()
}

// ── Profiles ───────────────────────────────────────────────────────────────────────────

/// The signed-in user's name and avatar tag (`/Users/Me`).
pub fn me(s: &Session) -> Result<(String, Option<String>), String> {
    let v = get(s, "/Users/Me")?;
    Ok((v["Name"].as_str().unwrap_or(&s.user_name).to_string(), v["PrimaryImageTag"].as_str().map(Into::into)))
}

/// A user's avatar, square, `size` pixels.
pub fn user_image_url(server: &str, user_id: &str, tag: &str, size: u32) -> String {
    format!("{server}/Users/{user_id}/Images/Primary?tag={tag}&fillWidth={size}&fillHeight={size}&quality=90")
}
