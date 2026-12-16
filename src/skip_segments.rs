//! Skip-segment prompt/Up Next overlay chrome and State-backed helpers over the core
//! skip-segment state machine (`splice_core::skip_segments`).

pub use splice_core::skip_segments::*;

/// Whether intro/recap/credits segments are active on this edition. The feature is a normal
/// Playback setting now: on for desktop and web, off on iOS (which has no skip UI).
pub fn enabled(_s: &crate::State) -> bool {
    !cfg!(target_os = "ios")
}

/// Whether the Labs "Skip recaps and previews" feature is on. When it is off, Recap and Preview
/// segments are ignored entirely (the prelab behaviour).
pub fn recaps_enabled(s: &crate::State) -> bool {
    enabled(s) && crate::labs::enabled(s, crate::labs::Lab::SkipRecaps)
}

/// Asks the server whether it offers intro/credits segments and updates the Settings hint
/// (`Some(true)` means none detected). Renders the persisted answer immediately, then
/// revalidates in the background each time the page opens.
pub fn refresh_server_hint(s: &mut crate::State) {
    let Some(session) = s.session.clone() else { s.settings.skip_hint = None; return; };
    crate::settings::refresh_bool_hint(s, crate::settings::BoolHint::Skip, "skip-check", session,
        |session| detect_server_missing(session));
}

#[cfg(not(target_os = "ios"))]
pub mod overlay {
    use super::Skip;
    use crate::player_api::QueueEp;
    use crate::player_icons as ic;
    use crate::view::Ui;
    use rune::time::Instant;
    use rune::tok::TextStyle;
    use rune::{Color, Cursor, El, Spring, SpringPair, SurfaceFit, Transition, col, el, icon, row, text};

    const LABEL: TextStyle = TextStyle::new(13.0, 500.0);
    const TEXT: TextStyle = TextStyle::new(15.0, 400.0);
    const SKIP: TextStyle = TextStyle::new(15.0, 500.0);
    const TINY: TextStyle = TextStyle::new(11.5, 400.0);
    const SMALL: TextStyle = TextStyle::new(12.5, 400.0);

    /// The Up Next card's fixed width: compact enough to sit in the player's bottom-right
    /// corner above the controls without covering the picture.
    const UP_NEXT_W: f32 = 300.0;
    // The Up Next card keeps all prose regular weight; only its buttons are medium.
    const UP_TITLE: TextStyle = TextStyle::new(13.0, 400.0);
    const UP_META: TextStyle = TextStyle::new(11.0, 400.0);
    const UP_SMALL: TextStyle = TextStyle::new(12.0, 400.0);
    const UP_BUTTON: TextStyle = TextStyle::new(12.0, 500.0);

    fn white(a: f32) -> Color { Color::srgb(0xffffff).alpha(a) }
    fn black(a: f32) -> Color { Color::srgb(0x000000).alpha(a) }

    fn fade() -> Transition {
        Transition::opacity().springs(SpringPair::new(Spring::new(0.18, 0.0), Spring::new(0.16, 0.0)))
    }

    /// The Skip button and/or Next Episode card, pinned to the video's bottom-right corner above
    /// the control bar. `None` when there is nothing to offer (or the lab is off).
    pub fn build(s: &crate::State, skip: &Skip, next: Option<&QueueEp>, chrome_visible: bool, ui: &Ui) -> Option<El> {
        let now = Instant::now();
        if skip.counting_down() {
            let next = next?;
            return Some(next_card(s, skip, next, now, ui));
        }
        if !skip.prompt_visible(now, chrome_visible) { return None; }
        if let Some((kind, left)) = skip.auto_countdown(now) {
            return Some(auto_skip_chip(kind, left));
        }
        let label = skip.prompt_label()?;
        Some(skip_button(label))
    }

    fn skip_button(label: &'static str) -> El {
        // Auto-hide after FADE: the mount is dropped and this transition fades it out.
        row().key("player/skip").role("button").label(label).help(label).help_above()
            .focusable(true).press_on_return().pin(None, None, Some(24.0), Some(118.0))
            .h(44.0).px(18.0).gap(10.0).items_center().radius(8.0).cursor(Cursor::Pointer)
            .fill(white(0.95)).hover_fill(white(1.0)).press_fill(white(0.82))
            .shadow(12.0, 30.0, black(0.45))
            .transition(fade())
            .on_press(|s: &mut crate::State, tx: &mut rune::Tx| {
                tx.instant();
                crate::playback::skip_prompt(s);
            })
            .child(text(label).font(SKIP).color(black(1.0)).a11y_hidden())
            .child(el().h(22.0).px(7.0).center().radius(5.0).fill(black(0.1))
                .child(text("Return").font(TINY).color(black(0.72)).a11y_hidden()))
    }

