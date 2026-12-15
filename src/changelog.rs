//! The "What's new" sheet: the embedded `CHANGELOG.md`, parsed into releases, and the small bit of
//! state that decides whether it opens by itself.
//!
//! The release that last opened Splice is kept beside the app's other saved state (`store`: a
//! file in the support directory on the desktop, `localStorage` in a browser). On launch a
//! version older than the running one opens the sheet with every release newer than it, newest
//! first; a fresh install only records the running version, so a first launch stays quiet. The
//! palette's "What's New…" reopens every release without touching what was recorded.

use crate::dialog_modal::{self, Modal};
use crate::view::Ui;
use crate::State;
use rune::tok::TextStyle;
use rune::{El, Tx, col, el, row, text};
use rune_kit_core::{Button, ButtonVariant};

/// The changelog, embedded at build time. The parser understands exactly what this file does:
/// `## X.Y.Z` headings (a date after the version is shown, no date is fine), optional `###` group
/// headings within a release, and `- ` bullets (nested ones included).
const SOURCE: &str = include_str!("../CHANGELOG.md");

/// Where the last version that opened Splice is stored, next to `profiles.json`.
const KEY: &str = "whats-new";

/// The running build's version, which is what the sheet records when it closes.
pub fn current() -> &'static str { env!("CARGO_PKG_VERSION") }

/// One entry in a release, in the order the changelog lists it.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    /// A `###` group heading within the release (e.g. "New features").
    Heading(String),
    /// A bullet, with its indentation level in the source (`0` for a top-level bullet).
    Bullet { text: String, depth: usize },
}

/// One release's section of the changelog.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub version: String,
    /// Whatever followed the version on its heading (`2026-12-13`), shown beside it.
    pub date: Option<String>,
    /// Every bullet's text, flattened, in source order.
    pub items: Vec<String>,
    /// Group headings and bullets in source order, for rendering.
    pub blocks: Vec<Block>,
}

/// The open sheet: the releases it shows, newest first.
pub struct Open {
    pub sections: Vec<Section>,
}

/// A `major.minor.patch` with an optional pre-release tail, just enough to know which is newer.
/// `release` is false for a pre-release, so `0.3.0-beta` sorts before `0.3.0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    core: [u64; 3],
    release: bool,
}

fn version(text: &str) -> Option<Version> {
    let text = text.trim().strip_prefix('v').unwrap_or(text.trim());
    let core = text.split(['-', '+']).next()?;
    let mut core_parts = core.split('.');
    let mut nums = [0u64; 3];
    for slot in &mut nums {
        match core_parts.next() {
            Some(part) => *slot = part.parse().ok()?,
            None => break,
        }
    }
    if core_parts.next().is_some() { return None; }
    Some(Version { core: nums, release: !text.contains('-') })
}

/// Every release in the embedded changelog, in the order the file lists them.
pub fn sections() -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    for line in SOURCE.lines() {
        let line = line.trim_end();
        if let Some(heading) = line.strip_prefix("## ") {
            let mut parts = heading.split_whitespace();
            let Some(word) = parts.next() else { continue };
            // `## Unreleased` collects notes for the next release; it is not a release yet.
            let ver = word.trim_start_matches('v');
            if version(ver).is_none() { continue; }
            let date = parts.collect::<Vec<_>>().join(" ");
            let date = date.trim_start_matches(['—', '–', '-']).trim();
            out.push(Section {
                version: ver.to_owned(),
                date: (!date.is_empty()).then(|| date.to_owned()),
                items: Vec::new(),
                blocks: Vec::new(),
            });
        } else if let Some(section) = out.last_mut() {
            if let Some(heading) = line.strip_prefix("### ") {
                let heading = heading.trim();
                if !heading.is_empty() {
                    section.blocks.push(Block::Heading(heading.to_owned()));
                }
            } else {
                let trimmed = line.trim_start();
                if let Some(item) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
                    let text = item.trim().to_owned();
                    let indent: usize = line.chars().take_while(|c| c.is_whitespace())
                        .map(|c| if c == '\t' { 4 } else { 1 }).sum();
                    section.items.push(text.clone());
                    section.blocks.push(Block::Bullet { text, depth: indent / 2 });
                }
            }
        }
    }
    out
}

/// The releases newer than `seen`, newest first.
fn newer_than(seen: &str) -> Vec<Section> {
    let seen = version(seen);
    sections().into_iter()
        .filter(|s| match (&seen, version(&s.version)) {
            (Some(seen), Some(section)) => section > *seen,
            // A version this parser or the changelog can't read is shown rather than hidden.
            _ => true,
        })
        .collect()
}

/// Records `version` as the one that last opened Splice.
pub fn mark_seen(version: &str) { crate::store::write(KEY, version.as_bytes()); }

/// The launch check: the releases to show, or `None`. A fresh install (nothing stored) records
/// the running version and shows nothing; a version newer than the stored one shows the releases
/// in between. A version bump with no changelog section yet also records the running version, so
/// the empty sheet never appears. Dev builds never open the sheet by themselves: their version
/// is the same as the release they are cut from, and they are not being updated by the updater.
pub fn launch() -> Option<Open> {
    if crate::edition::DEV { return None; }
    let running = current();
    let Some(bytes) = crate::store::read(KEY) else {
        mark_seen(running);
        return None;
    };
    let seen = String::from_utf8_lossy(&bytes).trim().to_owned();
    let older = matches!((version(&seen), version(running)), (Some(a), Some(b)) if a < b);
    if !older { return None; }
    let sections = newer_than(&seen);
    if sections.is_empty() {
        mark_seen(running);
        return None;
    }
    Some(Open { sections })
}

