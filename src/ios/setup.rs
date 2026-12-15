//! First run: the Jellyfin address, then sign-in. A scrolling form so the software keyboard can
//! never cover the fields (the page pads by `Cx::keyboard_inset`), with 50 pt fields and buttons.

use super::ui::{self, BODY, CAPTION, MARGIN, SMALL};
use crate::{Screen, State};
use rune::{col, el, text, El, ScrollSpec};

pub fn view(s: &State, u: &ui::Frame) -> El {
    let mut body = col().w_full().gap(14.0).px(MARGIN).pt(28.0).pb(28.0);
    body = body
        .child(text("Splice").font(ui::LARGE).color(u.t.text))
        .child(text("A minimal Jellyfin client for your phone.").font(ui::BODY).color(u.t.text_secondary).wrap());
    match s.screen {
        Screen::Server => {
            body = body
                .child(el().h(8.0))
                .child(text("Server address").font(ui::BODY_STRONG).color(u.t.text))
                .child(ui::field(&s.server_in, "http://192.168.1.10:8096", false)
                    .on_edit(|s: &mut State| &mut s.server_in)
                    .on_submit(|s: &mut State, _| crate::connect(s)))
                .child(text("The address of your Jellyfin server, including the port.")
                    .font(SMALL).color(u.t.text_secondary).wrap())
                .child(ui::primary(u, "ios/connect", if s.busy { "Connecting…" } else { "Continue" }, !s.busy && !s.server_in.text.trim().is_empty())
                    .on_press(|s: &mut State, tx: &mut rune::Tx| {
                        tx.haptic(rune::Haptic::Selection);
                        crate::connect(s);
                    }));
        }
        _ => {
            let (name, url) = s.server.clone().unwrap_or((String::new(), String::new()));
            let subtitle = if s.adding_server {
                format!("Add a profile on {name}")
            } else if s.adding {
                format!("Add a profile on {name}")
            } else {
                format!("Sign in to {name}")
            };
            body = body
                .child(col().key("ios/server-card").w_full().padding(14.0).radius(12.0).fill(u.t.control_track)
                    .gap(4.0)
                    .child(text(subtitle).font(BODY).color(u.t.text).wrap())
                    .child(text(url.as_str()).font(CAPTION).color(u.t.text_secondary).truncate()))
                .child(ui::field(&s.user_in, "Username", false)
                    .on_edit(|s: &mut State| &mut s.user_in)
                    .on_submit(|s: &mut State, _| crate::sign_in(s)))
                .child(ui::field(&s.pass_in, "Password", true)
                    .on_edit(|s: &mut State| &mut s.pass_in)
                    .on_submit(|s: &mut State, _| crate::sign_in(s)))
                .child(ui::primary(u, "ios/sign-in", if s.busy { "Signing in…" } else { "Sign In" }, !s.busy && !s.user_in.text.trim().is_empty())
                    .on_press(|s: &mut State, tx: &mut rune::Tx| {
                        tx.haptic(rune::Haptic::Selection);
                        crate::sign_in(s);
                    }));
            let secondary = if s.adding || s.adding_server {
                el().key("ios/cancel-add").h(44.0).center().role("button").label("Cancel").focusable(true)
                    .on_press(|s: &mut State| crate::profiles::cancel_add(s))
                    .child(text("Cancel").font(BODY).color(u.t.text_secondary))
            } else {
                el().key("ios/change-server").h(44.0).center().role("button").label("Change server").focusable(true)
                    .on_press(|s: &mut State| crate::change_server(s))
                    .child(text("Change server").font(BODY).color(u.t.text_secondary))
            };
            body = body.child(secondary);
        }
    }
    if let Some(e) = &s.error {
        body = body.child(text(e.as_str()).key("ios/error").role("alert").font(SMALL).color(u.danger()).wrap());
    }
    body = body.child(el().h(12.0)).child(
        text("Your credentials go only to the server you enter.")
            .font(ui::CAPTION).color(u.t.text_secondary).wrap(),
    );
    col().w_full().h_full().scroll(ScrollSpec::default())
        .child(body.pt(u.top + 8.0).pb(u.keyboard_pad() + 32.0))
}
