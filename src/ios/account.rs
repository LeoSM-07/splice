//! Profiles, the account sheet's pages, and the Servers manager, retuned for the phone: two
//! avatars across, full-width settings rows, and explicit Rename / Remove buttons instead of the
//! desktop's right-click card menu.

use super::ui::{self, BODY, BODY_STRONG, CAPTION, LARGE, MARGIN, SMALL};
use super::Sheet;
use crate::icons;
use crate::servers::Reach;
use crate::{Screen, State};
use rune::{col, el, icon, row, text, El, ScrollSpec, TextStyle};

fn server_name(s: &State) -> String {
    s.profiles.current().map(|v| v.name.clone()).unwrap_or_else(|| "No server".into())
}

fn server_url(s: &State) -> String {
    s.profiles.current().map(|v| v.url.clone()).unwrap_or_default()
}

fn active_profile<'a>(s: &'a State) -> Option<&'a crate::profiles::Profile> {
    s.session.as_ref().and_then(|x| s.profiles.get(&x.user_id))
}

pub fn who(s: &State, u: &ui::Frame) -> El {
    let done = s.session.is_some().then(|| ui::text_action(u, "ios/who/done", "Done", u.accent())
        .on_press(|s: &mut State| s.screen = Screen::Main));
    let mut body = col().w_full().gap(16.0).px(MARGIN).pt(u.top + 16.0);
    body = body.child(row().w_full().items_center().gap(8.0)
        .child(text("Who's watching?").font(LARGE).color(u.t.text).grow(1.0).shrink().min_w(0.0).wrap())
        .children(done));
    let gap = 14.0;
    let card_w = ((u.content_w() - gap) / 2.0).floor().max(120.0);
    let mut grid = row().w_full().gap(gap).flex_wrap();
    for p in s.profiles.list() {
        let id = p.user_id.clone();
        let manage = s.who_manage;
        let active = s.profiles.active() == Some(id.as_str());
        let mut card = col().key(format!("ios/who/{}", p.user_id)).w(card_w).gap(8.0).items_center().py(8.0)
            .role("button").label(p.name.as_str()).focusable(true)
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                tx.haptic(rune::Haptic::Selection);
                s.ios.tab = super::Tab::Home;
                s.ios.details.clear();
                crate::profiles::switch(s, &id, Some(tx));
            })
            .child(el().size(92.0, 92.0).radius(46.0).center().border(if active { 2.0 } else { 0.0 }, u.accent())
                .child(ui::avatar(s, u, p, if active { 86.0 } else { 92.0 })))
            .child(text(p.name.as_str()).font(BODY).color(u.t.text).max_lines(1).truncate().center());
        if manage {
            let id = p.user_id.clone();
            card = card.child(el().key(format!("ios/who/signout/{}", p.user_id)).h(36.0).px(12.0).center().radius(10.0)
                .fill(u.t.control_track).role("button").label(format!("Sign out {}", p.name)).focusable(true)
                .on_press(move |s: &mut State| crate::profiles::sign_out(s, &id, None))
                .child(text("Sign Out").font(CAPTION).color(u.danger())));
        } else {
            card = card.child(el().h(36.0));
        }
        grid = grid.child(card);
    }
    body = body.child(grid);
    body = body.child(ui::secondary(u, "ios/who/add", "Add Profile")
        .on_press(|s: &mut State| crate::profiles::add(s, None)));
    body = body.child(el().h(8.0));
    body = body.child(el().key("ios/who/server").w_full().min_h(52.0).px(16.0).gap(10.0).items_center()
        .radius(12.0).fill(u.t.control_track)
        .role("button").label("Server").focusable(true)
        .on_press(|s: &mut State| s.ios.sheet = Some(Sheet::Servers))
        .child(icon(&icons::SERVER, 20.0).color(u.t.text_secondary).a11y_hidden())
        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
            .child(text(server_name(s)).font(BODY).color(u.t.text).truncate())
            .child(text(server_url(s)).font(CAPTION).color(u.t.text_secondary).truncate()))
        .child(text("›").font(TextStyle::new(20.0, 400.0)).color(u.t.text_secondary)));
    body = body.child(el().h(24.0 + u.bottom));
    el().key("ios/who").w_full().h_full().scroll(ScrollSpec::default())
        .on_scroll_offset(|pos| crate::images::note_scroll_y(pos.offset[1])).child(body)
}

