//! Trickplay/chapters UI and State-backed helpers over `splice_core::trickplay`.

use crate::api::Session;
pub use splice_core::trickplay::{
    Trickplay, TrickplaySet, Chapter, parse_chapters, parse_library_trickplay,
    LOCAL_SCHEME, local_sheet_url, trickplay_url, chapter_index_at, chapter_at, chapter_target,
    NO_TRICKPLAY_HINT,
};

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

/// Asks the server (when the signed-in user is an admin) whether any library extracts
/// trickplay, and updates the Settings hint: `Some(true)` means none do.
pub fn refresh_server_hint(s: &mut crate::State) {
    let Some(session) = s.session.clone() else { s.settings.trickplay_hint = None; return; };
    crate::settings::refresh_bool_hint(s, crate::settings::BoolHint::Trickplay, "trickplay-check", session,
        |session| crate::api::get(session, "/Library/VirtualFolders").ok()
            .and_then(|v| parse_library_trickplay(&v)).map(|on| !on));
}

/// A chapter thumbnail's URL, sized for this window's scale.
pub fn chapter_image_url(s: &Session, item: &str, ch: &Chapter) -> Option<String> {
    splice_core::trickplay::chapter_image_url(s, item, ch, crate::bucket(240.0 * crate::scale()))
}

#[cfg(not(target_os = "ios"))]
mod ui {
    use super::*;
    use crate::State;
    use crate::playback::Playing;
    use crate::player_icons as ic;
    use crate::view::{FocusInset, Ui};
    use rune::tok::TextStyle;
    use rune::{Color, Cursor, GrowthSpec, Icon, ScrollSpec, SurfaceFit, el, icon, row, text};

    const TINY: TextStyle = TextStyle::new(11.5, 400.0);
    const TIME: TextStyle = TextStyle::new(12.5, 400.0);
    const LABEL: TextStyle = TextStyle::new(13.0, 400.0);
    const TITLE: TextStyle = TextStyle::new(16.0, 600.0);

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
        let (_, c, r) = tp.locate(secs);
        let th = tw * tp.height as f32 / tp.width as f32;
        let sheet_w = tw * tp.cols as f32;
        let (iw, ih) = img.pixels().size();
        let sheet_h = sheet_w * ih.max(1) as f32 / iw.max(1) as f32;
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
    pub fn chapters_panel(s: &State, p: &Playing, ui: &Ui) -> rune::El {
        let accent = ui.accent();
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
                .focus_inset(ui)
                .child(thumb)
                .child(meta)
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    tx.instant();
                    crate::playback::jump_chapter(s, at);
                });
            rows = rows.child(r);
        }
        let scroll = rune::col().key(format!("player/chapters-scroll/{}", p.item_id))
            .w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).scroll_margin(4.0).child(rows);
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

