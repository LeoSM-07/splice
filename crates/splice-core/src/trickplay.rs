//! Trickplay scrub previews and chapters: Jellyfin's tile sheets and chapter images, the hover
//! preview above the seek bar, chapter marks and tick targets, and the player's Chapters list.
//! The whole feature is behind the `trickplay` lab: when it is off nothing is fetched or drawn.

use crate::api::Session;
use serde::Serialize;
use serde_json::Value;

/// Trickplay tiles at one width: sheets of `cols × rows` thumbnails, one every `interval` s.
#[derive(Clone, Debug, Serialize)]
pub struct Trickplay {
    pub source: String,
    pub width: u32,
    pub height: u32,
    pub cols: u32,
    pub rows: u32,
    pub count: u32,
    pub interval: f64,
    /// Locally generated thumbnails for a download: one `cols=1, rows=1` frame per sheet, read
    /// from disk instead of fetched from the server.
    pub local: bool,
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

    /// All sheets this variant is split across.
    pub fn sheets(&self) -> u32 {
        let per = (self.cols * self.rows).max(1);
        self.count.div_ceil(per).max(1)
    }
}

/// All trickplay resolutions the server offers for one media source.
#[derive(Clone, Debug, Default, Serialize)]
pub struct TrickplaySet {
    pub source: String,
    pub variants: Vec<Trickplay>,
}

impl TrickplaySet {
    /// `{ sourceId: { "320": { Width, Height, TileWidth, TileHeight, ThumbnailCount, Interval } } }`.
    pub fn parse(v: &Value) -> Option<Self> {
        let (source, widths) = v.as_object()?.iter().next()?;
        let mut variants = Vec::new();
        for info in widths.as_object()?.values() {
            let n = |k: &str| info[k].as_u64().unwrap_or(0) as u32;
            let t = Trickplay {
                source: source.clone(),
                width: n("Width"),
                height: n("Height"),
                cols: n("TileWidth"),
                rows: n("TileHeight"),
                count: n("ThumbnailCount"),
                interval: info["Interval"].as_f64().unwrap_or(10_000.0) / 1000.0,
                local: false,
            };
            if t.width == 0 || t.height == 0 || t.cols == 0 || t.rows == 0 || t.count == 0 || t.interval <= 0.0 {
                continue;
            }
            variants.push(t);
        }
        if variants.is_empty() { None } else { Some(TrickplaySet { source: source.clone(), variants }) }
    }

    /// The resolution closest to a ~240 pt preview at the window's backing scale.
    pub fn best(&self, scale: f32) -> Option<&Trickplay> {
        let target = 240.0 * scale.max(1.0);
        self.variants.iter().min_by(|a, b| {
            let da = (a.width as f32 - target).abs();
            let db = (b.width as f32 - target).abs();
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        })
    }
}

/// One chapter marker and where its thumbnail lives in Jellyfin.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Chapter {
    pub start: f64,
    pub end: Option<f64>,
    pub name: String,
    pub image_tag: Option<String>,
    /// Position in the item's `Chapters` array: the image route's index.
    pub index: usize,
}

pub fn parse_chapters(v: &Value) -> Vec<Chapter> {
    let chapters = v.as_array().map(Vec::as_slice).unwrap_or_default();
    chapters.iter().enumerate().filter_map(|(index, x)| {
        let start = x["StartPositionTicks"].as_f64().unwrap_or(0.0) / 10_000_000.0;
        let end = x["EndPositionTicks"].as_f64().map(|t| t / 10_000_000.0);
        let image_tag = x["ImageTag"].as_str().filter(|t| !t.is_empty()).map(String::from);
        Some(Chapter {
            start,
            end,
            name: x["Name"].as_str().unwrap_or_default().to_string(),
            image_tag,
            index,
        })
    }).collect()
}


/// Shown when the server has no trickplay data for an item (or no library has extraction on),
/// so the person knows to turn it on in Jellyfin rather than blame the lab.
pub const NO_TRICKPLAY_HINT: &str = "Trickplay isn't enabled on your Jellyfin server. Turn on trickplay image extraction for a library, then run Generate Trickplay Images in Scheduled Tasks.";

/// Whether at least one library has trickplay extraction on, from `/Library/VirtualFolders`.
/// `None` when the user can't read library options (non-admin, offline) or no libraries exist.
pub fn parse_library_trickplay(v: &Value) -> Option<bool> {
    let folders = v.as_array()?;
    if folders.is_empty() { return None; }
    Some(folders.iter().any(|f| f["LibraryOptions"]["EnableTrickplayImageExtraction"].as_bool().unwrap_or(false)))
}