pub fn profile(s: &State, u: &ui::Frame) -> El {
    let mut body = col().w_full().child(ui::large_header(u, "Profile", None));
    match active_profile(s) {
        Some(p) => {
            body = body.child(row().w_full().px(MARGIN).py(12.0).gap(14.0).items_center()
                .child(ui::avatar(s, u, p, 64.0))
                .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
                    .child(text(p.name.as_str()).font(ui::TITLE).color(u.t.text).truncate())
                    .child(text(server_name(s)).font(SMALL).color(u.t.text_secondary).truncate())
                    .child(text(server_url(s)).font(CAPTION).color(u.t.text_secondary).truncate())));
        }
        None => {
            body = body.child(text("No profile signed in.").font(BODY).color(u.t.text_secondary).px(MARGIN).py(12.0));
        }
    }
    body = body.child(el().h(12.0));
    let mut card = col().w(u.content_w()).mx(MARGIN).radius(12.0).clip_rounded(12.0).fill(u.t.card).border(1.0, u.t.card_border);
    let mut first = true;
    let entries: [(&str, &str, Option<&str>); 3] = [
        ("ios/profile/switch", "Switch Profile", Some("›")),
        ("ios/profile/manage", "Manage Profiles", None),
        ("ios/profile/servers", "Servers", Some("›")),
    ];
    for (key, label, detail) in entries {
        if !first { card = card.child(ui::separator(u)); }
        first = false;
        let row = ui::list_row(u, key, label, detail, false);
        card = card.child(match key {
            "ios/profile/switch" => row.on_press(|s: &mut State| s.ios.sheet = Some(Sheet::Account)),
            "ios/profile/manage" => row.on_press(|s: &mut State| crate::profiles::manage(s, None)),
            _ => row.on_press(|s: &mut State| crate::servers::open_manage(s)),
        });
    }
    card = card.child(ui::separator(u)).child(
        ui::list_row(u, "ios/profile/signout", "Sign Out", None, true)
            .on_press(|s: &mut State| crate::sign_out(s)),
    );
    body = body.child(card);
    body = body.child(ui::section(u, "About"));
    body = body.child(col().w(u.content_w()).mx(MARGIN).padding(14.0).gap(4.0).radius(12.0)
        .fill(u.t.card).border(1.0, u.t.card_border)
        .child(text(crate::APP_NAME).font(BODY_STRONG).color(u.t.text))
        .child(text(if crate::edition::DEV && !crate::edition::DEV_BUILD.is_empty() {
            // A dev build says which worktree it came from, as the Mac app's About panel does.
            format!("Version {} · {}", env!("CARGO_PKG_VERSION"), crate::edition::DEV_BUILD)
        } else {
            format!("Version {}", env!("CARGO_PKG_VERSION"))
        }).font(SMALL).color(u.t.text_secondary))
        .child(text("Browse only for now: video playback and downloads aren't available on iOS yet.")
            .font(SMALL).color(u.t.text_secondary).wrap()));
    body = body.child(el().h(28.0 + u.bottom));
    el().key("ios/profile").w_full().h_full().scroll(ScrollSpec::default())
        .on_scroll_offset(|pos| crate::images::note_scroll_y(pos.offset[1])).child(body)
}

fn reach(s: &State, url: &str) -> Reach {
    if s.profiles.current.as_deref() == Some(url) {
        if s.offline { Reach::Offline } else { Reach::Online }
    } else {
        s.servers.reach.get(url).copied().unwrap_or(Reach::Unknown)
    }
}

