//! The app's one in-app overlay menu: a themed surface on a window-sized scrim, built from
//! `popover`'s helpers and shared by card menus, the downloads controls and the player's
//! subtitle/settings menus. It opens at a pointer point or against a trigger element, grows in on
//! the app's popup spring, follows the pointer and the arrow keys, opens submenus beside their
//! row, picks with Return, and closes on Escape or a press outside.
//!
//! Rows highlight in the pointer's wake on a paint-only hover track (a short colour move, no view
//! commit), and a submenu opens in the same frame the pointer reaches its row: one commit, no
//! hover-intent wait, so the panels are instant and the interaction stays light.
//!
//! State holds the menu's rows and which action set they belong to; this module draws them and
//! maps a picked id back to that action (in `choose`).

use crate::card_menu::Target;
use crate::popover::{self, Anchor, Item, Menu};
use crate::view::Ui;
use crate::State;
use rune::{Align, El, Key, KeyEvent, Side, Spring, Transition, Tx, Vec2, col, row};

const ROOT: &str = "menu/0";
const SCRIM: &str = "menu/scrim";
/// The row highlight's curve: a short, bounce-free colour move, set by paint only. Menus
/// themselves stay instant.
const HOVER: Spring = Spring::new(0.12, 0.0);

/// What the open menu's rows act on. Picking an id dispatches through this.
pub enum Action {
    /// A card or episode row's context menu.
    Card(Target),
    /// A card on a collection page, which also offers "Remove from collection".
    CardIn(Target, crate::card_menu::Place),
    /// A context menu for the current multi-selection.
    Selection(Vec<Target>),
    /// The player's subtitle track picker.
    Subs,
    /// The player's settings (speed, audio, skips, subtitle size and position).
    Settings,
    /// A collection/playlist card or detail "…" menu (Rename / Delete / Open).
    ListCard { kind: crate::media_lists::Kind, id: String, name: String },
    /// The sort picker on a Collections/Playlists "See all" page.
    ListSort { kind: crate::media_lists::Kind },
    /// A download that is queued, downloading, paused, failed or done.
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    Download { id: String, name: String },
    /// Every download of a season (only Delete).
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    Season { ids: Vec<String>, name: String },
    /// Smart Downloads settings (global when `series` is None, else one show's rule).
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    Smart { series: Option<String> },
    /// A server card's "…" menu on the Servers page (Rename / Remove).
    Server { url: String },
    /// A select control on the Settings screen (quality, skip lengths, subtitle style).
    SettingsPick,
    /// A genre/studio page's sort or watched menu.
    Hub,
}

/// The open menu: its model and what its rows act on.
pub struct Open {
    pub menu: Menu,
    pub action: Action,
    /// The card instance whose right-click menu opened it (selection scope + item id), so that
    /// card can draw the neutral menu-target outline while its menu is open.
    pub target_card: Option<(String, String)>,
}

/// Opens `menu`, whose picks go through `action`. Context menus mount fully formed in the press's
/// frame: only the colour motion is set up for an animated popover.
pub fn open(s: &mut State, menu: Menu, action: Action, tx: &mut Tx) {
    let animate = menu.animate;
    s.menu = Some(Open { menu, action, target_card: None });
    if animate { popover::opening(tx); } else { tx.instant(); }
    tx.focus_when_shown(ROOT, false);
}

/// Gives focus back to a menu's trigger, when it opened against one.
fn return_focus(tx: &mut Tx, anchor: &Anchor) {
    if let Anchor::Element { key, .. } = anchor { tx.return_focus(key.as_str(), false); }
}

pub fn close(s: &mut State, tx: &mut Tx) {
    let anchor = s.menu.as_ref().map(|m| m.menu.anchor.clone());
    s.menu = None;
    crate::subtitle_search::close(s);
    popover::closing(tx);
    if let Some(anchor) = anchor { return_focus(tx, &anchor); }
}

/// The rows of the panel `depth` levels deep, following the open-submenu path.
fn panel(menu: &Menu, depth: usize) -> &[Item] {
    let mut rows: &[Item] = &menu.rows;
    for &i in menu.path.iter().take(depth) {
        match rows.get(i) {
            Some(r) if !r.submenu.is_empty() => rows = &r.submenu,
            _ => break,
        }
    }
    rows
}

