//! The app's one in-app overlay menu: a themed surface on a window-sized scrim, built from
//! `popover`'s helpers and shared by card menus, the downloads controls and the player's
//! subtitle/settings menus. It opens at a pointer point or against a trigger element, grows in on
//! the app's popup spring, follows the pointer and the arrow keys, opens submenus beside their
//! row, picks with Return, and closes on Escape or a press outside.
//!
//! State holds the menu's rows and which action set they belong to; this module draws them and
//! maps a picked id back to that action (in `choose`).

use crate::card_menu::Target;
use crate::popover::{self, Anchor, Item, Menu};
use crate::view::Ui;
use crate::State;
use rune::{Align, El, Key, KeyEvent, Side, Transition, Tx, Vec2, col};

const ROOT: &str = "menu/0";
const SCRIM: &str = "menu/scrim";

/// What the open menu's rows act on. Picking an id dispatches through this.
pub enum Action {
    /// A card or episode row's context menu.
    Card(Target),
    /// The player's subtitle track picker.
    Subs,
    /// The player's settings (speed, audio, skips, subtitle size and position).
    Settings,
    /// A download that is queued, downloading, paused, failed or done.
    Download { id: String, name: String },
    /// Every download of a season (only Delete).
    Season { ids: Vec<String>, name: String },
}

/// The open menu: its model and what its rows act on.
pub struct Open {
    pub menu: Menu,
    pub action: Action,
}

/// Opens `menu`, whose picks go through `action`. Context menus mount fully formed in the press's
/// frame: only the colour motion is set up for an animated popover.
pub fn open(s: &mut State, menu: Menu, action: Action, tx: &mut Tx) {
    let animate = menu.animate;
    s.menu = Some(Open { menu, action });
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

/// A panel's height: its rows and the hairlines between groups, inside the surface's inset.
fn height(rows: &[Item]) -> f32 {
    let breaks = rows.windows(2).filter(|w| w[0].group != w[1].group).count();
    popover::INSET * 2.0 + rows.len() as f32 * popover::ROW_H + breaks as f32 * (popover::INSET * 2.0 + 1.0)
}

enum Act { Step(i64), Open(usize), Back, Choose, Close }

pub fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(st) = s.menu.as_ref() else { return false };
    let depth = st.menu.path.len();
    let rows = panel(&st.menu, depth).to_vec();
    let len = rows.len();
    let lit = st.menu.lit.filter(|i| *i < len);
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
        Act::Choose => {
            let Some(i) = lit else { return false };
            let Some(id) = rows.get(i).map(|r| r.id.clone()) else { return false };
            choose(s, &id, tx);
        }
        Act::Close => close(s, tx),
    }
    true
}

/// Closes the menu and runs the picked row's action. The close lands at once (an instant commit)
/// so the menu never lingers; an action that also moves something on the page re-asks for an
/// animated commit from inside `pick`, which wins as the handler's last word.
fn choose(s: &mut State, id: &str, tx: &mut Tx) {
    let Some(open) = s.menu.take() else { return };
    popover::closing(tx);
    return_focus(tx, &open.menu.anchor);
    match open.action {
        Action::Card(t) => crate::card_menu::pick(s, &t, id, tx),
        Action::Subs => { crate::playback::set_track(s, "sid", id); crate::playback::poke(s); }
        Action::Settings => { crate::player_view::settings_pick(s, id); crate::playback::poke(s); }
        Action::Download { id: dl_id, name } => match id {
            "pause" => crate::downloads::pause(s, &dl_id),
            "resume" => crate::downloads::resume(s, &dl_id),
            "delete" => crate::downloads::ask_delete(s, vec![dl_id], name),
            _ => {}
        },
        Action::Season { ids, name } => if id == "delete" { crate::downloads::ask_delete(s, ids, name) },
    }
}

