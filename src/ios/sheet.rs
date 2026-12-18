//! Bottom sheets: the phone answer to the desktop's popovers. Item actions, the profile
//! switcher, the server picker and the server forms all present here, inset from the edges over
//! a dimming scrim, with 56 pt rows and a Cancel row.

use super::ui::{self, BODY, CAPTION, SMALL};
use super::{Sheet, Tab};
use crate::icons;
use crate::{Screen, State};
use rune::{col, el, icon, row, text, El, ScrollSpec, TextStyle, Transition};

fn sheet_transition(u: &ui::Frame) -> Transition {
    if u.reduced {
        Transition::opacity()
    } else {
        Transition::offset(0.0, 24.0).combined(Transition::opacity())
    }
}

/// The sheet layer: mounted only while a sheet is open, so a closed sheet never sits over the
/// tab bar. The card itself slides up on the shared spring when it appears.
pub fn layer(s: &State, u: &ui::Frame) -> El {
    let Some(sheet) = s.ios.sheet.clone() else { return el() };
    let mut root = el().key("ios/sheets").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .role("presentation")
        .on_escape(|s: &mut State, _: &mut rune::Tx| s.ios.sheet = None);
    let scrim = el().key("ios/sheet/scrim").role("presentation").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(rune::Color::srgb(0).alpha(if u.dark { 0.5 } else { 0.25 }))
        .transition(ui::fade())
        .on_background_press(|s: &mut State, _: &mut rune::Tx| s.ios.sheet = None);
    let card = sheet_card(s, u, sheet);
    root = root.child(scrim).child(
        el().pin(Some(8.0 + u.left), None, Some(8.0 + u.right), Some(8.0 + u.bottom.max(u.keyboard)))
            .child(card.w_full().radius(16.0).clip_rounded(16.0).fill(u.t.card)
                .border(1.0, u.t.card_border)
                .shadow(24.0, 40.0, u.t.shadow)
                .on_background_press(|_: &mut State, _: &mut rune::Tx| {})
                .transition(sheet_transition(u)))
    );
    root
}

fn handle(u: &ui::Frame) -> El {
    el().w_full().h(18.0).center().child(el().size(36.0, 4.0).radius(2.0).fill(u.t.control_off))
}

fn title(u: &ui::Frame, label: &str, subtitle: Option<&str>) -> El {
    col().w_full().px(18.0).pt(2.0).pb(8.0).gap(3.0)
        .child(text(label).font(TextStyle::new(19.0, 650.0)).color(u.t.text).truncate())
        .children(subtitle.map(|s| text(s).font(SMALL).color(u.t.text_secondary).max_lines(2).wrap()))
}

fn cancel(u: &ui::Frame) -> El {
    el().key("ios/sheet/cancel").w_full().h(56.0).center()
        .role("button").label("Cancel").focusable(true)
        .on_press(|s: &mut State| s.ios.sheet = None)
        .child(text("Cancel").font(BODY).color(u.t.text))
}

fn sheet_card(s: &State, u: &ui::Frame, sheet: Sheet) -> El {
    let mut card = col().key("ios/sheet").w_full().gap(0.0).child(handle(u));
    card = match sheet {
        Sheet::Actions(t) => single_actions(s, u, t, card),
        Sheet::DetailActions(t) => detail_actions(s, u, t, card),
        Sheet::Bulk(ts) => bulk_actions(s, u, &ts, card),
        Sheet::Account => account(s, u, card),
        Sheet::Servers => servers(s, u, card),
        Sheet::AddServer => add_server(s, u, card),
        Sheet::RenameServer(url) => rename_server(s, u, &url, card),
        Sheet::RemoveServer(url) => remove_server(s, u, &url, card),
    };
    card.child(ui::separator(u)).child(cancel(u))
}

fn single_actions(s: &State, u: &ui::Frame, t: crate::card_menu::Target, mut card: El) -> El {
    let place = if t.episode_ref().is_some() { crate::card_menu::Place::Episode } else { crate::card_menu::Place::Card(false) };
    let rows = crate::card_menu::menu_rows(s, &t, place);
    card = card.child(title(u, &t.name(), Some(if t.kind.is_empty() { "Item" } else { t.kind.as_str() })));
    let mut list = col().w_full().max_h(u.h * 0.56).scroll(ScrollSpec::default()).scroll_margin(4.0);
    for row in rows {
        let id = row.id.clone();
        let target = t.clone();
        let r = ui::action_row(u, &format!("ios/action/{}", row.id), &row.label, row.glyph, row.danger)
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                s.ios.sheet = None;
                crate::card_menu::pick(s, &target, &id, tx);
            });
        list = list.child(r).child(ui::separator(u));
    }
    card.child(list)
}