/// The open panels' rows, the root first, borrowed from the menu model: drawing a menu never
/// copies its rows (or their submenus) into fresh allocations.
fn panels(menu: &Menu) -> Vec<&[Item]> {
    let mut out: Vec<&[Item]> = Vec::with_capacity(menu.path.len() + 1);
    out.push(&menu.rows);
    for &i in &menu.path {
        let next = out.last().and_then(|rows| rows.get(i)).filter(|r| !r.submenu.is_empty()).map(|r| &r.submenu[..]);
        match next {
            Some(rows) => out.push(rows),
            None => break,
        }
    }
    out
}

/// A panel's height: its rows and the hairlines between groups, inside the surface's inset.
fn height(rows: &[Item]) -> f32 {
    let breaks = rows.windows(2).filter(|w| w[0].group != w[1].group).count();
    popover::INSET * 2.0 + rows.len() as f32 * popover::ROW_H + breaks as f32 * popover::SEP_H
}

enum Act { Step(i64), Open(usize), Back, Choose, Close }

pub fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(st) = s.menu.as_ref() else { return false };
    let depth = st.menu.path.len();
    let rows = panel(&st.menu, depth);
    let len = rows.len();
    // The keys' own choice, else the row the pointer rests on: a hover never has to set `lit`
    // (and rebuild the menu) for Return to pick the row under the pointer.
    let lit = st.menu.lit.filter(|i| *i < len)
        .or_else(|| (0..len).find(|&i| tx.is_hovered(&format!("menu/{depth}/row/{i}"))));
    let plain = !ev.mods.alt && !ev.mods.cmd && !ev.mods.shift;
    let submenu_at = |i: Option<usize>| i.filter(|i| *i < len && !rows[*i].submenu.is_empty());

    let act = match &ev.key {
        Key::Down if plain => Some(Act::Step(1)),
        Key::Up if plain => Some(Act::Step(-1)),
        Key::Left if plain && depth > 0 => Some(Act::Back),
        Key::Right if plain => submenu_at(lit).map(Act::Open),
        Key::Enter => Some(match submenu_at(lit) { Some(i) => Act::Open(i), None => Act::Choose }),
        Key::Text(t) if t == " " => Some(match submenu_at(lit) { Some(i) => Act::Open(i), None => Act::Choose }),
        Key::Escape => Some(if depth > 0 { Act::Back } else { Act::Close }),
        Key::Tab => Some(Act::Close),
        _ => None,
    };
    let Some(act) = act else {
        // Keep unhandled plain keys from leaking to the page under the menu (in the player, an
        // arrow would otherwise seek or Enter-less shortcuts would fire). Command shortcuts
        // still pass through.
        return plain;
    };
    // The actions below change the menu, so the borrowed rows give up the one id a pick needs.
    let picked = if matches!(act, Act::Choose) {
        let Some(id) = lit.and_then(|i| rows.get(i)).map(|r| r.id.clone()) else { return false };
        Some(id)
    } else {
        None
    };

    match act {
        Act::Step(step) => {
            tx.instant();
            if let Some(st) = s.menu.as_mut() { st.menu.lit = Some(popover::cycle(len, lit, step)); }
        }
        Act::Open(i) => {
            tx.instant();
            if let Some(st) = s.menu.as_mut() {
                st.menu.path.truncate(depth);
                st.menu.path.push(i);
                st.menu.lit = None;
            }
        }
        Act::Back => {
            tx.instant();
            if let Some(st) = s.menu.as_mut() { st.menu.lit = st.menu.path.pop(); }
        }
        Act::Choose => if let Some(id) = picked { choose(s, &id, tx); },
        Act::Close => close(s, tx),
    }
    true
}

