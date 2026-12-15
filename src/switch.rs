//! A small toggle switch: a pill track with an accent fill when on and a sliding knob. It is
//! keyboard-focusable; Space or Return flips it, and a press flips it too. The state change is
//! the caller's; this only draws the control and asks for the quick knob spring.

use crate::view::Ui;
use crate::State;
use rune::{Color, El, Key, KeyEvent, Spring, Tx, el, row};
use std::rc::Rc;

/// Build a switch. `toggle` receives the requested new state; the caller updates its setting and
/// the next frame redraws the control in that state.
pub fn switch(
    ui: &Ui, key: impl Into<String>, on: bool, label: &str,
    toggle: impl Fn(&mut State, bool) + 'static,
) -> El {
    let t = &ui.t;
    let key = key.into();
    let toggle = Rc::new(toggle);
    let press = toggle.clone();
    let keyed = toggle;
    let mut track = row().key(key).role("switch").label(label.to_owned()).checked(on).focusable(true)
        .w(36.0).h(20.0).padding(2.0).items_center().radius(10.0)
        .fill(if on { ui.accent() } else { t.control_track })
        .border(1.0, if on { Color::TRANSPARENT } else { t.card_border })
        .cursor(rune::Cursor::Pointer)
        // The knob glides on a short, bounce-free spring; a toggle never moves anything else.
        .motion(if ui.reduced { Spring::NONE } else { Spring::new(0.16, 0.0) })
        .on_press(move |s: &mut State, tx: &mut Tx| {
            press(s, !on);
            tx.animated();
        })
        .on_key(move |s: &mut State, ev: &KeyEvent, tx: &mut Tx| {
            let flip = matches!(ev.key, Key::Enter)
                || matches!(&ev.key, Key::Text(text) if text == " ");
            if !flip { return false; }
            keyed(s, !on);
            tx.animated();
            true
        })
        .child(el().w(16.0).h(16.0).radius(8.0).fill(Color::srgb(0xffffff)).shadow(1.0, 2.0, t.shadow));
    if on { track = track.justify_end(); } else { track = track.justify_start(); }
    track
}
