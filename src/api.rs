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

#[derive(Clone, Debug)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub sub: String,
    /// (item id whose Primary image to show, its tag)
    pub image: Option<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct Library {
    pub id: String,
    pub name: String,
    pub kind: String,
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(15)).build()
}

fn auth(device_id: &str, token: Option<&str>) -> String {
    let mut h = format!(
        r#"MediaBrowser Client="{CLIENT}", Device="{}", DeviceId="{device_id}", Version="{VERSION}""#,
        std::env::consts::OS
    );
    if let Some(t) = token {
        h.push_str(&format!(r#", Token="{t}""#));
    }
    h
}

fn describe(e: ureq::Error) -> String {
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

fn get(s: &Session, path: &str) -> Result<Value, String> {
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
    Item { id: s("Id"), title, sub, image }
}

const FIELDS: &str = "Fields=PrimaryImageAspectRatio&EnableImageTypes=Primary&ImageTypeLimit=1";

pub fn home(s: &Session) -> Result<Vec<(&'static str, Vec<Item>)>, String> {
    let u = &s.user_id;
    Ok(vec![
        ("Continue Watching", items(&get(s, &format!("/UserItems/Resume?userId={u}&Limit=24&MediaTypes=Video&{FIELDS}"))?)),
        ("Next Up", items(&get(s, &format!("/Shows/NextUp?userId={u}&Limit=24&{FIELDS}"))?)),
        ("Recently Added", items(&get(s, &format!("/Items/Latest?userId={u}&Limit=24&{FIELDS}"))?)),
    ])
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

/// One page of a library's movies or series: (items, total).
pub fn library_page(s: &Session, lib: &Library, start: usize) -> Result<(Vec<Item>, usize), String> {
    let ty = if lib.kind == "movies" { "Movie" } else { "Series" };
    let v = get(s, &format!(
        "/Items?userId={}&ParentId={}&IncludeItemTypes={ty}&Recursive=true&SortBy=SortName&SortOrder=Ascending&StartIndex={start}&Limit={}&{FIELDS}",
        s.user_id, lib.id, page()
    ))?;
    Ok((items(&v), v["TotalRecordCount"].as_u64().unwrap_or(0) as usize))
}

pub fn image_url(s: &Session, id: &str, tag: &str) -> String {
    format!("{}/Items/{id}/Images/Primary?fillWidth=300&quality=90&tag={tag}", s.server)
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

fn store() -> PathBuf {
    let dir = std::env::var_os("PLAYA_RUNE_HOME").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Application Support/playa-rune")
    });
    dir.join("session.json")
}

pub fn load_session() -> Option<Session> {
    serde_json::from_slice(&std::fs::read(store()).ok()?).ok()
}

pub fn save_session(s: &Session) {
    let path = store();
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    let _ = std::fs::write(path, serde_json::to_vec_pretty(s).unwrap_or_default());
}