/// Closes the menu and runs the picked row's action. The close lands at once (an instant commit)
/// so the menu never lingers; an action that also moves something on the page re-asks for an
/// animated commit from inside `pick`, which wins as the handler's last word.
fn choose(s: &mut State, id: &str, tx: &mut Tx) {
    // "Search online…" opens the Labs subtitle-search sub-panel beside its menu row instead of
    // closing the menu.
    if id == "sub:search"
        && let Some(open) = &s.menu
        && matches!(open.action, Action::Settings)
    {
        #[cfg(not(target_os = "ios"))]
        {
            if crate::labs::enabled(s, crate::labs::Lab::SubtitleSearch) {
                crate::subtitle_search::open(s, tx);
            } else {
                close(s, tx);
            }
        }
        #[cfg(target_os = "ios")]
        close(s, tx);
        return;
    }
    let Some(open) = s.menu.take() else { return };
    popover::closing(tx);
    return_focus(tx, &open.menu.anchor);
    match open.action {
        Action::Card(t) => crate::card_menu::pick(s, &t, id, tx),
        Action::CardIn(t, place) => crate::card_menu::pick_in(s, &t, id, tx, Some(&place)),
        Action::Selection(targets) => { let _ = crate::selection::pick(s, &targets, id, tx); }
        Action::ListCard { kind, id: list_id, name } => crate::media_lists::menu_pick(s, kind, &list_id, &name, id, tx),
        Action::ListSort { kind } => crate::media_lists::sort_pick(s, kind, id),
        Action::Subs => {
            #[cfg(not(target_os = "ios"))]
            {
                crate::playback::set_track(s, "sid", id);
                crate::playback::poke(s);
            }
        }
        Action::Settings => {
            #[cfg(not(target_os = "ios"))]
            {
                crate::player_view::settings_pick(s, id);
                crate::playback::poke(s);
            }
        }
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        Action::Download { id: dl_id, name } => match id {
            "pause" => crate::downloads::pause(s, &dl_id),
            "resume" => crate::downloads::resume(s, &dl_id),
            "delete" => crate::downloads::ask_delete(s, vec![dl_id], name),
            _ => {}
        },
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        Action::Season { ids, name } => if id == "delete" { crate::downloads::ask_delete(s, ids, name) },
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        Action::Smart { series } => crate::smart_downloads::pick_menu(s, series.as_deref(), id),
        Action::Server { url } => crate::servers::pick_menu(s, &url, id, tx),
        Action::SettingsPick => crate::settings::pick_menu(s, id, tx),
        Action::Hub => crate::hubs::pick_menu(s, id, tx),
    }
}