fn dot(u: &ui::Frame, r: Reach) -> El {
    let color = match r {
        Reach::Online => u.online(),
        Reach::Offline => u.danger(),
        Reach::Checking | Reach::Unknown => u.t.text_secondary.alpha(0.55),
    };
    el().size(8.0, 8.0).radius(4.0).fill(color).a11y_hidden()
}

pub fn servers(s: &State, u: &ui::Frame) -> El {
    let add = Some(ui::glyph_button(u, "ios/servers/add", "+", "Add server")
        .on_press(|s: &mut State| {
            s.servers.add = rune::TextEdit::new("");
            s.servers.error = None;
            s.ios.sheet = Some(Sheet::AddServer);
        }));
    let mut body = col().w_full().child(el().h(12.0));
    for (i, server) in s.profiles.servers.iter().enumerate() {
        let current = s.profiles.current.as_deref() == Some(server.url.as_str());
        let last = s.profiles.servers.len() == 1;
        let url = server.url.clone();
        let rename_url = url.clone();
        let remove_url = url.clone();
        let mut card = col().w(u.content_w()).mx(MARGIN).gap(6.0).padding(14.0).radius(12.0)
            .fill(u.t.card).border(1.0, u.t.card_border);
        let mut head = row().w_full().gap(8.0).items_start()
            .child(el().h(20.0).center().child(dot(u, reach(s, &url))))
            .child(text(server.name.as_str()).font(BODY_STRONG).color(u.t.text).grow(1.0).shrink().min_w(0.0).truncate());
        if current { head = head.child(icon(&icons::CHECK, 16.0).color(u.t.text_secondary).a11y_hidden()); }
        card = card
            .child(head)
            .child(text(url.as_str()).font(CAPTION).color(u.t.text_secondary).truncate());
        let mut actions = row().w_full().gap(8.0).pt(6.0);
        if !current {
            let switch = url.clone();
            actions = actions.child(el().key(format!("ios/server/use/{i}")).h(40.0).px(14.0).center().radius(9.0)
                .fill(u.t.control_track).role("button").label(format!("Use {}", server.name)).focusable(true)
                .on_press(move |s: &mut State| crate::profiles::switch_server(s, &switch, None))
                .child(text("Use").font(SMALL).color(u.t.text)));
        }
        actions = actions
            .child(el().key(format!("ios/server/rename/{i}")).h(40.0).px(14.0).center().radius(9.0)
                .fill(u.t.control_track).role("button").label("Rename").focusable(true)
                .on_press(move |s: &mut State| {
                    crate::servers::start_rename(s, &rename_url);
                    s.ios.sheet = Some(Sheet::RenameServer(rename_url.clone()));
                })
                .child(text("Rename").font(SMALL).color(u.t.text)));
        if !last {
            actions = actions.child(el().key(format!("ios/server/remove/{i}")).h(40.0).px(14.0).center().radius(9.0)
                .fill(u.t.control_track).role("button").label("Remove").focusable(true)
                .on_press(move |s: &mut State| s.ios.sheet = Some(Sheet::RemoveServer(remove_url.clone())))
                .child(text("Remove").font(SMALL).color(u.danger())));
        }
        card = card.child(actions);
        body = body.child(card).child(el().h(10.0));
    }
    if let Some(e) = &s.servers.error {
        body = body.child(text(e.as_str()).font(SMALL).color(u.danger()).px(MARGIN).wrap());
    }
    body = body.child(el().h(24.0 + u.bottom));
    col().key("ios/servers").w_full().h_full().fill(u.t.bg)
        .child(col().w_full().pt(u.top).pl(u.left).pr(u.right).child(ui::nav_bar(u, "Servers", add)))
        .child(el().key("ios/servers/scroll").w_full().grow(1.0).min_h(0.0)
            .scroll(ScrollSpec::default()).on_scroll_offset(|pos| crate::images::note_scroll_y(pos.offset[1])).child(body))
}