fn detail_actions(s: &State, u: &ui::Frame, t: crate::card_menu::Target, mut card: El) -> El {
    let rows = crate::card_menu::menu_rows(s, &t, crate::card_menu::Place::Detail);
    card = card.child(title(u, &t.name(), Some(if t.kind.is_empty() { "Item" } else { t.kind.as_str() })));
    let mut list = col().w_full().max_h(u.h * 0.56).scroll(ScrollSpec::default()).scroll_margin(4.0);
    for row in rows {
        let id = row.id.clone();
        let target = t.clone();
        let r = ui::action_row(u, &format!("ios/action/{}", row.id), &row.label, row.glyph, row.danger)
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                s.ios.sheet = None;
                crate::card_menu::pick(s, &target, &id, tx);
            });
        list = list.child(r).child(ui::separator(u));
    }
    card.child(list)
}

fn bulk_actions(s: &State, u: &ui::Frame, targets: &[crate::card_menu::Target], mut card: El) -> El {
    let rows = crate::selection::menu_rows_for_selection(s, targets);
    let n = targets.len();
    let subtitle = if n == 1 { "1 item".to_string() } else { format!("{n} items") };
    card = card.child(title(u, &subtitle, None));
    let mut list = col().w_full().max_h(u.h * 0.56).scroll(ScrollSpec::default()).scroll_margin(4.0);
    for row in rows {
        let id = row.id.clone();
        let ts = targets.to_vec();
        let r = ui::action_row(u, &format!("ios/action/{}", row.id), &row.label, row.glyph, row.danger)
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                s.ios.sheet = None;
                let _ = crate::selection::pick(s, &ts, &id, tx);
            });
        list = list.child(r).child(ui::separator(u));
    }
    card.child(list)
}

fn account(s: &State, u: &ui::Frame, mut card: El) -> El {
    card = card.child(title(u, "Account", None));
    for p in s.profiles.list() {
        let current = s.profiles.active() == Some(p.user_id.as_str());
        let id = p.user_id.clone();
        card = card.child(
            row().key(format!("ios/sheet/profile/{}", p.user_id)).w_full().min_h(60.0).px(18.0).gap(12.0).items_center()
                .role("button").label(p.name.as_str()).focusable(true)
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    s.ios.sheet = None;
                    s.ios.tab = Tab::Home;
                    s.ios.details.clear();
                    crate::profiles::switch(s, &id, Some(tx));
                    crate::open_tab(s, crate::Tab::Home);
                })
                .child(ui::avatar(s, u, p, 36.0))
                .child(text(p.name.as_str()).font(BODY).color(u.t.text).grow(1.0).truncate())
                .children(current.then(|| icon(&icons::CHECK, 18.0).color(u.accent()).a11y_hidden()))
                .child(text("›").font(TextStyle::new(20.0, 400.0)).color(u.t.text_secondary)),
        );
    }
    card = card
        .child(ui::separator(u))
        .child(ui::list_row(u, "ios/sheet/manage", "Manage Profiles", Some("›"), false)
            .on_press(|s: &mut State| {
                s.ios.sheet = None;
                crate::profiles::manage(s, None);
            }))
        .child(ui::separator(u))
        .child(ui::list_row(u, "ios/sheet/add-profile", "Add Profile", None, false)
            .on_press(|s: &mut State| {
                s.ios.sheet = None;
                crate::profiles::add(s, None);
            }))
        .child(ui::separator(u))
        .child(ui::list_row(u, "ios/sheet/servers", "Servers", Some("›"), false)
            .on_press(|s: &mut State| {
                s.ios.sheet = None;
                crate::servers::open_manage(s);
            }))
        .child(ui::separator(u))
        .child(ui::list_row(u, "ios/sheet/signout", "Sign Out", None, true)
            .on_press(|s: &mut State| {
                s.ios.sheet = None;
                s.ios.details.clear();
                crate::sign_out(s);
            }))
    .child(el().h(6.0));
    card
}