/// Opens the sheet with every release (the palette's command).
pub fn open(s: &mut State) {
    let sections = sections();
    if !sections.is_empty() { s.whats_new = Some(Open { sections }); }
}

/// Closes the sheet, recording the running version as seen.
pub fn dismiss(s: &mut State) {
    s.whats_new = None;
    mark_seen(current());
}

fn close_sheet(s: &mut State, _: &mut Tx) { dismiss(s); }

/// The sheet itself: the shared modal chrome with a version heading per release and its
/// bullets. Scrolls when the notes run long; Continue is the footer action (Return activates
/// it), and Escape, the backdrop, × and Continue all close it and record the running version.
pub fn dialog(s: &State, ui: &Ui, layer: &mut Vec<El>) {
    let Some(open) = &s.whats_new else { return };
    let t = &ui.t;
    let newest = open.sections.first().map(|s| s.version.as_str()).unwrap_or(current());
    let mut content = col().w_full();
    // A dev build says which branch and commit it is, right above the notes.
    if crate::edition::DEV {
        content = content.child(text(crate::edition::build_line()).font(DATE).color(t.text_secondary)
            .selectable(true).selection_color(t.text.alpha(0.22)).mb(16.0));
    }
    for (i, section) in open.sections.iter().enumerate() {
        if i > 0 { content = content.child(el().w_full().h(1.0).fill(t.separator).mt(18.0).mb(18.0)); }
        let mut head = row().w_full().gap(8.0).items_center().mb(8.0)
            .child(text(section.version.as_str()).font(HEADING).color(t.text));
        if let Some(date) = &section.date {
            head = head.child(text(date.as_str()).font(DATE).color(t.text_secondary));
        }
        content = content.child(head);
        for block in &section.blocks {
            match block {
                Block::Heading(title) => {
                    content = content.child(text(title.as_str()).font(GROUP).color(t.text)
                        .w_full().mt(10.0).mb(6.0));
                }
                Block::Bullet { text: item, depth } => {
                    content = content.child(row().w_full().gap(9.0).items_start().mb(6.0)
                        .pl(18.0 * *depth as f32)
                        .child(text("•").font(BULLET).color(t.text_secondary))
                        .child(text(item.as_str()).font(BULLET).color(t.text).wrap().grow(1.0).shrink().min_w(0.0)
                            .selectable(true).selection_color(t.text.alpha(0.22))));
                }
            }
        }
    }
    let action = Button::new("Continue").variant(ButtonVariant::Submit)
        .press_on_return(true)
        .on_press(|s: &mut State| dismiss(s))
        .build(&ui.k).key("whats-new/continue").autofocus()
        .on_escape(close_sheet);
    layer.push(dialog_modal::build(ui, Modal {
        key: "whats-new/dialog",
        title: format!("What's new in {} {newest}", crate::edition::DISPLAY_NAME),
        subtitle: None,
        width: 560.0,
        max_height: ui.h * 0.75,
        body: content,
        footer: Some(action),
        on_close: close_sheet,
    }));
}

const HEADING: TextStyle = TextStyle::new(14.0, 600.0);
const GROUP: TextStyle = TextStyle::new(13.0, 600.0);
const DATE: TextStyle = TextStyle::new(12.0, 400.0);
const BULLET: TextStyle = TextStyle::new(13.0, 400.0);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_dates_and_bullets() {
        let all = sections();
        let first = all.first().unwrap();
        assert!(version(&first.version).is_some());
        assert!(first.date.is_some());
        assert!(first.items.iter().any(|i| !i.is_empty()));
        assert!(all.iter().all(|s| !s.items.is_empty()));
        // Unreleased notes are collected but never shown as a release.
        assert!(all.iter().all(|s| s.version != "Unreleased" && version(&s.version).is_some()));
        // Newest first.
        let versions: Vec<_> = all.iter().filter_map(|s| version(&s.version)).collect();
        assert!(versions.windows(2).all(|w| w[0] > w[1]));
    }

    #[test]
    fn dev_builds_do_not_open_the_sheet_by_themselves() {
        if crate::edition::DEV { assert!(launch().is_none()); }
    }

    #[test]
    fn versions_order_like_semver() {
        let v = |s| version(s).unwrap();
        assert!(v("0.3.0") > v("0.2.1"));
        assert!(v("0.3.0") > v("0.3.0-beta.1"));
        assert!(v("v0.3.0") == v("0.3.0"));
        assert!(v("0.10.0") > v("0.9.9"));
    }

    #[test]
    fn only_releases_newer_than_the_stored_one() {
        let all = sections();
        let newest = all.first().unwrap().version.clone();
        let oldest = all.last().unwrap().version.clone();
        assert!(newer_than(&newest).is_empty());
        assert!(newer_than("9.0.0").is_empty());
        assert_eq!(newer_than(&oldest).len(), all.len() - 1);
    }
}
