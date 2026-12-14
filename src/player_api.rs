//! What the player asks Jellyfin besides the stream: the item's favourite flag, chapters and
//! trickplay tiles, the series' episodes for the queue, and the favourite toggle.

use crate::api::{Session, auth, describe, get, tag, ticks};
use serde_json::Value;

/// Trickplay tiles at one width: sheets of `cols × rows` thumbnails, one every `interval` s.
#[derive(Clone, Debug)]
pub struct Trickplay {
    pub source: String,
    pub width: u32,
    pub height: u32,
    pub cols: u32,
    pub rows: u32,
    pub count: u32,
    pub interval: f64,
}

impl Trickplay {
    /// The sheet holding the thumbnail at `secs`, and the thumbnail's column and row in it.
    pub fn locate(&self, secs: f64) -> (u32, u32, u32) {
        let i = ((secs.max(0.0) / self.interval) as u32).min(self.count.saturating_sub(1));
        let per = (self.cols * self.rows).max(1);
        let within = i % per;
        (i / per, within % self.cols, within / self.cols)
    }

    /// Rows in `sheet` (the last one may be short).
    pub fn rows_in(&self, sheet: u32) -> u32 {
        let per = (self.cols * self.rows).max(1);
        let left = self.count.saturating_sub(sheet * per).min(per);
        left.div_ceil(self.cols.max(1)).max(1)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Meta {
    pub favorite: bool,
    pub series_id: Option<String>,
    /// (start seconds, name), in order.
    pub chapters: Vec<(f64, String)>,
    pub trickplay: Option<Trickplay>,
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

pub fn meta(s: &Session, id: &str) -> Result<Meta, String> {
    let v = get(s, &format!("/Items/{id}?userId={}&Fields=Chapters,Trickplay", s.user_id))?;
    let chapters = v["Chapters"].as_array().map(|c| c.iter().map(|x| {
        (ticks(&x["StartPositionTicks"]), x["Name"].as_str().unwrap_or_default().to_string())
    }).collect()).unwrap_or_default();
    Ok(Meta {
        favorite: v["UserData"]["IsFavorite"].as_bool().unwrap_or(false),
        series_id: v["SeriesId"].as_str().map(String::from),
        chapters,
        trickplay: trickplay(&v["Trickplay"]),
    })
}

/// `{ sourceId: { "320": { Width, Height, TileWidth, TileHeight, ThumbnailCount, Interval } } }`:
/// the width closest to 320.
fn trickplay(v: &Value) -> Option<Trickplay> {
    let (source, widths) = v.as_object()?.iter().next()?;
    let mut best: Option<Trickplay> = None;
    for info in widths.as_object()?.values() {
        let n = |k: &str| info[k].as_u64().unwrap_or(0) as u32;
        let t = Trickplay {
            source: source.clone(), width: n("Width"), height: n("Height"), cols: n("TileWidth"), rows: n("TileHeight"),
            count: n("ThumbnailCount"), interval: info["Interval"].as_f64().unwrap_or(10_000.0) / 1000.0,
        };
        if t.width == 0 || t.height == 0 || t.cols == 0 || t.rows == 0 || t.count == 0 || t.interval <= 0.0 { continue; }
        if best.as_ref().is_none_or(|b| t.width.abs_diff(320) < b.width.abs_diff(320)) { best = Some(t); }
    }
    best
}

pub fn trickplay_url(s: &Session, item: &str, t: &Trickplay, sheet: u32) -> String {
    format!("{}/Videos/{item}/Trickplay/{}/{sheet}.jpg?MediaSourceId={}&api_key={}",
        s.server, t.width, t.source, s.token.as_deref().unwrap_or_default())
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
