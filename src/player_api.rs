//! What the player asks Jellyfin besides the stream: the item's favourite flag, chapters and
//! trickplay tiles, the series' episodes for the queue, and the favourite toggle.

use crate::api::{Session, auth, describe, get, tag, ticks};

pub use crate::trickplay::{Chapter, Trickplay, TrickplaySet};

#[derive(Clone, Debug, Default)]
pub struct Meta {
    pub favorite: bool,
    pub series_id: Option<String>,
    /// Chapters in order, with their image tags.
    pub chapters: Vec<Chapter>,
    pub trickplay: Option<TrickplaySet>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QueueEp {
    pub id: String,
    pub season: Option<u64>,
    pub number: Option<u64>,
    pub title: String,
    pub still: Option<(String, String)>,
    pub played: bool,
    /// 0..1 when partly watched.
    pub progress: Option<f64>,
    pub resume: f64,
    /// Seconds, 0 when unknown.
    pub runtime: f64,
}

#[allow(dead_code)]
pub fn meta(s: &Session, id: &str) -> Result<Meta, String> {
    meta_with(s, id, false)
}

/// The item's favourite flag and series; with `extras`, also chapters and trickplay.
pub fn meta_with(s: &Session, id: &str, extras: bool) -> Result<Meta, String> {
    let fields = if extras { "&Fields=Chapters,Trickplay" } else { "" };
    let v = get(s, &format!("/Items/{id}?userId={}{fields}", s.user_id))?;
    Ok(Meta {
        favorite: v["UserData"]["IsFavorite"].as_bool().unwrap_or(false),
        series_id: v["SeriesId"].as_str().map(String::from),
        chapters: if extras { crate::trickplay::parse_chapters(&v["Chapters"]) } else { Vec::new() },
        trickplay: if extras { TrickplaySet::parse(&v["Trickplay"]) } else { None },
    })
}

/// Every episode of a series, in order.
pub fn series_episodes(s: &Session, series: &str) -> Result<Vec<QueueEp>, String> {
    let v = get(s, &format!("/Shows/{series}/Episodes?userId={}&Fields=Overview", s.user_id))?;
    Ok(v["Items"].as_array().cloned().unwrap_or_default().iter().map(|x| {
        let id = x["Id"].as_str().unwrap_or_default().to_string();
        let ud = &x["UserData"];
        QueueEp {
            season: x["ParentIndexNumber"].as_u64(),
            number: x["IndexNumber"].as_u64(),
            title: x["Name"].as_str().unwrap_or_default().into(),
            still: tag(x, &id, "Primary"),
            played: ud["Played"].as_bool().unwrap_or(false),
            progress: ud["PlayedPercentage"].as_f64().filter(|p| *p > 0.0).map(|p| p / 100.0),
            resume: ticks(&ud["PlaybackPositionTicks"]),
            runtime: ticks(&x["RunTimeTicks"]),
            id,
        }
    }).collect())
}

pub fn set_favorite(s: &Session, id: &str, on: bool) -> Result<(), String> {
    let url = format!("{}/UserFavoriteItems/{id}?userId={}", s.server, s.user_id);
    let req = if on { crate::http::post(&url) } else { crate::http::request("DELETE", &url) };
    req.set("Authorization", &auth(&s.device_id, s.token.as_deref())).call().map_err(describe)?;
    Ok(())
}