/// Draws the open menu (scrim, root panel and any submenu panels) into the overlay layer.
pub fn render(s: &State, ui: &Ui, layer: &mut Vec<El>) {
    let Some(open) = &s.menu else { return };
    let menu = &open.menu;
    let t = &ui.t;
    if menu.rows.is_empty() { return; }

    // The root, then each submenu the path opened.
    let panels = panels(menu);
    let depth = panels.len() - 1;

    // Where the root opens: clamped to the window at a pointer point, or against a trigger.
    let root_w = popover::fit_width(panels[0], menu.width);
    let point = match &menu.anchor {
        Anchor::Point(at) => {
            let h = height(panels[0]) + if menu.header.is_some() { popover::HEADER_H } else { 0.0 };
            Some(Vec2::new(at.x.clamp(8.0, (ui.w - root_w - 8.0).max(8.0)), at.y.clamp(8.0, (ui.h - h - 8.0).max(8.0))))
        }
        Anchor::Element { .. } => None,
    };

    layer.push(popover::scrim(SCRIM, close));

    for (p, rows) in panels.iter().enumerate() {
        // A row needs a hover handler only when entering it changes what the menu shows: it opens
        // a submenu, or an older panel is showing and it must fold back to this one (or drop a
        // keyboard choice). A leaf row of the deepest panel is highlighted entirely by its own
        // paint-only hover track, so the pointer crossing it never commits.
        let folds = p < depth;
        let mut body = col().w_full();
        if p == 0 && let Some(header) = &menu.header {
            body = body.child(row().key("menu/header").w_full().h(popover::HEADER_H)
                .pl(popover::INSET + popover::ROW_PX).pr(popover::INSET + popover::ROW_PR).items_center()
                .child(rune::text(header.clone()).font(crate::view::SMALL).color(t.text_secondary).truncate()));
        }
        for (i, item) in rows.iter().enumerate() {
            if i > 0 && rows[i - 1].group != item.group { body = body.child(popover::divider(t)); }
            let ink = if item.danger { ui.danger() } else { popover::menu_text(t) };
            let has_sub = !item.submenu.is_empty();
            let id = item.id.clone();
            let key = format!("menu/{p}/row/{i}");
            let mut line = popover::Line::new(&item.label).checked(item.checked).submenu(has_sub);
            if let Some(g) = item.glyph { line = line.lead(popover::glyph(g, item.tint.unwrap_or(ink))); }
            if !ui.reduced { line = line.hover_spring(HOVER); }
            // Lit: the pointer/keyboard choice in the deepest panel, or a row on the open-submenu
            // path (so the parent stays highlighted while its submenu shows). The pointer's own
            // highlight is the row's hover fill, so it needs no state at all.
            let lit = (p == depth && menu.lit == Some(i)) || menu.path.get(p) == Some(&i);
            let mut row = popover::line(t, key, line, lit,
                item.danger.then_some(ui.danger()),
                move |s: &mut State, tx: &mut Tx| {
                    if has_sub {
                        if let Some(st) = s.menu.as_mut() {
                            st.menu.path.truncate(p);
                            st.menu.path.push(i);
                            st.menu.lit = None;
                        }
                        tx.instant();
                    } else {
                        choose(s, &id, tx);
                    }
                });
            if has_sub { row = row.expanded(menu.path.get(p) == Some(&i)); }
            // A submenu opens as soon as the pointer is on its row: one commit, no hover-intent
            // wait, so the row lights and the panel appears together.
            if has_sub || folds || menu.lit.is_some() {
                row = row.on_hover_change(move |s: &mut State, inside, tx: &mut Tx| {
                    let Some(st) = s.menu.as_mut() else { return };
                    let mut changed = false;
                    if inside {
                        if st.menu.path.len() > p {
                            st.menu.path.truncate(p);
                            changed = true;
                        }
                        if has_sub {
                            if st.menu.path.get(p) != Some(&i) {
                                st.menu.path.push(i);
                                changed = true;
                            }
                            if st.menu.lit.take().is_some() { changed = true; }
                        } else if st.menu.lit.is_some() && st.menu.lit != Some(i) {
                            // A key choice follows the pointer once there is one to move, so the
                            // two never show on different rows; without one the row's hover fill
                            // is the only highlight and nothing here has to run.
                            st.menu.lit = Some(i);
                            changed = true;
                        }
                    } else if st.menu.lit == Some(i) {
                        // Leaving keeps an open submenu open; it only drops a stale key choice.
                        st.menu.lit = None;
                        changed = true;
                    }
                    // A structural change lands at once (menus are instant); a hover that changes
                    // nothing stays paint-only, so the row's fill still animates without a rebuild.
                    if changed { tx.instant(); } else { tx.live_only(); }
                });
            }
            body = body.child(row);
        }

        // A right-click menu mounts fully formed; an animated popover grows out of its anchor on
        // the shared spring. Reduce Motion also places them at once, with no movement.
        let animate = menu.animate && !ui.reduced;
        let anchored = |surface: El, key: &str, side: Side, align: Align, gap: f32| {
            if animate { popover::place(surface, key, side, align, gap) }
            else { surface.anchored_fit(key.to_owned(), side, align, gap).anchored_round() }
        };
        let width = if p == 0 { root_w } else { popover::fit_width(rows, menu.width) };
        let mut surface = popover::surface::<State>(&ui.k, t, &format!("menu/{p}"), &menu.label, width).child(body);
        if p == 0 && let Some(i) = menu.lit && i < rows.len() {
            // The menu surface holds keyboard focus; point assistive technology at the lit row.
            surface = surface.active_descendant(format!("menu/{depth}/row/{i}"));
        }
        // An instant menu carries no presence motion, so it is gone in the frame it closes even
        // when a pick animates the page behind it (a card leaving a Home row, say) in the same
        // commit; the default 0.24 s fade would otherwise leave it hanging over that motion.
        let surface = if animate { surface } else { surface.transition(Transition::none()) };
        let surface = if p == 0 {
            let surface = surface.focusable(true).on_key(on_key).on_escape(close);
            match (&menu.anchor, point) {
                (Anchor::Element { key, side, align }, _) => anchored(surface, key, *side, *align, popover::TOOLBAR_GAP),
                (_, Some(at)) if !animate => surface.absolute(at.x, at.y),
                (_, Some(at)) => surface.absolute(at.x, at.y).transition(crate::view::pop_transition(ui)),
                _ => surface,
            }
        } else {
            // A submenu sits beside the row that opened it; `anchored_fit` flips it if the
            // window's edge is near.
            let parent = menu.path.get(p - 1).copied().unwrap_or(0);
            anchored(surface, &format!("menu/{}/row/{parent}", p - 1), Side::Right, Align::Start, 2.0)
        };
        layer.push(surface);
    }
}