/// Draws the open menu (scrim, root panel and any submenu panels) into the overlay layer.
pub fn render(s: &State, ui: &Ui, layer: &mut Vec<El>) {
    let Some(open) = &s.menu else { return };
    let menu = &open.menu;
    let t = &ui.t;
    if menu.rows.is_empty() { return; }

    // The root, then each submenu the path opened.
    let mut panels: Vec<Vec<Item>> = vec![menu.rows.clone()];
    for &i in &menu.path {
        let next = panels.last().and_then(|p| p.get(i)).filter(|r| !r.submenu.is_empty()).map(|r| r.submenu.clone());
        match next { Some(rows) => panels.push(rows), None => break }
    }
    let depth = panels.len() - 1;

    // Where the root opens: clamped to the window at a pointer point, or against a trigger.
    let point = match &menu.anchor {
        Anchor::Point(at) => {
            let w = menu.width;
            let h = height(&panels[0]);
            Some(Vec2::new(at.x.clamp(8.0, (ui.w - w - 8.0).max(8.0)), at.y.clamp(8.0, (ui.h - h - 8.0).max(8.0))))
        }
        Anchor::Element { .. } => None,
    };

    layer.push(popover::scrim(SCRIM, close));

    for (p, rows) in panels.iter().enumerate() {
        let mut body = col().w_full();
        for (i, item) in rows.iter().enumerate() {
            if i > 0 && rows[i - 1].group != item.group { body = body.child(popover::divider(t)); }
            let ink = if item.danger { ui.danger() } else { t.text };
            let has_sub = !item.submenu.is_empty();
            let id = item.id.clone();
            let key = format!("menu/{p}/row/{i}");
            let mut line = popover::Line::new(&item.label).checked(item.checked).submenu(has_sub);
            if let Some(g) = item.glyph { line = line.lead(popover::glyph(g, item.tint.unwrap_or(ink))); }
            // Lit: the pointer/keyboard choice in the deepest panel, or a row on the open-submenu
            // path (so the parent stays highlighted while its submenu shows).
            let lit = (p == depth && menu.lit == Some(i)) || menu.path.get(p) == Some(&i);
            let mut row = popover::line(t, key, line, lit,
                item.danger.then_some(ui.danger()),
                move |s: &mut State, inside| {
                    let Some(st) = s.menu.as_mut() else { return };
                    if st.menu.path.len() < p { return; }
                    if inside {
                        st.menu.path.truncate(p);
                        if has_sub {
                            st.menu.path.push(i);
                            st.menu.lit = None;
                        } else {
                            st.menu.lit = Some(i);
                        }
                    } else if st.menu.lit == Some(i) && st.menu.path.len() <= p {
                        st.menu.lit = None;
                    }
                },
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
            // A submenu opens as the pointer rests on its row, not while passing over it.
            if has_sub { row = row.hover_delays(std::time::Duration::from_millis(120), std::time::Duration::ZERO); }
            body = body.child(row);
        }

        // A right-click menu mounts fully formed; an animated popover grows out of its anchor on
        // the shared spring. Reduce Motion also places them at once, with no movement.
        let animate = menu.animate && !ui.reduced;
        let anchored = |surface: El, key: &str, side: Side, align: Align, gap: f32| {
            if animate { popover::place(surface, key, side, align, gap) }
            else { surface.anchored_fit(key.to_owned(), side, align, gap).anchored_round() }
        };
        let surface = popover::surface::<State>(&ui.k, t, &format!("menu/{p}"), &menu.label, menu.width).child(body);
        // An instant menu carries no presence motion, so it is gone in the frame it closes even
        // when a pick animates the page behind it (a card leaving a Home row, say) in the same
        // commit; the default 0.24 s fade would otherwise leave it hanging over that motion.
        let surface = if animate { surface } else { surface.transition(Transition::none()) };
        let surface = if p == 0 {
            let surface = surface.focusable(true).on_key(on_key).on_escape(close);
            match (&menu.anchor, point) {
                (Anchor::Element { key, side, align }, _) => anchored(surface, key, *side, *align, 6.0),
                (_, Some(at)) if !animate => surface.absolute(at.x, at.y),
                (_, Some(at)) => surface.absolute(at.x, at.y).transition(crate::view::pop_transition()),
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