fn servers(s: &State, u: &ui::Frame, mut card: El) -> El {
    card = card.child(title(u, "Servers", None));
    for (i, server) in s.profiles.servers.iter().enumerate() {
        let id = server.url.clone();
        let current = s.profiles.current.as_deref() == Some(id.as_str());
        card = card.child(
            row().key(format!("ios/sheet/server/{i}")).w_full().min_h(60.0).px(18.0).gap(10.0).items_center()
                .role("button").label(server.name.as_str()).focusable(true)
                .on_press(move |s: &mut State| {
                    s.ios.sheet = None;
                    s.ios.tab = Tab::Home;
                    s.ios.details.clear();
                    crate::profiles::switch_server(s, &id, None);
                })
                .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
                    .child(text(server.name.as_str()).font(BODY).color(u.t.text).truncate())
                    .child(text(server.url.as_str()).font(CAPTION).color(u.t.text_secondary).truncate()))
                .children(current.then(|| icon(&icons::CHECK, 18.0).color(u.accent()).a11y_hidden())),
        );
    }
    card = card
        .child(ui::separator(u))
        .child(ui::list_row(u, "ios/sheet/manage-servers", "Manage Servers…", Some("›"), false)
            .on_press(|s: &mut State| {
                s.ios.sheet = None;
                crate::servers::open_manage(s);
            }))
        .child(ui::separator(u))
        .child(ui::list_row(u, "ios/sheet/add-server", "Add Server…", None, false)
            .on_press(|s: &mut State| {
                s.servers.add = rune::TextEdit::new("");
                s.servers.error = None;
                s.ios.sheet = Some(Sheet::AddServer);
            }))
    .child(el().h(6.0));
    card
}

fn add_server(s: &State, u: &ui::Frame, mut card: El) -> El {
    card = card.child(title(u, "Add Server", Some("The address of your Jellyfin server, including the port.")))
        .child(el().w_full().px(18.0).child(ui::field(&s.servers.add, "http://192.168.1.10:8096", false)
            .on_edit(|s: &mut State| &mut s.servers.add)
            .on_submit(|s: &mut State, _| crate::servers::add_begin(s))))
        .child(el().w_full().px(18.0).pt(12.0)
            .child(ui::primary(u, "ios/sheet/add/connect", if s.servers.busy { "Connecting…" } else { "Continue" }, !s.servers.busy && !s.servers.add.text.trim().is_empty())
                .on_press(|s: &mut State| {
                    crate::servers::add_begin(s);
                    if s.screen == Screen::Login { s.ios.sheet = None; }
                })));
    if let Some(e) = &s.servers.error {
        card = card.child(text(e.as_str()).font(SMALL).color(u.danger()).px(18.0).pt(8.0).wrap());
    }
    card.child(el().h(12.0))
}

fn rename_server(s: &State, u: &ui::Frame, url: &str, mut card: El) -> El {
    card = card.child(title(u, "Rename Server", Some(url)))
        .child(el().w_full().px(18.0).child(ui::field(&s.servers.rename_in, "Server name", false)
            .on_edit(|s: &mut State| &mut s.servers.rename_in)
            .on_submit(|s: &mut State, _| {
                crate::servers::finish_rename(s);
                s.ios.sheet = None;
            })))
        .child(el().w_full().px(18.0).pt(12.0)
            .child(ui::primary(u, "ios/sheet/rename/save", "Save", !s.servers.rename_in.text.trim().is_empty())
                .on_press(|s: &mut State| {
                    crate::servers::finish_rename(s);
                    s.ios.sheet = None;
                })))
        .child(el().h(12.0));
    card
}

fn remove_server(_s: &State, u: &ui::Frame, url: &str, mut card: El) -> El {
    let url = url.to_string();
    let shown = url.clone();
    card = card.child(title(u, "Remove Server?", Some("This forgets the server and every profile signed in on it. It does not touch the server itself.")))
        .child(el().w_full().px(18.0).pt(6.0).gap(8.0)
            .child(ui::action_row(u, "ios/sheet/remove", "Remove Server", Some(&icons::TRASH), true)
                .on_press(move |s: &mut State| {
                    s.ios.sheet = None;
                    crate::servers::remove(s, &url);
                }))
            .child(text(shown).font(CAPTION).color(u.t.text_secondary).px(18.0).pb(10.0).truncate()))
        .child(el().h(10.0));
    card
}