    /// The Labs Up Next card: next episode thumbnail, "S2:E4 · Title", a countdown line and bar
    /// when autoplay is on, and Play now / Keep watching buttons. A small translucent card in
    /// the player's bottom-right corner above the control bar. Focus lands on Play now when the
    /// card mounts; Escape is Keep watching too.
    pub fn up_next_card(s: &crate::State, skip: &Skip, next: &QueueEp, ui: &Ui) -> El {
        let now = Instant::now();
        let countdown = skip.countdown(now);
        let ep = match (next.season, next.number) {
            (Some(a), Some(b)) => format!("S{a}:E{b}"),
            (None, Some(b)) => format!("E{b}"),
            _ => String::new(),
        };
        let title_line = if ep.is_empty() { next.title.clone() } else { format!("{ep} · {}", next.title) };
        let label = match countdown {
            Some((_, left)) => format!("Up next: {title_line}. Next episode in {left} seconds."),
            None => format!("Up next: {title_line}."),
        };
        let thumb = el().w(96.0).h(54.0).radius(6.0).clip_rounded(6.0).fill(white(0.08)).center().a11y_hidden();
        // The queue preloads the next episode's still at 120 pt on desktop and 240 pt on the web;
        // try both so the card finds an image whichever edition fetched it.
        let still = [s.still_url_w(next.still.as_ref(), 120.0), s.still_url(next.still.as_ref())]
            .into_iter().flatten()
            .find_map(|u| s.images.get(&u))
            .filter(|i| i.is_ready());
        let thumb = match still {
            Some(img) => thumb.child(el().w_full().h_full().pixels_fit(img.pixels(), SurfaceFit::Fill)),
            None => thumb.child(icon(&ic::PLAY, 20.0).color(white(0.35)).a11y_hidden()),
        };
        let accent = ui.accent();
        let card_in = if ui.reduced {
            fade()
        } else {
            Transition::opacity().combined(Transition::scale(0.96))
                .springs(SpringPair::new(Spring::new(0.2, 0.0), Spring::new(0.16, 0.0)))
        };
        let mut card = col().key("player/upnext").role("group").label(label)
            .pin(None, None, Some(24.0), Some(118.0)).w(UP_NEXT_W)
            .radius(12.0).clip_rounded(12.0)
            .backdrop_blur(20.0).fill(Color::srgb(0x161616).alpha(0.78))
            .border_gradient(1.0, white(0.16), white(0.03))
            .shadow(14.0, 36.0, black(0.5))
            .transition(card_in)
            .on_mount(|_: &mut crate::State, tx: &mut rune::Tx| {
                let ring = tx.focus_visible();
                tx.focus_when_shown("player/upnext/play", ring);
            })
            .child(row().w_full().padding(10.0).gap(10.0).items_center()
                .child(thumb)
                .child(col().gap(3.0).grow(1.0).min_w(0.0)
                    .child(text("Up next").font(UP_META).color(white(0.6)).a11y_hidden())
                    .child(text(title_line).font(UP_TITLE).color(white(1.0)).wrap().max_lines(2).a11y_hidden())));
        if let Some((frac, left)) = countdown {
            card = card.child(col().w_full().gap(6.0).px(10.0).pb(2.0)
                .child(text(format!("Next episode in {left}s")).font(UP_SMALL).color(white(0.75)).a11y_hidden())
                .child(el().w_full().h(2.0).radius(1.0).fill(white(0.16))
                    .child(el().h_full().w_frac(frac as f32).radius(1.0).fill(accent))));
        }
        card.child(row().w_full().px(10.0).pt(8.0).pb(10.0).gap(6.0).items_center()
            .child(up_next_button("player/upnext/play", "Play now", "Play the next episode now", true, accent,
                |s: &mut crate::State, tx: &mut rune::Tx| {
                    tx.instant();
                    crate::playback::play_next(s);
                    tx.focus_when_shown("player/play", false);
                }))
            .child(el().grow(1.0))
            .child(up_next_button("player/upnext/keep", "Keep watching", "Dismiss and keep watching this episode", false, accent,
                |s: &mut crate::State, tx: &mut rune::Tx| {
                    tx.animated();
                    crate::playback::keep_watching(s);
                    tx.focus_when_shown("player/play", false);
                })))
    }

    fn up_next_button(
        key: &str, label: &str, help: &str, primary: bool, accent: Color,
        press: impl Fn(&mut crate::State, &mut rune::Tx) + 'static,
    ) -> El {
        let (fill, ink) = if primary { (accent, Color::srgb(0xffffff)) } else { (white(0.14), white(1.0)) };
        row().key(key).role("button").label(label).help(help).focusable(true).press_on_return().h(28.0).px(12.0)
            .center().radius(6.0).cursor(Cursor::Pointer).fill(fill)
            .hover_fill(if primary { accent.alpha(0.85) } else { white(0.22) })
            .press_fill(if primary { accent.alpha(0.75) } else { white(0.3) })
            .on_press(press)
            .child(text(label).font(UP_BUTTON).color(ink).a11y_hidden())
    }

