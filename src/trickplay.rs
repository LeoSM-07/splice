//! Trickplay scrub previews and chapters: Jellyfin's tile sheets and chapter images, the hover
//! preview above the seek bar, chapter marks and tick targets, and the player's Chapters list.
//! The whole feature is behind the `trickplay` lab: when it is off nothing is fetched or drawn.

use crate::api::Session;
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
#[derive(Clone, Debug, Default)]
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
#[derive(Clone, Debug, Default)]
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


/// Whether scrub previews are enabled (desktop/web preference; never on iOS).
#[cfg(not(target_os = "ios"))]
pub fn previews_enabled(_s: &crate::State) -> bool { crate::playback::prefs().show_scrub_previews() }
#[cfg(target_os = "ios")]
pub fn previews_enabled(_s: &crate::State) -> bool { false }

/// Whether chapter marks and the chapters list are enabled.
#[cfg(not(target_os = "ios"))]
pub fn chapters_enabled(_s: &crate::State) -> bool { crate::playback::prefs().show_chapter_marks() }
#[cfg(target_os = "ios")]
pub fn chapters_enabled(_s: &crate::State) -> bool { false }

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

/// Asks the server (when the signed-in user is an admin) whether any library extracts
/// trickplay, and updates the Settings hint: `Some(true)` means none do. Cached per server.
pub fn refresh_server_hint(s: &mut crate::State) {
    s.settings.trickplay_hint = None;
    let Some(session) = s.session.clone() else { return };
    let key = crate::settings::hint_key(&session);
    if let Some(c) = s.settings.hints.get(&key) && c.trickplay_checked {
        s.settings.trickplay_hint = c.trickplay_missing;
        return;
    }
    let Some(h) = s.handle.clone().filter(|_| !s.sync) else {
        let missing = crate::api::get(&session, "/Library/VirtualFolders").ok()
            .and_then(|v| parse_library_trickplay(&v)).map(|on| !on);
        let entry = s.settings.hints.entry(key).or_default();
        entry.trickplay_checked = true;
        entry.trickplay_missing = missing;
        s.settings.trickplay_hint = missing;
        return;
    };
    let generation = s.generation;
    crate::task::spawn("trickplay-check", move || {
        let missing = crate::api::get(&session, "/Library/VirtualFolders").ok()
            .and_then(|v| parse_library_trickplay(&v)).map(|on| !on);
        let _ = h.update(move |s, tx| {
            if s.generation == generation {
                let entry = s.settings.hints.entry(key).or_default();
                entry.trickplay_checked = true;
                entry.trickplay_missing = missing;
                tx.instant();
                s.settings.trickplay_hint = missing;
            }
        });
    });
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
pub fn chapter_image_url(s: &Session, item: &str, ch: &Chapter) -> Option<String> {
    let tag = ch.image_tag.as_ref()?;
    let width = crate::bucket(240.0 * crate::scale());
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

#[cfg(not(target_os = "ios"))]
mod ui {
    use super::*;
    use crate::State;
    use crate::playback::Playing;
    use crate::player_icons as ic;
    use rune::tok::TextStyle;
    use rune::{Color, Cursor, GrowthSpec, Icon, ScrollSpec, SurfaceFit, el, icon, row, text};

    const TINY: TextStyle = TextStyle::new(11.5, 600.0);
    const TIME: TextStyle = TextStyle::new(12.5, 600.0);
    const LABEL: TextStyle = TextStyle::new(13.0, 600.0);
    const TITLE: TextStyle = TextStyle::new(16.0, 650.0);

    /// The chapters drawer's width.
    pub const CHAPTERS_W: f32 = 360.0;
    /// Decoded trickplay sheets kept in memory (the current one and its neighbours).
    const MAX_SHEETS: usize = 4;

    fn white(a: f32) -> Color { Color::srgb(0xffffff).alpha(a) }
    fn black(a: f32) -> Color { Color::srgb(0x000000).alpha(a) }

    fn previews_on(_s: &State) -> bool { crate::playback::prefs().show_scrub_previews() }
    fn chapters_on(_s: &State) -> bool { crate::playback::prefs().show_chapter_marks() }

    fn round(key: &str, glyph: &'static Icon, label: &str, size: f32) -> rune::El {
        row().key(key).role("button").label(label).help(label).help_above().focusable(true).w(40.0).h(40.0).center()
            .radius(20.0).cursor(Cursor::Pointer).hover_fill(white(0.14)).press_fill(white(0.22))
            .child(icon(glyph, size).color(white(1.0)).a11y_hidden())
    }

    /// The trickplay variant chosen for this window's scale.
    fn active(p: &Playing) -> Option<&Trickplay> {
        p.meta.as_ref()?.trickplay.as_ref()?.best(crate::scale())
    }

    #[cfg(not(target_os = "ios"))]
    fn sheet_urls(s: &State, p: &Playing, secs: f64) -> Option<(String, Option<String>)> {
        let tp = active(p)?;
        let (sheet, _, _) = tp.locate(secs);
        let url = |sheet: u32| -> Option<String> {
            if tp.local { Some(local_sheet_url(&p.item_id, sheet)) }
            else { Some(trickplay_url(s.session.as_ref()?, &p.item_id, tp, sheet)) }
        };
        let current = url(sheet)?;
        let next = if sheet + 1 < tp.sheets() { url(sheet + 1) } else { None };
        Some((current, next))
    }

    /// The sheet URL for `secs` (used when the UI draws the preview).
    pub fn sheet_url(s: &State, secs: f64) -> Option<String> {
        let p = s.playing.as_ref()?;
        Some(sheet_urls(s, p, secs)?.0)
    }

    /// Asks for the sheet under `secs` and prefetches the next one; keeps the most recently used
    /// sheets decoded in memory and the image pool caches their bytes on disk.
    pub fn want_sheet(s: &mut State, secs: f64) {
        if !previews_on(s) { return; }
        let Some((current, next)) = s.playing.as_ref().and_then(|p| sheet_urls(s, p, secs)) else { return };
        let mut order = vec![current];
        if let Some(n) = next { order.push(n); }
        let old = {
            let Some(p) = s.playing.as_mut() else { return };
            for url in &order {
                p.sheets.retain(|u| u != url);
                p.sheets.push(url.clone());
            }
            if p.sheets.len() > MAX_SHEETS { p.sheets.drain(..p.sheets.len() - MAX_SHEETS).collect() } else { Vec::new() }
        };
        for url in old { s.forget_image(&url); }
        // A local frame that wasn't generated yet when it was first asked for is retried now.
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        for url in &order {
            if crate::local_trickplay::is_local(url)
                && matches!(s.image_states.get(url), Some(crate::images::ImgState::Failed))
            {
                s.forget_image(url);
            }
        }
        for (i, url) in order.into_iter().enumerate() {
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            let tier = if i == 0 { crate::images::TIER_URGENT } else { crate::images::TIER_BACKGROUND };
            #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
            let tier = { let _ = i; crate::images::TIER_PREFETCH };
            s.request_images(std::iter::once(url), tier);
        }
    }

    /// Prefetches the chapter thumbnails (and keeps them for the tooltip fallback and the list).
    pub fn want_chapters(s: &mut State) {
        if !(previews_on(s) || chapters_on(s)) { return; }
        let Some(session) = s.session.clone() else { return };
        let Some(p) = s.playing.as_ref() else { return };
        let Some(meta) = p.meta.as_ref() else { return };
        let urls: Vec<String> = meta.chapters.iter()
            .filter_map(|c| chapter_image_url(&session, &p.item_id, c))
            .collect();
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        let tier = crate::images::TIER_BACKGROUND;
        #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
        let tier = crate::images::TIER_PREFETCH;
        if !urls.is_empty() { s.request_images(urls, tier); }
    }

    /// Where the chapter keys jump from the playing position.
    pub fn step_chapter(s: &mut State, forward: bool) -> bool {
        if !chapters_on(s) { return false; }
        let Some(p) = s.playing.as_ref() else { return false };
        let Some(meta) = p.meta.as_ref() else { return false };
        let Some(at) = chapter_target(&meta.chapters, p.position(), forward) else { return false };
        crate::playback::seek_to(s, at);
        true
    }

    pub fn has_chapters(s: &State) -> bool {
        chapters_on(s) && s.playing.as_ref().and_then(|p| p.meta.as_ref()).is_some_and(|m| !m.chapters.is_empty())
    }

    /// Chapter mark positions (0..1 along the seek bar), excluding the start.
    pub fn chapter_marks(p: &Playing) -> Vec<f32> {
        let dur = p.snap.duration;
        if dur <= 0.0 { return Vec::new(); }
        p.meta.as_ref().map(|m| m.chapters.iter()
            .filter(|c| c.start > 0.5)
            .map(|c| (c.start / dur).clamp(0.0, 1.0) as f32)
            .collect()).unwrap_or_default()
    }

    /// A tile cut out of its trickplay sheet, drawn at `tw` points wide.
    fn tile_el(s: &State, p: &Playing, secs: f64, tw: f32, radius: f32) -> Option<rune::El> {
        let url = sheet_url(s, secs)?;
        let img = s.images.get(&url).filter(|i| i.is_ready())?;
        let tp = active(p)?;
        let (sheet, c, r) = tp.locate(secs);
        let th = tw * tp.height as f32 / tp.width as f32;
        let sheet_w = tw * tp.cols as f32;
        let sheet_h = th * tp.rows_in(sheet) as f32;
        Some(el().w(tw).h(th).radius(radius).clip_rounded(radius).fill(black(1.0))
            .child(el().absolute(-(c as f32) * tw, -(r as f32) * th).w(sheet_w).h(sheet_h)
                .pixels_fit(img.pixels(), SurfaceFit::Fill)))
    }

    /// The chapter's own thumbnail at `secs`, if the chapter has one and it is decoded.
    fn chapter_thumb_el(s: &State, p: &Playing, secs: f64, w: f32, h: f32, radius: f32) -> Option<rune::El> {
        let session = s.session.as_ref()?;
        let ch = chapter_at(&p.meta.as_ref()?.chapters, secs)?;
        let url = chapter_image_url(session, &p.item_id, ch)?;
        let img = s.images.get(&url).filter(|i| i.is_ready())?;
        Some(el().w(w).h(h).radius(radius).clip_rounded(radius).fill(black(1.0))
            .pixels_fit(img.pixels(), SurfaceFit::Fill))
    }

    /// The hover/drag preview above the seek bar: the trickplay tile (or the chapter's image
    /// while the sheet loads / when the server has no trickplay), with the time and chapter
    /// name underneath.
    pub fn scrub_tip(s: &State, p: &Playing, x: f32, w: f32) -> rune::El {
        let secs = (x / w.max(1.0)).clamp(0.0, 1.0) as f64 * p.snap.duration;
        let enabled = previews_on(s);
        let tw = 176.0;
        let mut tip = rune::col().items_center().gap(6.0);
        let mut width = 120.0;
        let thumb = if enabled { tile_el(s, p, secs, tw, 6.0) } else { None };
        let thumb = thumb.or_else(|| if enabled { chapter_thumb_el(s, p, secs, tw, tw * 9.0 / 16.0, 6.0) } else { None });
        if let Some(t) = thumb { width = tw; tip = tip.child(t); }
        let mut label = rune::col().items_center().gap(1.0).px(8.0).py(4.0).radius(6.0).fill(black(0.82)).max_w(width)
            .child(text(crate::playback::clock(secs)).font(TIME).color(white(1.0)));
        if enabled && let Some(ch) = p.meta.as_ref().and_then(|m| chapter_at(&m.chapters, secs))
            && !ch.name.is_empty()
        {
            label = label.child(text(ch.name.as_str()).font(TINY).color(white(0.75)).truncate());
        }
        tip = tip.child(label);
        let left = (x - width / 2.0).clamp(-12.0, (w - width + 12.0).max(-12.0));
        rune::col().key("player/scrub-tip").w(width).pin(Some(left), None, None, Some(24.0)).items_center().inert().child(tip)
    }

    /// The chapters drawer: a right-hand list like the queue, each row a thumbnail, time and
    /// chapter name; clicking jumps there.
    pub fn chapters_panel(s: &State, p: &Playing, accent: Color) -> rune::El {
        let chapters = p.meta.as_ref().map(|m| m.chapters.as_slice()).unwrap_or(&[]);
        let current = chapter_index_at(chapters, p.position());
        let rows = rune::col().key("player/chapters-rows").w_full().gap(2.0).px(8.0).py(8.0)
            .growth(GrowthSpec::default());
        let mut rows = rows;
        for (i, ch) in chapters.iter().enumerate() {
            let active = current == Some(i);
            let label = format!("{} {}", crate::playback::clock(ch.start), ch.name);
            let mut thumb = el().w(120.0).h(68.0).radius(6.0).clip_rounded(6.0).fill(white(0.08));
            let img = s.session.as_ref()
                .and_then(|ss| chapter_image_url(ss, &p.item_id, ch))
                .and_then(|u| s.images.get(&u))
                .filter(|i| i.is_ready());
            if let Some(img) = img {
                thumb = thumb.pixels_fit(img.pixels(), SurfaceFit::Fill);
            } else if let Some(t) = tile_el(s, p, ch.start, 120.0, 0.0) {
                thumb = thumb.child(t);
            }
            thumb = thumb.child(el().pin(Some(6.0), None, None, Some(6.0)).px(5.0).py(2.0).radius(4.0)
                .fill(if active { accent } else { black(0.65) })
                .child(text(crate::playback::clock(ch.start)).font(TINY).color(white(1.0))));
            let mut meta = rune::col().gap(3.0).grow(1.0).min_w(0.0)
                .child(text(ch.name.as_str()).font(LABEL).color(white(1.0)).wrap().max_lines(2));
            if active {
                meta = meta.child(text("Now Playing").font(TINY).color(white(0.65)));
            }
            let at = ch.start;
            let r = row().key(format!("player/chapters/{i}")).w_full().padding(8.0).gap(12.0).items_center().radius(8.0)
                .role("button").label(label).focusable(true).cursor(Cursor::Pointer)
                .fill(if active { white(0.1) } else { black(0.0) })
                .hover_fill(white(if active { 0.12 } else { 0.06 })).press_fill(white(0.14))
                .child(thumb)
                .child(meta)
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    tx.instant();
                    crate::playback::jump_chapter(s, at);
                });
            rows = rows.child(r);
        }
        let scroll = rune::col().key(format!("player/chapters-scroll/{}", p.item_id))
            .w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(rows);
        let content = rune::col().w(CHAPTERS_W).h_full().fill(Color::srgb(0x141414))
            .border_sides([0.0, 0.0, 0.0, 1.0], white(0.08))
            .child(row().h(56.0).pl(18.0).pr(8.0).items_center().window_drag()
                .child(text("Chapters").font(TITLE).color(white(1.0)).grow(1.0))
                .child(round("player/chapters-close", &ic::CLOSE, "Close Chapters", 20.0)
                    .on_press(|s: &mut State, tx: &mut rune::Tx| crate::playback::toggle_chapters(s, tx))))
            .child(scroll);
        let panel = el().key("player/chapters").h_full().w(if p.chapters_open { CHAPTERS_W } else { 0.0 }).clip_x().child(content);
        if p.chapters_open { panel } else { panel.inert() }
    }
}

#[cfg(not(target_os = "ios"))]
pub use ui::{
    chapter_marks, chapters_panel, has_chapters, scrub_tip, step_chapter, want_chapters,
    want_sheet,
};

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