/// The URL scheme local trickplay frames use; the image fetch worker resolves it from disk.
pub const LOCAL_SCHEME: &str = "splice-trickplay://";

/// The URL for one locally generated thumbnail frame.
pub fn local_sheet_url(item: &str, sheet: u32) -> String {
    format!("{LOCAL_SCHEME}{item}/{sheet}.png")
}

pub fn trickplay_url(s: &Session, item: &str, t: &Trickplay, sheet: u32) -> String {
    if t.local { return local_sheet_url(item, sheet); }
    format!("{}/Videos/{item}/Trickplay/{}/{sheet}.jpg?MediaSourceId={}&api_key={}",
        s.server, t.width, t.source, s.token.as_deref().unwrap_or_default())
}

/// A chapter thumbnail's URL. The `api_key` query keeps it loadable through the browser's
/// normal image path on the web, where no request header is available.
pub fn chapter_image_url(s: &Session, item: &str, ch: &Chapter, width: u32) -> Option<String> {
    let tag = ch.image_tag.as_ref()?;
    Some(format!("{}/Items/{item}/Images/Chapter/{}?tag={tag}&maxWidth={width}&quality=90&api_key={}",
        s.server, ch.index, s.token.as_deref().unwrap_or_default()))
}

/// The chapter playing at `secs`, if any.
pub fn chapter_index_at(chapters: &[Chapter], secs: f64) -> Option<usize> {
    chapters.iter().rposition(|c| c.start <= secs + 0.01)
}

/// The chapter marker whose start is at or before `secs`.
pub fn chapter_at(chapters: &[Chapter], secs: f64) -> Option<&Chapter> {
    chapter_index_at(chapters, secs).map(|i| &chapters[i])
}

/// Where the previous/next chapter key lands from `secs`: the current chapter's start when
/// already inside it (after a short grace), else the neighbouring chapter.
pub fn chapter_target(chapters: &[Chapter], secs: f64, forward: bool) -> Option<f64> {
    if chapters.is_empty() { return None; }
    let cur = chapter_index_at(chapters, secs);
    if forward {
        match cur {
            Some(i) => chapters.get(i + 1).map(|c| c.start),
            None => chapters.first().map(|c| c.start),
        }
    } else {
        match cur {
            Some(i) if secs - chapters[i].start > 2.0 => Some(chapters[i].start),
            Some(i) if i > 0 => Some(chapters[i - 1].start),
            _ => Some(0.0),
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn variant(width: u32) -> Trickplay {
        Trickplay {
            source: "src".into(), width, height: width * 9 / 16,
            cols: 5, rows: 3, count: 30, interval: 10.0, local: false,
        }
    }

    #[test]
    fn picks_resolution_closest_to_preview_times_scale() {
        let set = TrickplaySet { source: "src".into(), variants: vec![variant(320), variant(480)] };
        assert_eq!(set.best(1.0).unwrap().width, 320);
        assert_eq!(set.best(2.0).unwrap().width, 480);
    }

    #[test]
    fn locates_tiles_across_sheets() {
        let t = variant(320);
        assert_eq!(t.sheets(), 2);
        assert_eq!(t.locate(0.0), (0, 0, 0));
        assert_eq!(t.locate(140.0), (0, 4, 2));
        assert_eq!(t.locate(150.0), (1, 0, 0));
        assert_eq!(t.locate(290.0), (1, 4, 2));
        assert_eq!(t.rows_in(0), 3);
        assert_eq!(t.rows_in(1), 3);
    }

    #[test]
    fn parses_chapters_and_navigates_them() {
        let chapters = parse_chapters(&json!([
            {"StartPositionTicks": 0, "Name": "Opening"},
            {"StartPositionTicks": 600_000_000, "Name": "The Search", "ImageTag": "tag1"},
            {"StartPositionTicks": 1_200_000_000u64, "Name": "The Arrival"}
        ]));
        assert_eq!(chapters.len(), 3);
        assert_eq!(chapters[1].start, 60.0);
        assert_eq!(chapters[1].image_tag.as_deref(), Some("tag1"));
        assert_eq!(chapters[1].index, 1);
        assert_eq!(chapter_at(&chapters, 75.0).unwrap().name, "The Search");
        assert_eq!(chapter_target(&chapters, 10.0, true), Some(60.0));
        assert_eq!(chapter_target(&chapters, 75.0, true), Some(120.0));
        assert_eq!(chapter_target(&chapters, 75.0, false), Some(60.0));
        assert_eq!(chapter_target(&chapters, 61.0, false), Some(0.0));
        assert_eq!(chapter_target(&chapters, 120.0, true), None);
    }
}