    /// The recap/preview auto-skip countdown chip: "Skipping recap in 3…" with a Cancel action.
    fn auto_skip_chip(kind: super::Kind, left: u32) -> El {
        let noun = kind.noun();
        let label = format!("Skipping {noun} in {left}…");
        let a11y = format!("Skipping {noun} in {left} seconds. Press Cancel to keep {noun}s for this show.");
        row().key("player/recap-skip").role("status").label(a11y)
            .pin(None, None, Some(24.0), Some(118.0))
            .h(44.0).px(18.0).gap(12.0).items_center().radius(8.0)
            .fill(white(0.95)).shadow(12.0, 30.0, black(0.45))
            .transition(fade())
            .child(text(label).font(TEXT).color(black(1.0)).a11y_hidden())
            .child(row().key("player/recap-cancel").role("button")
                .label(format!("Cancel, don't auto-skip {noun}s for this show"))
                .help(format!("Keep {noun}s for this show; show the Skip button instead"))
                .focusable(true).press_on_return()
                .h(26.0).px(9.0).center().radius(5.0).cursor(Cursor::Pointer)
                .fill(black(0.1)).hover_fill(black(0.18)).press_fill(black(0.28))
                .on_press(|s: &mut crate::State, tx: &mut rune::Tx| {
                    tx.instant();
                    crate::playback::cancel_recap_auto(s);
                    if tx.focused() == Some("player/recap-cancel") {
                        tx.focus_when_shown("player/skip", false);
                    }
                })
                .child(text("Cancel").font(TINY).color(black(0.78)).a11y_hidden()))
    }

    fn next_card(s: &crate::State, skip: &Skip, next: &QueueEp, now: Instant, ui: &Ui) -> El {
        let (frac, left) = skip.countdown(now).unwrap_or((0.0, 0));
        let ep = match (next.season, next.number) {
            (Some(a), Some(b)) => format!("S{a}:E{b}"),
            (None, Some(b)) => format!("E{b}"),
            _ => String::new(),
        };
        let thumb = el().w(128.0).h(72.0).radius(6.0).clip_rounded(6.0).fill(white(0.08)).center();
        let thumb = match s.still_url(next.still.as_ref()).and_then(|u| s.images.get(&u)).filter(|i| i.is_ready()) {
            Some(img) => thumb.child(el().w_full().h_full().pixels_fit(img.pixels(), SurfaceFit::Fill)),
            None => thumb.child(icon(&ic::PLAY, 20.0).color(white(0.35)).a11y_hidden()),
        };
        let meta = if ep.is_empty() { "Next Episode".to_string() } else { format!("Next Episode · {ep}") };
        let accent = ui.accent();
        let card = col().key("player/next-card").role("status")
            .label(format!("Next episode: {}. Playing in {left} seconds", next.title))
            .pin(None, None, Some(24.0), Some(118.0)).w(372.0)
            .radius(12.0).clip_rounded(12.0).fill(Color::srgb(0x161616).alpha(0.95))
            .border(1.0, white(0.14)).shadow(16.0, 40.0, black(0.5))
            .transition(fade())
            .child(row().w_full().padding(12.0).gap(12.0).items_center().cursor(Cursor::Pointer)
                .on_press(|s: &mut crate::State, tx: &mut rune::Tx| {
                    tx.instant();
                    crate::playback::play_next(s);
                })
                .child(thumb)
                .child(col().gap(3.0).grow(1.0).min_w(0.0)
                    .child(text(meta).font(TINY).color(white(0.62)).truncate())
                    .child(text(next.title.as_str()).font(TEXT).color(white(1.0)).wrap().max_lines(2))
                    .child(text(format!("Playing in {left}s")).font(SMALL).color(white(0.78)))))
            .child(el().w_full().h(3.0).fill(white(0.16))
                .child(el().h_full().w_frac(frac as f32).fill(accent)))
            .child(row().w_full().padding(10.0).gap(8.0).items_center()
                .child(pill("player/next-play", "Play now", true, ui.accent())
                    .on_press(|s: &mut crate::State, tx: &mut rune::Tx| {
                        tx.instant();
                        crate::playback::play_next(s);
                    }))
                .child(el().grow(1.0))
                .child(ghost("player/next-credits", "Watch credits")
                    .on_press(|s: &mut crate::State, tx: &mut rune::Tx| {
                        tx.instant();
                        crate::playback::dismiss_credits(s);
                    })));
        card
    }

    fn pill(key: &str, label: &str, primary: bool, accent: Color) -> El {
        let (fill, ink) = if primary { (accent, Color::srgb(0xffffff)) } else { (white(0.14), white(1.0)) };
        row().key(key).role("button").label(label).help(label).focusable(true).h(32.0).px(14.0)
            .center().radius(7.0).cursor(Cursor::Pointer).fill(fill).hover_fill(white(0.22)).press_fill(white(0.3))
            .child(text(label).font(LABEL).color(ink).a11y_hidden())
    }

    fn ghost(key: &str, label: &str) -> El {
        row().key(key).role("button").label(label).help(label).focusable(true).h(32.0).px(12.0)
            .center().radius(7.0).cursor(Cursor::Pointer).hover_fill(white(0.12)).press_fill(white(0.2))
            .child(text(label).font(LABEL).color(white(0.88)).a11y_hidden())
    }

}
