//! Collections (Jellyfin BoxSets) and Playlists: browse sections, detail pages, creation and
//! editing dialogs, and the "Add to collection…" / "Add to playlist…" pickers.
//!
//! This module owns all of its state in [`Lists`] (one field on `State`) and draws its own
//! overlay pages and modal dialogs. The browse entry point is deliberately only a small
//! segmented section bar rendered at the top of the library page ([`section_bar`]): moving
//! Collections/Playlists somewhere else later means changing where that bar is called and
//! nothing else.

use crate::api::{self, Info, Item, MediaSummary, PlaylistEntry};
use crate::card_menu::Target;
use crate::icons;
use crate::popover;
use crate::view::{self, FocusInset, Ui, INSET, PAD};
use crate::{Load, Screen, State};
use rune::{Align, Color, Drag, El, Phase, ScrollSpec, Side, TextEdit, TextStyle, Transition, Tx, col, el, icon, row, text, text_input};
use rune_kit_core::{Button, ButtonVariant, Dialog, Spinner};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const POSTER_W: f32 = 150.0;
const GAP: f32 = 20.0;
const DETAIL_PX: f32 = 32.0;
const LIST_ROW_H: f32 = 76.0;
const LIST_ROW_GAP: f32 = 6.0;
const LIST_PITCH: f32 = LIST_ROW_H + LIST_ROW_GAP;
const TITLE_BOX_H: f32 = 96.0;

/// Which provisional section of the library page is showing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section { Library, Collections, Playlists }

/// The two kinds of media list this module edits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind { Collection, Playlist }

impl Kind {
    fn label(self) -> &'static str { match self { Kind::Collection => "Collection", Kind::Playlist => "Playlist" } }
    fn lower(self) -> &'static str { match self { Kind::Collection => "collection", Kind::Playlist => "playlist" } }
    fn plural(self) -> &'static str { match self { Kind::Collection => "Collections", Kind::Playlist => "Playlists" } }
}

#[derive(Clone, Serialize, Deserialize)]
struct CollectionData { info: Info, items: Vec<Item> }

#[derive(Clone, Serialize, Deserialize)]
struct PlaylistData { info: Info, entries: Vec<PlaylistEntry> }

#[derive(Clone)]
pub enum PageData {
    Collection(Load<Vec<Item>>),
    Playlist(Load<Vec<PlaylistEntry>>),
}

/// One open collection or playlist detail page, overlaid on the browse view (which stays
/// mounted so its scroll position survives Back).
#[derive(Clone)]
pub struct ListPage {
    pub id: String,
    pub kind: Kind,
    pub info: Load<Info>,
    pub data: PageData,
    pub overview_open: bool,
    pub name: String,
}

/// The add-to-collection / add-to-playlist picker: which kind of list to add to, and the
/// subject item(s) to add (kept whole so a collection's grid can update optimistically).
pub struct Picker {
    pub kind: Kind,
    pub items: Vec<Item>,
    pub query: TextEdit,
}

/// The searchable item chooser opened from a collection/playlist page's "Add items" button.
pub struct ItemPicker {
    pub kind: Kind,
    pub id: String,
    pub name: String,
    pub query: TextEdit,
    pub selected: HashSet<String>,
}

/// The New collection / New playlist dialog.
pub struct CreateDialog {
    pub kind: Kind,
    pub name: TextEdit,
    pub error: Option<String>,
    pub busy: bool,
    /// Items to add right after creating (when opened from an Add to… picker).
    pub subject: Option<Vec<Item>>,
    pub media_type: String,
    /// Open the new list's detail page after creating (when opened from the browse page).
    pub open_after: bool,
}

/// The Rename dialog.
pub struct RenameDialog {
    pub kind: Kind,
    pub id: String,
    pub old_name: String,
    pub name: TextEdit,
    pub error: Option<String>,
    pub busy: bool,
}

/// The Delete confirmation.
pub struct DeleteDialog {
    pub kind: Kind,
    pub id: String,
    pub name: String,
}

/// All Collections/Playlists state, kept together so the whole feature can be relocated.
pub struct Lists {
    pub section: Section,
    pub collections: Option<Load<Vec<MediaSummary>>>,
    pub playlists: Option<Load<Vec<MediaSummary>>>,
    pub page: Option<ListPage>,
    pub picker: Option<Picker>,
    pub item_picker: Option<ItemPicker>,
    pub create: Option<CreateDialog>,
    pub rename: Option<RenameDialog>,
    pub delete: Option<DeleteDialog>,
    shuffle_seq: u64,
}

impl Default for Lists {
    fn default() -> Self {
        Lists {
            section: Section::Library,
            collections: None,
            playlists: None,
            page: None,
            picker: None,
            item_picker: None,
            create: None,
            rename: None,
            delete: None,
            shuffle_seq: 0,
        }
    }
}

impl Lists {
    pub(crate) fn reset(&mut self) { *self = Lists::default(); }
}

impl State {
    /// The open detail page's title, for the titlebar's context line.
    pub(crate) fn page_name(&self) -> Option<String> {
        self.lists.page.as_ref().map(|p| p.name.clone())
    }
}

/// Closing a collection/playlist page drops it and refreshes nothing else; the browse view was
/// kept mounted underneath so its scroll position and cached cards are intact.
pub fn close_page(s: &mut State) {
    s.lists.page = None;
}

// ── Loading browse lists and detail pages ─────────────────────────────────────────────

fn ensure_collections(s: &mut State, force: bool) {
    if let Some(c) = s.cached::<Vec<MediaSummary>>("lists-collections") {
        if !matches!(s.lists.collections, Some(Load::Ready(_))) { s.lists.collections = Some(Load::Ready(c)); }
    } else if s.lists.collections.is_none() {
        s.lists.collections = Some(Load::Loading);
    }
    s.revalidate("lists-collections".into(), force, api::collections, |s, r| match r {
        Ok(list) => {
            if s.sync {
                let w = grid_card_w(crate::images::viewport_w());
                let urls: Vec<String> = list.iter().filter_map(|m| s.poster_url_w(m.poster.as_ref(), w)).collect();
                s.want_urls(urls, false);
            }
            s.lists.collections = Some(Load::Ready(list));
        }
        Err(e) => if !matches!(s.lists.collections, Some(Load::Ready(_))) { s.lists.collections = Some(Load::Failed(e)); },
    });
}

fn ensure_playlists(s: &mut State, force: bool) {
    if let Some(c) = s.cached::<Vec<MediaSummary>>("lists-playlists") {
        if !matches!(s.lists.playlists, Some(Load::Ready(_))) { s.lists.playlists = Some(Load::Ready(c)); }
    } else if s.lists.playlists.is_none() {
        s.lists.playlists = Some(Load::Loading);
    }
    s.revalidate("lists-playlists".into(), force, api::playlists, |s, r| match r {
        Ok(list) => {
            if s.sync {
                let w = grid_card_w(crate::images::viewport_w());
                let urls: Vec<String> = list.iter().filter_map(|m| s.poster_url_w(m.poster.as_ref(), w)).collect();
                s.want_urls(urls, false);
            }
            s.lists.playlists = Some(Load::Ready(list));
        }
        Err(e) => if !matches!(s.lists.playlists, Some(Load::Ready(_))) { s.lists.playlists = Some(Load::Failed(e)); },
    });
}

fn ensure_kind(s: &mut State, kind: Kind, force: bool) {
    match kind {
        Kind::Collection => ensure_collections(s, force),
        Kind::Playlist => ensure_playlists(s, force),
    }
}

pub fn set_section(s: &mut State, section: Section) {
    s.lists.section = section;
    match section {
        Section::Library => {}
        Section::Collections => ensure_collections(s, false),
        Section::Playlists => ensure_playlists(s, false),
    }
}

pub fn retry_browse(s: &mut State) {
    match s.lists.section {
        Section::Collections => ensure_collections(s, true),
        Section::Playlists => ensure_playlists(s, true),
        Section::Library => {}
    }
}

pub fn retry_page(s: &mut State) {
    if let Some(p) = &s.lists.page { load_page(s, p.id.clone(), p.kind, true); }
}

fn grid_card_w(viewport_w: f32) -> f32 {
    let avail = viewport_w - 2.0 * (PAD + INSET);
    let cols = ((avail + GAP) / (POSTER_W + GAP)).floor().max(2.0);
    ((avail - (cols - 1.0) * GAP) / cols).floor()
}

fn want_hero_images(s: &mut State, info: &Info) {
    if !s.sync { return; }
    let w = crate::images::viewport_w();
    let urls = [
        s.backdrop_low_url(info.backdrop.as_ref()),
        s.backdrop_url_w(info.backdrop.as_ref(), w),
        s.logo_url_w(info.logo.as_ref(), 360.0),
        s.poster_url_w(info.poster.as_ref(), 140.0),
    ];
    s.want_urls(urls.into_iter().flatten().collect(), true);
}

fn want_collection_items(s: &mut State, items: &[Item]) {
    if !s.sync { return; }
    s.want_images(items);
}

fn want_playlist_entries(s: &mut State, entries: &[PlaylistEntry]) {
    if !s.sync { return; }
    let mut urls = Vec::new();
    for e in entries {
        if e.item.kind == "Audio" {
            let px = crate::bucket(50.0 * crate::scale());
            if let Some(u) = s.image_url("Primary", e.item.image.as_ref(), px, px, api::QUALITY_POSTER) { urls.push(u); }
        } else if let Some(u) = s.still_url_w(e.item.image.as_ref(), 88.0) {
            urls.push(u);
        }
    }
    s.want_urls(urls, false);
}

fn load_page(s: &mut State, id: String, kind: Kind, force: bool) {
    let key = format!("{}-{id}", kind.lower());
    match kind {
        Kind::Collection => {
            let fetch_id = id.clone();
            s.revalidate(key, force, move |ss| {
                let info = api::info(ss, &fetch_id)?;
                let items = api::collection_items(ss, &fetch_id)?;
                Ok(CollectionData { info, items })
            }, move |s, r| {
                let Some(p) = s.lists.page.as_mut().filter(|p| p.id == id && p.kind == Kind::Collection) else { return };
                match r {
                    Ok(d) => {
                        p.name = d.info.title.clone();
                        p.info = Load::Ready(d.info.clone());
                        p.data = PageData::Collection(Load::Ready(d.items.clone()));
                        if s.sync {
                            let info = d.info.clone();
                            want_hero_images(s, &info);
                            want_collection_items(s, &d.items);
                        }
                    }
                    Err(e) => if !matches!(p.info, Load::Ready(_)) {
                        p.info = Load::Failed(e.clone());
                        p.data = PageData::Collection(Load::Failed(e));
                    },
                }
            });
        }
        Kind::Playlist => {
            let fetch_id = id.clone();
            s.revalidate(key, force, move |ss| {
                let info = api::info(ss, &fetch_id)?;
                let entries = api::playlist_items(ss, &fetch_id)?;
                Ok(PlaylistData { info, entries })
            }, move |s, r| {
                let Some(p) = s.lists.page.as_mut().filter(|p| p.id == id && p.kind == Kind::Playlist) else { return };
                match r {
                    Ok(d) => {
                        p.name = d.info.title.clone();
                        p.info = Load::Ready(d.info.clone());
                        p.data = PageData::Playlist(Load::Ready(d.entries.clone()));
                        if s.sync {
                            let info = d.info.clone();
                            want_hero_images(s, &info);
                            want_playlist_entries(s, &d.entries);
                        }
                    }
                    Err(e) => if !matches!(p.info, Load::Ready(_)) {
                        p.info = Load::Failed(e.clone());
                        p.data = PageData::Playlist(Load::Failed(e));
                    },
                }
            });
        }
    }
}

fn open_page(s: &mut State, kind: Kind, id: &str, name: &str, tx: Option<&mut Tx>) {
    s.palette = None;
    s.nav_search.open = false;
    s.nav_search.search.waiting = false;
    let key = format!("{}-{id}", kind.lower());
    let cached = match kind {
        Kind::Collection => s.cached::<CollectionData>(&key).map(|d| (d.info, PageData::Collection(Load::Ready(d.items)))),
        Kind::Playlist => s.cached::<PlaylistData>(&key).map(|d| (d.info, PageData::Playlist(Load::Ready(d.entries)))),
    };
    let (info, data) = match cached {
        Some((info, data)) => (Load::Ready(info), data),
        None => (Load::Loading, match kind { Kind::Collection => PageData::Collection(Load::Loading), Kind::Playlist => PageData::Playlist(Load::Loading) }),
    };
    let page = ListPage { id: id.into(), kind, info, data, overview_open: false, name: name.to_string() };
    s.lists.page = Some(page);
    load_page(s, id.to_string(), kind, false);
    if let Some(tx) = tx {
        let ring = tx.focus_visible();
        tx.focus_when_shown(format!("list-page/{}", id), ring);
    }
}

pub fn open_collection(s: &mut State, id: &str, name: &str, tx: Option<&mut Tx>) {
    open_page(s, Kind::Collection, id, name, tx);
}

pub fn open_playlist(s: &mut State, id: &str, name: &str, tx: Option<&mut Tx>) {
    open_page(s, Kind::Playlist, id, name, tx);
}

// ── Mutations: optimistic where the screen shows the result immediately ────────────────

fn summary_list(s: &mut State, kind: Kind) -> &mut Option<Load<Vec<MediaSummary>>> {
    match kind { Kind::Collection => &mut s.lists.collections, Kind::Playlist => &mut s.lists.playlists }
}

fn summary_list_read(s: &State, kind: Kind) -> Option<&Load<Vec<MediaSummary>>> {
    match kind { Kind::Collection => s.lists.collections.as_ref(), Kind::Playlist => s.lists.playlists.as_ref() }
}

fn patch_summary(s: &mut State, kind: Kind, id: &str, f: impl FnOnce(&mut MediaSummary)) {
    if let Some(Load::Ready(list)) = summary_list(s, kind) {
        if let Some(m) = list.iter_mut().find(|m| m.id == id) { f(m); }
    }
}

fn reload_kind(s: &mut State, kind: Kind, force: bool) {
    match kind {
        Kind::Collection => { s.fresh.remove("lists-collections"); ensure_collections(s, force); }
        Kind::Playlist => { s.fresh.remove("lists-playlists"); ensure_playlists(s, force); }
    }
}

fn reload_open_page(s: &mut State, kind: Kind, id: &str, force: bool) {
    if s.lists.page.as_ref().is_some_and(|p| p.kind == kind && p.id == id) {
        load_page(s, id.to_string(), kind, force);
    }
}

/// Called by the card menu's "Remove from collection" on a collection detail page.
pub fn remove_from_collection_id(s: &mut State, collection_id: &str, item_id: &str) {
    let Some(session) = s.session.clone() else { return };
    let cid_owned = collection_id.to_string();
    let prev_page = s.lists.page.clone();
    let prev_list = s.lists.collections.clone();
    if let Some(p) = s.lists.page.as_mut().filter(|p| p.kind == Kind::Collection && p.id == collection_id) {
        if let PageData::Collection(Load::Ready(items)) = &mut p.data { items.retain(|i| i.id != item_id); }
    }
    patch_summary(s, Kind::Collection, collection_id, |m| { m.child_count = m.child_count.saturating_sub(1); });
    let (cid, iid) = (cid_owned.clone(), item_id.to_string());
    s.run(move || api::remove_from_collection(&session, &cid, &[iid]), move |s, r| match r {
        Ok(()) => {
            crate::toast::notice(s, "Removed from collection");
            reload_open_page(s, Kind::Collection, &cid_owned, true);
            reload_kind(s, Kind::Collection, true);
        }
        Err(e) => {
            if let Some(p) = &s.lists.page && p.kind == Kind::Collection && p.id == cid_owned { s.lists.page = prev_page; }
            if prev_list.is_some() { s.lists.collections = prev_list; }
            crate::toast::error(s, format!("Couldn't remove from collection: {e}"));
        }
    });
}

fn add_items_to(s: &mut State, kind: Kind, target_id: &str, target_name: &str, items: &[Item]) {
    if items.is_empty() { return; }
    let Some(session) = s.session.clone() else { return };
    let ids: Vec<String> = items.iter().map(|i| i.id.clone()).collect();
    let prev_page = s.lists.page.clone();
    let prev_list = summary_list_read(s, kind).cloned();
    let n = items.len();
    // Optimistic browse count.
    patch_summary(s, kind, target_id, |m| m.child_count += n);
    // Optimistic open page update.
    if let Some(p) = s.lists.page.as_mut().filter(|p| p.kind == kind && p.id == target_id) {
        match (&mut p.data, kind) {
            (PageData::Collection(Load::Ready(list)), Kind::Collection) => {
                for it in items {
                    if !list.iter().any(|x| x.id == it.id) { list.push(it.clone()); }
                }
            }
            (PageData::Playlist(Load::Ready(entries)), Kind::Playlist) => {
                for it in items {
                    entries.push(PlaylistEntry { entry_id: format!("pending-{}", it.id), item: it.clone() });
                }
            }
            _ => {}
        }
    }
    let (tid, tname) = (target_id.to_string(), target_name.to_string());
    let label = format!("{n} {}", if n == 1 { "item" } else { "items" });
    let (work_kind, work_ids, work_tid) = (kind, ids, tid.clone());
    s.run(move || match work_kind {
        Kind::Collection => api::add_to_collection(&session, &work_tid, &work_ids),
        Kind::Playlist => api::add_to_playlist(&session, &work_tid, &work_ids),
    }, move |s, r| match r {
        Ok(()) => {
            crate::toast::notice(s, format!("Added {label} to “{tname}”"));
            reload_open_page(s, kind, &tid, true);
            reload_kind(s, kind, true);
        }
        Err(e) => {
            if let Some(p) = &s.lists.page && p.kind == kind && p.id == tid { s.lists.page = prev_page; }
            if prev_list.is_some() { *summary_list(s, kind) = prev_list; }
            crate::toast::error(s, format!("Couldn't add to {}: {e}", kind.lower()));
        }
    });
}

fn remove_playlist_entry(s: &mut State, playlist_id: &str, entry_id: &str) {
    if entry_id.starts_with("pending-") { return; }
    let Some(session) = s.session.clone() else { return };
    let pid_owned = playlist_id.to_string();
    let prev_page = s.lists.page.clone();
    let prev_list = s.lists.playlists.clone();
    let mut removed_name = String::new();
    if let Some(p) = s.lists.page.as_mut().filter(|p| p.kind == Kind::Playlist && p.id == playlist_id) {
        if let PageData::Playlist(Load::Ready(entries)) = &mut p.data {
            if let Some(i) = entries.iter().position(|e| e.entry_id == entry_id) {
                removed_name = entries[i].item.title.clone();
                entries.remove(i);
            }
        }
    }
    patch_summary(s, Kind::Playlist, playlist_id, |m| { m.child_count = m.child_count.saturating_sub(1); });
    let (pid, eid) = (playlist_id.to_string(), entry_id.to_string());
    s.run(move || api::remove_from_playlist(&session, &pid, &[eid]), move |s, r| match r {
        Ok(()) => {
            let msg = if removed_name.is_empty() { "Removed from playlist".to_string() } else { format!("Removed “{removed_name}” from playlist") };
            crate::toast::notice(s, msg);
            reload_open_page(s, Kind::Playlist, &pid_owned, true);
            reload_kind(s, Kind::Playlist, true);
        }
        Err(e) => {
            if let Some(p) = &s.lists.page && p.kind == Kind::Playlist && p.id == pid_owned { s.lists.page = prev_page; }
            if prev_list.is_some() { s.lists.playlists = prev_list; }
            crate::toast::error(s, format!("Couldn't remove from playlist: {e}"));
        }
    });
}

fn move_playlist_entry(s: &mut State, playlist_id: &str, from: usize, to: usize) {
    if from == to { return; }
    let Some(session) = s.session.clone() else { return };
    let pid_owned = playlist_id.to_string();
    let prev_page = s.lists.page.clone();
    let mut moved: Option<(String, usize)> = None;
    if let Some(p) = s.lists.page.as_mut().filter(|p| p.kind == Kind::Playlist && p.id == playlist_id) {
        if let PageData::Playlist(Load::Ready(entries)) = &mut p.data {
            let n = entries.len();
            if from < n && to < n {
                let e = entries.remove(from);
                if e.entry_id.starts_with("pending-") { entries.insert(from, e); return; }
                let entry_id = e.entry_id.clone();
                entries.insert(to, e);
                moved = Some((entry_id, to));
            }
        }
    }
    let Some((entry_id, to)) = moved else { return };
    let pid = playlist_id.to_string();
    s.run(move || api::move_playlist_item(&session, &pid, &entry_id, to), move |s, r| match r {
        Ok(()) => {
            reload_open_page(s, Kind::Playlist, &pid_owned, true);
        }
        Err(e) => {
            if let Some(p) = &s.lists.page && p.kind == Kind::Playlist && p.id == pid_owned { s.lists.page = prev_page; }
            crate::toast::error(s, format!("Couldn't reorder playlist: {e}"));
        }
    });
}

// ── Dialogs: create, rename, delete ───────────────────────────────────────────────────

pub fn open_create(s: &mut State, kind: Kind) {
    s.lists.create = Some(CreateDialog {
        kind,
        name: TextEdit::new(""),
        error: None,
        busy: false,
        subject: None,
        media_type: "Video".into(),
        open_after: true,
    });
}

fn open_create_for_subject(s: &mut State, kind: Kind, subject: Vec<Item>) {
    let all_audio = !subject.is_empty() && subject.iter().all(|i| i.kind == "Audio");
    let media_type = if all_audio { "Audio".into() } else { "Video".into() };
    s.lists.picker = None;
    s.lists.create = Some(CreateDialog {
        kind,
        name: TextEdit::new(""),
        error: None,
        busy: false,
        subject: Some(subject),
        media_type,
        open_after: false,
    });
}

fn create_name_mut(s: &mut State) -> &mut TextEdit {
    &mut s.lists.create.as_mut().expect("create dialog open").name
}

fn submit_create(s: &mut State, tx: &mut Tx) {
    let Some(d) = s.lists.create.as_mut() else { return };
    if d.busy { return; }
    let name = d.name.text.trim().to_string();
    if name.is_empty() {
        d.error = Some(format!("Enter a name for the {}.", d.kind.lower()));
        tx.animated();
        return;
    }
    d.busy = true;
    d.error = None;
    let kind = d.kind;
    let subject = d.subject.clone().unwrap_or_default();
    let media_type = d.media_type.clone();
    let open_after = d.open_after;
    let Some(session) = s.session.clone() else { return };
    let ids: Vec<String> = subject.iter().map(|i| i.id.clone()).collect();
    let (work_name, work_ids) = (name.clone(), ids.clone());
    s.run(move || match kind {
        Kind::Collection => {
            let id = api::create_collection(&session, &work_name)?;
            if !work_ids.is_empty() { api::add_to_collection(&session, &id, &work_ids)?; }
            Ok(id)
        }
        Kind::Playlist => api::create_playlist(&session, &work_name, &work_ids, &media_type),
    }, move |s, r| match r {
        Ok(id) => {
            s.lists.create = None;
            let added = if ids.is_empty() { String::new() } else {
                format!(" and added {} {}", ids.len(), if ids.len() == 1 { "item" } else { "items" })
            };
            crate::toast::notice(s, format!("Created {} “{name}”{added}", kind.lower()));
            reload_kind(s, kind, true);
            if open_after {
                match kind {
                    Kind::Collection => open_collection(s, &id, &name, None),
                    Kind::Playlist => open_playlist(s, &id, &name, None),
                }
            } else {
                reload_open_page(s, kind, &id, true);
            }
        }
        Err(e) => {
            if let Some(d) = s.lists.create.as_mut() {
                d.busy = false;
                d.error = Some(e);
            } else {
                crate::toast::error(s, format!("Couldn't create {}: {e}", kind.lower()));
            }
        }
    });
}

pub fn open_rename(s: &mut State, kind: Kind, id: &str, name: &str) {
    s.lists.rename = Some(RenameDialog {
        kind, id: id.to_string(), old_name: name.to_string(),
        name: TextEdit::new(name), error: None, busy: false,
    });
    s.lists.delete = None;
}

fn rename_name_mut(s: &mut State) -> &mut TextEdit {
    &mut s.lists.rename.as_mut().expect("rename dialog open").name
}

fn submit_rename(s: &mut State, tx: &mut Tx) {
    let Some(d) = s.lists.rename.as_mut() else { return };
    if d.busy { return; }
    let name = d.name.text.trim().to_string();
    if name.is_empty() {
        d.error = Some(format!("Enter a name for the {}.", d.kind.lower()));
        tx.animated();
        return;
    }
    if name == d.old_name { s.lists.rename = None; return; }
    let kind = d.kind;
    let id = d.id.clone();
    let old = d.old_name.clone();
    // Optimistic: the new name shows at once, and is restored if the server refuses.
    patch_summary(s, kind, &id, |m| m.name = name.clone());
    if let Some(p) = s.lists.page.as_mut().filter(|p| p.kind == kind && p.id == id) {
        p.name = name.clone();
        if let Load::Ready(i) = &mut p.info { i.title = name.clone(); }
    }
    s.lists.rename = None;
    let Some(session) = s.session.clone() else { return };
    let (work_id, work_name) = (id.clone(), name.clone());
    s.run(move || match kind {
        Kind::Collection => api::rename_collection(&session, &work_id, &work_name),
        Kind::Playlist => api::rename_playlist(&session, &work_id, &work_name),
    }, move |s, r| match r {
        Ok(()) => {
            crate::toast::notice(s, format!("Renamed to “{name}”"));
            reload_kind(s, kind, true);
            reload_open_page(s, kind, &id, true);
        }
        Err(e) => {
            patch_summary(s, kind, &id, |m| m.name = old.clone());
            if let Some(p) = s.lists.page.as_mut().filter(|p| p.kind == kind && p.id == id) {
                p.name = old.clone();
                if let Load::Ready(i) = &mut p.info { i.title = old.clone(); }
            }
            crate::toast::error(s, format!("Couldn't rename {}: {e}", kind.lower()));
        }
    });
}

pub fn open_delete(s: &mut State, kind: Kind, id: &str, name: &str) {
    s.lists.rename = None;
    s.lists.delete = Some(DeleteDialog { kind, id: id.to_string(), name: name.to_string() });
}

fn confirm_delete(s: &mut State) {
    let Some(d) = s.lists.delete.take() else { return };
    let Some(session) = s.session.clone() else { return };
    let prev_list = summary_list_read(s, d.kind).cloned();
    let had_page = s.lists.page.as_ref().is_some_and(|p| p.kind == d.kind && p.id == d.id);
    let prev_page = s.lists.page.clone();
    if let Some(Load::Ready(list)) = summary_list(s, d.kind) { list.retain(|m| m.id != d.id); }
    if had_page { s.lists.page = None; }
    let (kind, id, name) = (d.kind, d.id.clone(), d.name.clone());
    s.run(move || match kind {
        Kind::Collection => api::delete_collection(&session, &id),
        Kind::Playlist => api::delete_playlist(&session, &id),
    }, move |s, r| match r {
        Ok(()) => {
            crate::toast::notice(s, format!("Deleted {} “{name}”", kind.lower()));
            reload_kind(s, kind, true);
        }
        Err(e) => {
            if prev_list.is_some() { *summary_list(s, kind) = prev_list; }
            if had_page && s.lists.page.is_none() { s.lists.page = prev_page; }
            reload_kind(s, kind, true);
            crate::toast::error(s, format!("Couldn't delete {}: {e}", kind.lower()));
        }
    });
}

// ── Pickers ────────────────────────────────────────────────────────────────────────────

/// Opens the Add to collection / Add to playlist picker for one or more items. This is the
/// entry point the card menus and detail menu call, and what a multi-select action can call
/// with the selected items.
pub fn open_add_picker(s: &mut State, kind: Kind, items: Vec<Item>) {
    ensure_kind(s, kind, false);
    if s.sync {
        let list = match kind {
            Kind::Collection => s.lists.collections.as_ref().and_then(|l| match l { Load::Ready(v) => Some(v.clone()), _ => None }),
            Kind::Playlist => s.lists.playlists.as_ref().and_then(|l| match l { Load::Ready(v) => Some(v.clone()), _ => None }),
        };
        if let Some(list) = list {
            let urls: Vec<String> = list.iter().filter_map(|m| s.poster_url_w(m.poster.as_ref(), 30.0)).collect();
            s.want_urls(urls, false);
        }
    }
    s.lists.picker = Some(Picker { kind, items, query: TextEdit::new("") });
}

fn picker_query_mut(s: &mut State) -> &mut TextEdit {
    &mut s.lists.picker.as_mut().expect("picker open").query
}

pub fn open_item_picker(s: &mut State, kind: Kind, id: &str, name: &str) {
    s.lists.item_picker = Some(ItemPicker { kind, id: id.to_string(), name: name.to_string(), query: TextEdit::new(""), selected: HashSet::new() });
}

fn item_picker_query_mut(s: &mut State) -> &mut TextEdit {
    &mut s.lists.item_picker.as_mut().expect("item picker open").query
}

fn submit_item_picker(s: &mut State) {
    let Some(p) = s.lists.item_picker.take() else { return };
    if p.selected.is_empty() { return; }
    let items: Vec<Item> = s.index.iter().filter(|i| p.selected.contains(&i.id)).cloned().collect();
    if items.is_empty() { return; }
    add_items_to(s, p.kind, &p.id, &p.name, &items);
}

fn submit_picker_row(s: &mut State, kind: Kind, id: String, name: String) {
    let Some(p) = s.lists.picker.take() else { return };
    add_items_to(s, kind, &id, &name, &p.items);
}

// ── Menu plumbing ──────────────────────────────────────────────────────────────────────

fn list_menu(name: &str, anchor: popover::Anchor, with_open: bool, animate: bool) -> popover::Menu {
    let mut rows = Vec::new();
    if with_open { rows.push(popover::Item::new("open", "Open").group(0)); }
    rows.push(popover::Item::new("rename", "Rename…").glyph(&icons::PENCIL).group(1));
    rows.push(popover::Item::new("delete", "Delete…").glyph(&icons::TRASH).danger().group(1));
    let mut menu = popover::Menu::new(name.to_string(), 176.0, anchor, rows);
    menu.animate = animate;
    menu
}

pub fn menu_pick(s: &mut State, kind: Kind, id: &str, name: &str, pick: &str, tx: &mut Tx) {
    match pick {
        "open" => {
            tx.animated();
            match kind {
                Kind::Collection => open_collection(s, id, name, Some(tx)),
                Kind::Playlist => open_playlist(s, id, name, Some(tx)),
            }
        }
        "rename" => open_rename(s, kind, id, name),
        "delete" => open_delete(s, kind, id, name),
        _ => {}
    }
}

pub fn open_card_menu(s: &mut State, kind: Kind, id: &str, name: &str, press: rune::PointerPress, tx: &mut Tx) {
    let menu = list_menu(name, popover::Anchor::Point(rune::Vec2::new(press.x, press.y)), true, false);
    crate::menu::open(s, menu, crate::menu::Action::ListCard { kind, id: id.to_string(), name: name.to_string() }, tx);
}

pub fn open_more_menu(s: &mut State, kind: Kind, id: &str, name: &str, anchor: &str, tx: &mut Tx) {
    let menu = list_menu(name, popover::Anchor::Element { key: anchor.to_string(), side: Side::Bottom, align: Align::End }, false, true);
    crate::menu::open(s, menu, crate::menu::Action::ListCard { kind, id: id.to_string(), name: name.to_string() }, tx);
}

/// Headless helper: opens a card menu for a collection/playlist at a fixed point.
pub fn open_card_menu_headless(s: &mut State, kind: Kind, id: &str, name: &str) {
    let menu = list_menu(name, popover::Anchor::Point(rune::Vec2::new(360.0, 220.0)), true, false);
    s.menu = Some(crate::menu::Open { menu, action: crate::menu::Action::ListCard { kind, id: id.to_string(), name: name.to_string() } });
}
// ── Browse: section bar + Collections/Playlists grids ────────────────────────────────

/// The provisional section chooser at the top of the library page. Moving Collections and
/// Playlists later is just moving this one call.
pub fn section_bar(s: &State, ui: &Ui) -> El {
    let idx = match s.lists.section {
        Section::Library => 0,
        Section::Collections => 1,
        Section::Playlists => 2,
    };
    let picker = crate::segmented::picker(ui, "lists/section", "Library section", &["Library", "Collections", "Playlists"], Some(idx), true,
        |s: &mut State, i: usize, _: &mut Tx| {
            let section = match i { 0 => Section::Library, 1 => Section::Collections, _ => Section::Playlists };
            set_section(s, section);
        });
    row().key("lists/section-row").w_full().child(picker)
}

fn plural_lower(kind: Kind) -> &'static str {
    match kind { Kind::Collection => "collections", Kind::Playlist => "playlists" }
}

fn count_label(kind: Kind, n: usize) -> String {
    let noun = match kind {
        Kind::Collection => if n == 1 { "collection" } else { "collections" },
        Kind::Playlist => if n == 1 { "playlist" } else { "playlists" },
    };
    format!("{n} {noun}")
}

fn card_sub(kind: Kind, n: usize) -> String {
    match kind {
        Kind::Collection => format!("{n} {}", if n == 1 { "title" } else { "titles" }),
        Kind::Playlist => format!("{n} {}", if n == 1 { "item" } else { "items" }),
    }
}

fn browse_state<'a>(s: &'a State, kind: Kind) -> Option<&'a Load<Vec<MediaSummary>>> {
    match kind { Kind::Collection => s.lists.collections.as_ref(), Kind::Playlist => s.lists.playlists.as_ref() }
}

pub fn browse(s: &State, ui: &Ui) -> El {
    let kind = if s.lists.section == Section::Collections { Kind::Collection } else { Kind::Playlist };
    let root = format!("scroll/media-{}", if kind == Kind::Collection { "collections" } else { "playlists" });
    let t = &ui.t;
    let shell = |key: String, body: El| col().key(key).w_full().h_full().scroll(ScrollSpec::default()).scroll_margin(4.0)
        .on_scroll_offset(|pos| crate::images::note_scroll_y(pos.offset[1]))
        .child(body.w_full().padding(PAD));
    let state = browse_state(s, kind);
    let count = match state {
        Some(Load::Ready(list)) => count_label(kind, list.len()),
        _ => "\u{00a0}".to_string(),
    };
    let title = kind.plural();
    let new_label = format!("New {}", kind.lower());
    let new_key = format!("lists/new/{}", kind.lower());
    let kind_copy = kind;
    let head = row().key("lists/header").w_full().items_center().gap(12.0)
        .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
            .child(text(title).font(view::PAGE_TITLE).color(t.text))
            .child(view::swap(format!("lists/count/{}/{}", kind.lower(), count), text(count.as_str()).font(view::SMALL).color(t.text_secondary))))
        .child(view::button_icon(ui, &new_key, Some(&icons::PLUS), &new_label, true)
            .on_press(move |s: &mut State| open_create(s, kind_copy)));
    let body = match state {
        None | Some(Load::Loading) => browse_skeleton(ui, kind),
        Some(Load::Failed(e)) => view::failed(s, ui, e, retry_browse)
            .key(format!("lists/failed/{}", kind.lower())).transition(Transition::none()),
        Some(Load::Ready(list)) if list.is_empty() => browse_empty(ui, kind, &new_label),
        Some(Load::Ready(list)) => browse_grid(s, ui, kind, list),
    };
    let c = col().key(format!("lists/browse/{}", kind.lower())).w_full().gap(18.0)
        .child(section_bar(s, ui))
        .child(head)
        .child(body);
    shell(root, c)
}

fn browse_skeleton(ui: &Ui, kind: Kind) -> El {
    let t = &ui.t;
    let avail = ui.w - 2.0 * (PAD + INSET);
    let cols = ((avail + GAP) / (POSTER_W + GAP)).floor().max(2.0);
    let card_w = ((avail - (cols - 1.0) * GAP) / cols).floor();
    let count = (cols as usize * 2).max(8);
    let mut cards = row().key(format!("lists/skeleton-cards/{}", kind.lower())).w_full().gap(GAP).flex_wrap();
    for i in 0..count {
        cards = cards.child(col().key(format!("lists/skeleton/{}/{i}", kind.lower())).w(card_w).gap(6.0)
            .child(el().size(card_w, card_w * 1.5).radius(8.0).fill(t.control_track))
            .child(row().h(20.0).items_center().child(view::bar(ui, card_w * 0.82, 11.0)))
            .child(row().h(18.0).items_center().child(view::bar(ui, card_w * 0.45, 9.0))));
    }
    col().key(format!("lists/loading/{}", kind.lower())).w_full().gap(20.0)
        .transition(Transition::none()).instant_entrances().child(cards)
}

fn browse_empty(ui: &Ui, kind: Kind, new_label: &str) -> El {
    let t = &ui.t;
    let (heading, detail, glyph) = match kind {
        Kind::Collection => (
            "No collections yet",
            "Group titles into a collection to keep a shelf, series or marathon together.",
            &icons::COLLECTION,
        ),
        Kind::Playlist => (
            "No playlists yet",
            "Make a playlist to queue up films, episodes and songs in your own order.",
            &icons::LIST,
        ),
    };
    let kind_copy = kind;
    col().key(format!("lists/empty/{}", kind.lower())).role("status").w_full().py(54.0).gap(12.0).items_center()
        .child(el().size(52.0, 52.0).radius(26.0).fill(t.control_off).center().child(icon(glyph, 22.0).color(t.text_secondary)))
        .child(text(heading).font(view::H2).color(t.text))
        .child(text(detail).font(view::BODY).color(t.text_secondary).wrap().max_w(360.0).center())
        .child(view::button_icon(ui, "lists/empty-new", Some(&icons::PLUS), new_label, true).mt(4.0)
            .on_press(move |s: &mut State| open_create(s, kind_copy)))
}

fn browse_grid(s: &State, ui: &Ui, kind: Kind, list: &[MediaSummary]) -> El {
    let t = &ui.t;
    let card_w = grid_card_w(ui.w);
    let motion = crate::filters::grid_move_motion(ui);
    let presence = crate::filters::poster_motion(ui);
    let mut grid = row().key(format!("lists/grid/{}", kind.lower())).w_full().gap(GAP).flex_wrap()
        .child_exit(presence);
    for m in list {
        let id = m.id.clone();
        let name = m.name.clone();
        let url = s.poster_url_w(m.poster.as_ref(), card_w);
        let pic = view::picture(s, ui, format!("lists/{}/pic/{}", kind.lower(), m.id), url, m.poster_hash.as_ref(), &m.name)
            .size(card_w, card_w * 1.5).radius(8.0).clip_rounded(8.0);
        let (pid, pname) = (id.clone(), name.clone());
        let name_sec = name.clone();
        let id_sec = id.clone();
        let focus = el().absolute(0.0, 0.0).size(card_w, card_w * 1.5).radius(8.0)
            .focus_ring(view::FOCUS_RING_W, -view::FOCUS_RING_W, ui.focus).inert().a11y_hidden();
        let sub = card_sub(kind, m.child_count);
        let card = col().key(format!("lists/card/{}/{}", kind.lower(), m.id)).role("button").label(name.clone()).focusable(true)
            .w(card_w).gap(6.0).cursor(rune::Cursor::Pointer)
            .motion(motion).transition(presence)
            .on_press(move |s: &mut State, tx: &mut Tx| match kind {
                Kind::Collection => open_collection(s, &pid, &pname, Some(tx)),
                Kind::Playlist => open_playlist(s, &pid, &pname, Some(tx)),
            })
            .on_secondary_press(move |s: &mut State, press: rune::PointerPress, tx: &mut Tx| open_card_menu(s, kind, &id_sec, &name_sec, press, tx))
            .child(pic)
            .child(text(name).font(view::BODY).color(t.text).truncate())
            .child(text(sub).font(view::SMALL).color(t.text_secondary).truncate())
            .child(focus);
        grid = grid.child(card);
    }
    grid
}

// ── Collection and Playlist detail pages ──────────────────────────────────────────────

pub fn toggle_overview(s: &mut State) {
    if let Some(p) = s.lists.page.as_mut() { p.overview_open = !p.overview_open; }
}

fn is_playable_kind(kind: &str) -> bool {
    matches!(kind, "Movie" | "Episode" | "Video" | "MusicVideo")
}

fn fmt_duration_secs(secs: f64, compact: bool) -> String {
    let total = secs.max(0.0).round() as u64;
    if compact {
        let (m, s) = (total / 60, total % 60);
        return format!("{m}:{s:02}");
    }
    let min = (total + 30) / 60;
    if min >= 60 { format!("{}h {:02}m", min / 60, min % 60) } else { format!("{min}m") }
}

fn fmt_total(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let min = total / 60;
    if min >= 60 { format!("{}h {}m", min / 60, min % 60) } else { format!("{min}m") }
}

fn page_playable(s: &State) -> Vec<Item> {
    let Some(p) = s.lists.page.as_ref() else { return Vec::new() };
    match &p.data {
        PageData::Collection(Load::Ready(items)) => items.iter().filter(|i| is_playable_kind(&i.kind)).cloned().collect(),
        PageData::Playlist(Load::Ready(entries)) => entries.iter().map(|e| &e.item).filter(|i| is_playable_kind(&i.kind)).cloned().collect(),
        _ => Vec::new(),
    }
}

fn play_page(s: &mut State, shuffle: bool) {
    let items = page_playable(s);
    if items.is_empty() { return; }
    let idx = if shuffle {
        let n = items.len();
        s.lists.shuffle_seq = s.lists.shuffle_seq.wrapping_mul(6364136223846793005).wrapping_add(1);
        (s.lists.shuffle_seq >> 33) as usize % n
    } else {
        0
    };
    let it = &items[idx];
    crate::playback::play(s, it.id.clone(), it.title.clone(), it.sub.clone(), if it.played { 0.0 } else { it.position });
}

fn play_entry(s: &mut State, item: &Item) {
    if item.kind == "Audio" {
        crate::toast::notice(s, "Audio playback isn't available in Splice yet.");
        return;
    }
    if is_playable_kind(&item.kind) {
        crate::playback::play(s, item.id.clone(), item.title.clone(), item.sub.clone(), if item.played { 0.0 } else { item.position });
    } else {
        crate::open_item(s, item, None);
    }
}

pub fn page(s: &State, ui: &Ui, p: &ListPage) -> El {
    let mut root = el().key(format!("list-page/{}", p.id)).role("region").label(p.name.clone())
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(ui.t.card)
        .focusable(true).tab_index(-1).no_focus_ring()
        .transition(view::sheet_transition());
    if s.detail.is_some() || s.screen != Screen::Main || s.player_visible() {
        root = root.inert();
    } else {
        root = root.on_escape(|s: &mut State, _: &mut Tx| close_page(s));
    }
    let scroll = |body: El| el().key("list-page/scroll").w_full().h_full().scroll(ScrollSpec::default()).scroll_margin(4.0)
        .on_scroll_offset(|pos| crate::images::note_scroll_y(pos.offset[1]))
        .child(body.pb(40.0));
    let failed_info = match &p.info { Load::Failed(e) => Some(e.clone()), _ => None };
    let failed_data = match &p.data {
        PageData::Collection(Load::Failed(e)) | PageData::Playlist(Load::Failed(e)) => Some(e.clone()),
        _ => None,
    };
    if let Some(e) = failed_info.or(failed_data) {
        if !matches!(p.info, Load::Ready(_)) {
            return root.child(scroll(view::failed(s, ui, &e, retry_page)
                .key(format!("list-failed/{}", p.id)).transition(Transition::none())));
        }
    }
    let info = match &p.info {
        Load::Ready(i) => i,
        _ => return root.child(scroll(page_skeleton(ui, p.kind))),
    };
    let loading_data = match &p.data {
        PageData::Collection(Load::Loading) | PageData::Playlist(Load::Loading) => true,
        PageData::Collection(Load::Failed(_)) | PageData::Playlist(Load::Failed(_)) => true,
        _ => false,
    };
    let body = if loading_data {
        detail_header(s, ui, p, info)
            .child(col().w_full().px(DETAIL_PX).pt(28.0).gap(14.0)
                .child(row().h(24.0).items_center().child(view::bar(ui, 96.0, 15.0)))
                .child(if p.kind == Kind::Collection { grid_skeleton(ui, DETAIL_PX) } else { list_skeleton(ui) }))
    } else {
        match p.kind {
            Kind::Collection => collection_body(s, ui, p, info),
            Kind::Playlist => playlist_body(s, ui, p, info),
        }
    };
    root.child(scroll(body))
}

fn page_skeleton(ui: &Ui, kind: Kind) -> El {
    let t = &ui.t;
    let hero_h = (ui.w * 9.0 / 16.0).clamp(320.0, 520.0);
    let stage = el().key("list/skeleton/hero").w_full().h(hero_h).fill(t.control_track);
    let over = row().pin(Some(32.0), None, Some(32.0), Some(24.0)).gap(24.0).items_end()
        .child(el().size(140.0, 210.0).radius(8.0).fill(t.control_off))
        .child(col().gap(10.0).grow(1.0).shrink().min_w(0.0)
            .child(row().h(TITLE_BOX_H).items_end().pb(10.0).child(view::bar(ui, 320.0, 28.0)))
            .child(row().h(20.0).items_center().child(view::bar(ui, 180.0, 11.0))));
    let actions = row().px(DETAIL_PX).gap(10.0).items_center()
        .child(el().h(38.0).w(112.0).radius(8.0).fill(t.control_track))
        .child(el().h(38.0).w(112.0).radius(8.0).fill(t.control_track))
        .child(el().h(38.0).w(112.0).radius(8.0).fill(t.control_track))
        .child(el().size(38.0, 38.0).radius(8.0).fill(t.control_track));
    let overview = col().px(DETAIL_PX).pt(18.0).gap(9.0)
        .child(view::bar(ui, 540.0, 10.0))
        .child(view::bar(ui, 460.0, 10.0));
    let body = if kind == Kind::Collection {
        col().px(DETAIL_PX).pt(28.0).gap(14.0)
            .child(row().h(24.0).items_center().child(view::bar(ui, 96.0, 15.0)))
            .child(grid_skeleton(ui, DETAIL_PX))
    } else {
        col().w_full()
            .child(row().px(DETAIL_PX).pt(24.0).pb(12.0).child(view::bar(ui, 96.0, 15.0)))
            .child(list_skeleton(ui))
    };
    col().key(format!("list/skeleton/{}", kind.lower())).w_full().transition(Transition::none()).instant_entrances()
        .child(stage.child(over))
        .child(actions.pt(18.0))
        .child(overview)
        .child(body)
}

/// The detail hero (backdrop, poster, title, meta), shared by collections and playlists and by
/// the loading state so the page never shifts when the data lands.
fn detail_header(s: &State, ui: &Ui, p: &ListPage, info: &Info) -> El {
    let t = &ui.t;
    let hero_h = (ui.w * 9.0 / 16.0).clamp(320.0, 520.0);
    let hero_w = (ui.w - 2.0 * INSET).max(0.0);
    let (poster, poster_hash, backdrop, backdrop_hash) = match (&p.data, p.kind) {
        (PageData::Playlist(Load::Ready(entries)), Kind::Playlist) => {
            let first_video = entries.iter().find(|e| e.item.kind != "Audio").map(|e| &e.item);
            let first = entries.first().map(|e| &e.item);
            let poster = info.poster.clone().or_else(|| first.and_then(|i| i.image.clone()))
                .or_else(|| first_video.and_then(|i| i.image.clone()));
            let poster_hash = info.poster_hash.clone().or_else(|| first.and_then(|i| i.image_hash.clone()));
            let backdrop = info.backdrop.clone().or_else(|| first_video.and_then(|i| i.backdrop.clone()))
                .or_else(|| first.and_then(|i| i.backdrop.clone()));
            let backdrop_hash = info.backdrop_hash.clone().or_else(|| first_video.and_then(|i| i.backdrop_hash.clone()));
            (poster, poster_hash, backdrop, backdrop_hash)
        }
        _ => (info.poster.clone(), info.poster_hash.clone(), info.backdrop.clone(), info.backdrop_hash.clone()),
    };
    let ready = |url: Option<String>| url.and_then(|u| s.images.get(&u)).filter(|i| i.is_ready());
    let full = s.backdrop_url_w(backdrop.as_ref(), ui.w);
    let low = s.backdrop_low_url(backdrop.as_ref());
    let hero_urls: Vec<String> = [low.clone(), full.clone()].into_iter().flatten().collect();
    let mut stage = el().key("list/hero").w_full().h(hero_h).fill(t.control_track);
    if let Some(b) = view::backdrop_blur(s, backdrop_hash.as_ref()) {
        stage = stage.child(view::backdrop_layer(&b, hero_w, hero_h)
            .key("list/hero/blur").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)));
    }
    let fade = Transition::opacity().springs(view::springs());
    for (stage_key, url) in [("list/hero/low", low), ("list/hero/full", full)] {
        if let Some(img) = ready(url.clone()) {
            let url = url.unwrap_or_default();
            stage = stage.child(view::backdrop_layer(&img, hero_w, hero_h)
                .key(format!("{stage_key}/{url}")).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).transition(fade));
        }
    }
    let stage = if hero_urls.is_empty() { stage } else {
        crate::images::attach_watch(stage, &format!("list/{}/{}/hero", p.kind.lower(), p.id), &hero_urls, ui.w, ui.h)
    };
    let scrim = el().key("list/hero/scrim").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .transition(Transition::none())
        .linear_gradient(std::f32::consts::PI, [(0.0, t.card.alpha(0.0)), (0.55, t.card.alpha(0.55)), (1.0, t.card)]);
    let title = view::swap(format!("list/title/{}", info.title), text(info.title.as_str()).font(TextStyle::new(38.0, 700.0)).color(t.text).wrap().max_lines(2).max_w(720.0));
    let title_box = col().key("list/title-box").w_full().h(TITLE_BOX_H).justify_end().child(title);
    let mut meta_parts: Vec<String> = Vec::new();
    let mut total = 0.0;
    match &p.data {
        PageData::Collection(Load::Ready(items)) => {
            meta_parts.push(card_sub(Kind::Collection, items.len()));
            total += items.iter().map(|i| i.runtime_secs).sum::<f64>();
        }
        PageData::Playlist(Load::Ready(entries)) => {
            let n = entries.len();
            let videos = entries.iter().filter(|e| e.item.kind != "Audio").count();
            let tracks = n - videos;
            if videos > 0 && tracks > 0 {
                meta_parts.push(format!("{n} items"));
                meta_parts.push(format!("{videos} {}", if videos == 1 { "video" } else { "videos" }));
                meta_parts.push(format!("{tracks} {}", if tracks == 1 { "track" } else { "tracks" }));
            } else if tracks > 0 {
                meta_parts.push(format!("{tracks} {}", if tracks == 1 { "track" } else { "tracks" }));
            } else {
                meta_parts.push(card_sub(Kind::Playlist, n));
            }
            total += entries.iter().map(|e| e.item.runtime_secs).sum::<f64>();
        }
        _ => {}
    }
    if total > 0.0 { meta_parts.push(fmt_total(total)); }
    if let Some(runtime) = &info.runtime && meta_parts.is_empty() { meta_parts.push(runtime.clone()); }
    let meta = meta_parts.join("  ·  ");
    let meta_line = el().key("list/meta").w_full().h(20.0).items_center()
        .child(view::swap(format!("list/meta/{meta}"), text(meta.as_str()).font(view::BODY).color(t.text_secondary).truncate()));
    let poster_el = if poster.is_none() && p.kind == Kind::Playlist {
        el().key("list/poster").size(140.0, 210.0).radius(8.0).fill(t.control_track).center()
            .child(icon(&icons::MUSIC, 48.0).color(t.text_secondary))
    } else {
        view::picture(s, ui, format!("list/{}/poster/{}", p.kind.lower(), p.id),
            s.poster_url_w(poster.as_ref(), 140.0), poster_hash.as_ref(), &info.title)
            .key("list/poster").size(140.0, 210.0).radius(8.0).clip_rounded(8.0)
    };
    let block = col().gap(10.0).shrink().grow(1.0).min_w(0.0).child(title_box).child(meta_line);
    let over = row().key("list/hero/over").pin(Some(DETAIL_PX), None, Some(DETAIL_PX), Some(24.0))
        .gap(24.0).items_end().child(poster_el).child(block);
    col().w_full().gap(18.0).child(stage.child(scrim).child(over))
}

fn action_button(ui: &Ui, key: &str, glyph: &'static rune::Icon, label: &str, primary: bool, enabled: bool, help: Option<&str>) -> El {
    let t = &ui.t;
    let ink = if !enabled {
        if primary { t.bg.alpha(0.75) } else { t.text_secondary.alpha(0.6) }
    } else if primary { t.bg } else { t.text };
    let words = row().gap(7.0).items_center()
        .child(icon(glyph, 14.0).color(ink).a11y_hidden())
        .child(text(label).font(view::BUTTON).color(ink));
    let mut b = el().key(key).role("button").label(label).focusable(enabled)
        .h(38.0).px(16.0).center().radius(8.0)
        .fill(match (primary, enabled) {
            (true, true) => t.text,
            (true, false) => t.text.alpha(0.28),
            (false, true) => t.control_off,
            (false, false) => t.control_off,
        })
        .child(words);
    if let Some(h) = help { b = b.help(h); }
    if enabled {
        if primary { b = b.hover_fill(t.text.alpha(0.85)); }
        else { b = b.hover_fill(t.control_track); }
        b = b.cursor(rune::Cursor::Pointer);
    }
    b
}

fn detail_actions(s: &State, ui: &Ui, p: &ListPage, info: &Info) -> El {
    let playable = page_playable(s).len();
    let has_audio = match &p.data {
        PageData::Playlist(Load::Ready(entries)) => entries.iter().any(|e| e.item.kind == "Audio"),
        _ => false,
    };
    let play_help = if playable == 0 {
        Some(if has_audio { "Audio-only playlists can't play in Splice yet" } else { "Nothing to play yet" })
    } else { None };
    let mut play = action_button(ui, "list/play", &icons::PLAY, "Play", true, playable > 0, play_help);
    if playable > 0 { play = play.on_press(|s: &mut State| play_page(s, false)); }
    let mut shuffle = action_button(ui, "list/shuffle", &icons::SHUFFLE, "Shuffle", false, playable > 0, play_help);
    if playable > 0 { shuffle = shuffle.on_press(|s: &mut State| play_page(s, true)); }
    let kind = p.kind;
    let (id, name) = (p.id.clone(), info.title.clone());
    let add = action_button(ui, "list/add-items", &icons::PLUS, "Add items", false, true, None)
        .on_press(move |s: &mut State| open_item_picker(s, kind, &id, &name));
    let (mid, mname) = (p.id.clone(), info.title.clone());
    let more = el().key("list/more").role("button").label("More actions").help("More actions").focusable(true)
        .size(38.0, 38.0).center().radius(8.0)
        .fill(ui.t.control_off).hover_fill(ui.t.control_track).cursor(rune::Cursor::Pointer)
        .child(icon(&icons::MORE, 16.0).color(ui.t.text).a11y_hidden())
        .on_press(move |s: &mut State, tx: &mut Tx| open_more_menu(s, kind, &mid, &mname, "list/more", tx));
    row().key("list/actions").px(DETAIL_PX).gap(10.0).items_center().instant_changes()
        .child(play).child(shuffle).child(add).child(more)
}

fn overview_block(_s: &State, ui: &Ui, p: &ListPage, info: &Info) -> El {
    if info.overview.trim().is_empty() { return el(); }
    let t = &ui.t;
    let lh = 21.0;
    let open = p.overview_open;
    let mut txt = text(info.overview.as_str()).font(view::BODY.lh(lh)).color(t.text).wrap().w_full()
        .selectable(true).selection_color(t.text.alpha(0.22));
    if !open { txt = txt.max_lines(3); }
    let mut c = col().key("list/overview").w_full().max_w(820.0 + 64.0).px(DETAIL_PX).gap(6.0)
        .child(el().w_full().h(lh * 3.0).child(view::swap(format!("list/overview/{}", info.overview.len()), txt)));
    if info.overview.len() > 320 {
        let label = if open { "Show less" } else { "Show more" };
        c = c.child(row().child(text(label).key("list/overview/more")
            .role("button").label(label).focusable(true).cursor(rune::Cursor::Pointer)
            .font(view::SMALL).color(t.text_secondary).hover_brightness(1.25)
            .on_press(|s: &mut State| toggle_overview(s))));
    }
    c
}

fn grid_skeleton(ui: &Ui, px: f32) -> El {
    let t = &ui.t;
    let avail = ui.w - 2.0 * (px + INSET);
    let cols = ((avail + GAP) / (POSTER_W + GAP)).floor().max(2.0);
    let card_w = ((avail - (cols - 1.0) * GAP) / cols).floor();
    let count = (cols as usize).max(4);
    let mut cards = row().key("list/grid-skeleton").w_full().gap(GAP).flex_wrap();
    for i in 0..count {
        cards = cards.child(col().key(format!("list/grid-skeleton/{i}")).w(card_w).gap(6.0)
            .child(el().size(card_w, card_w * 1.5).radius(8.0).fill(t.control_track))
            .child(row().h(20.0).items_center().child(view::bar(ui, card_w * 0.82, 11.0)))
            .child(row().h(18.0).items_center().child(view::bar(ui, card_w * 0.5, 9.0))));
    }
    cards
}

fn list_skeleton(ui: &Ui) -> El {
    let t = &ui.t;
    (0..4).fold(col().key("list/rows-skeleton").w_full().px(DETAIL_PX).gap(LIST_ROW_GAP), |c, i| {
        c.child(row().key(format!("list/rows-skeleton/{i}")).w_full().h(LIST_ROW_H).gap(14.0).items_center().px(12.0)
            .child(el().size(16.0, 28.0).radius(4.0).fill(t.control_track))
            .child(el().size(88.0, 50.0).radius(6.0).fill(t.control_track))
            .child(col().gap(8.0).grow(1.0)
                .child(view::bar(ui, 240.0, 11.0))
                .child(view::bar(ui, 140.0, 9.0)))
            .child(view::bar(ui, 44.0, 9.0)))
    })
}

fn collection_body(s: &State, ui: &Ui, p: &ListPage, info: &Info) -> El {
    let t = &ui.t;
    let items: &[Item] = match &p.data { PageData::Collection(Load::Ready(items)) => items, _ => &[] };
    let (pid, pname) = (p.id.clone(), info.title.clone());
    let header = detail_header(s, ui, p, info)
        .child(detail_actions(s, ui, p, info))
        .child(overview_block(s, ui, p, info));
    let grid = if items.is_empty() {
        col().key("collection/empty").w_full().py(36.0).gap(10.0).items_center()
            .child(text("No titles yet").font(view::H2).color(t.text))
            .child(text("Add films and shows from your library to build this collection.").font(view::SMALL).color(t.text_secondary))
            .child(view::button_icon(ui, "collection/empty-add", Some(&icons::PLUS), "Add items", true).mt(4.0)
                .on_press(move |s: &mut State| open_item_picker(s, Kind::Collection, &pid, &pname)))
    } else {
        let avail = ui.w - 2.0 * (DETAIL_PX + INSET);
        let cols = ((avail + GAP) / (POSTER_W + GAP)).floor().max(2.0);
        let card_w = ((avail - (cols - 1.0) * GAP) / cols).floor();
        let page_scope = format!("collection/{}", p.id);
        let mut cards = row().key("collection/items-grid").w_full().gap(GAP).flex_wrap();
        for it in items {
            cards = cards.child(view::poster(s, ui, &page_scope, it, card_w, Some(&page_scope)));
        }
        col().key("collection/items").w_full().gap(14.0)
            .child(row().gap(10.0).items_center()
                .child(text("Titles").font(view::H2).color(t.text))
                .child(text(card_sub(Kind::Collection, items.len())).font(view::SMALL).color(t.text_secondary)))
            .child(cards)
    };
    col().key(format!("collection/body/{}", p.id)).w_full().gap(18.0)
        .child(header)
        .child(grid.px(DETAIL_PX).pt(10.0))
}

thread_local! {
    static REORDER: std::cell::RefCell<Option<(String, usize, usize, f32)>> = const { std::cell::RefCell::new(None) };
}

fn reordering(playlist_id: &str) -> Option<(usize, usize, f32)> {
    REORDER.with(|c| {
        let b = c.borrow();
        b.as_ref().filter(|r| r.0 == playlist_id).map(|r| (r.1, r.2, r.3))
    })
}

fn drag_entry(s: &mut State, d: &mut Drag, tx: &mut Tx, playlist_id: &str, i: usize, n: usize) {
    let slot = |dy: f32| (i as f32 + (dy / LIST_PITCH).round()).clamp(0.0, (n.max(1) - 1) as f32) as usize;
    match d.phase {
        Phase::Down => REORDER.with(|c| *c.borrow_mut() = None),
        Phase::Move if d.dy.abs() >= 6.0 => {
            REORDER.with(|c| *c.borrow_mut() = Some((playlist_id.to_string(), i, slot(d.dy), d.dy)));
            tx.animated();
        }
        Phase::Up => {
            let was = REORDER.with(|c| c.borrow_mut().take()).is_some();
            if !was { return; }
            if !d.cancelled() { move_playlist_entry(s, playlist_id, i, slot(d.dy)); }
            tx.animated();
        }
        _ => {}
    }
}

fn entry_art_url(s: &State, it: &Item) -> Option<String> {
    if it.kind == "Audio" {
        let px = crate::bucket(50.0 * crate::scale());
        s.image_url("Primary", it.image.as_ref(), px, px, api::QUALITY_POSTER)
    } else {
        s.still_url_w(it.image.as_ref(), 88.0)
    }
}

fn playlist_body(s: &State, ui: &Ui, p: &ListPage, info: &Info) -> El {
    let t = &ui.t;
    let entries: &[PlaylistEntry] = match &p.data { PageData::Playlist(Load::Ready(entries)) => entries, _ => &[] };
    let has_audio = entries.iter().any(|e| e.item.kind == "Audio");
    let header = detail_header(s, ui, p, info)
        .child(detail_actions(s, ui, p, info));
    let note = has_audio.then(|| row().key("playlist/audio-note").px(DETAIL_PX).items_center().gap(7.0)
        .child(icon(&icons::MUSIC, 13.0).color(t.text_secondary).a11y_hidden())
        .child(text("Audio tracks are listed here, but can't be played in Splice yet.").font(view::SMALL).color(t.text_secondary)));
    let header = if let Some(note) = note { header.child(note).child(overview_block(s, ui, p, info)) } else { header.child(overview_block(s, ui, p, info)) };
    let list = if entries.is_empty() {
        let (pid, pname) = (p.id.clone(), info.title.clone());
        col().key("playlist/empty").w_full().py(36.0).gap(10.0).items_center()
            .child(text("This playlist is empty").font(view::H2).color(t.text))
            .child(text("Add films, episodes and songs from your library.").font(view::SMALL).color(t.text_secondary))
            .child(view::button_icon(ui, "playlist/empty-add", Some(&icons::PLUS), "Add items", true).mt(4.0)
                .on_press(move |s: &mut State| open_item_picker(s, Kind::Playlist, &pid, &pname)))
    } else {
        let drag = reordering(&p.id);
        let n = entries.len();
        let mut order: Vec<usize> = (0..n).collect();
        if let Some((from, to, _)) = drag && from < n && to < n {
            let moved = order.remove(from);
            order.insert(to, moved);
        }
        let mut col_rows = col().key("playlist/rows").w_full().gap(LIST_ROW_GAP);
        for &i in &order {
            let e = &entries[i];
            let it = &e.item;
            let row_key = format!("playlist/{}/row/{}", p.id, e.entry_id);
            let pid = p.id.clone();
            let eid = e.entry_id.clone();
            let pid_drag = pid.clone();
            let drag_handle = el().key(format!("playlist/{}/drag/{}", p.id, e.entry_id))
                .role("button").label(format!("Reorder {}", it.title)).help("Drag to reorder").focusable(true)
                .size(26.0, 44.0).center().radius(6.0).hover_fill(t.control_off)
                .cursor(if drag.is_some() { rune::Cursor::Grabbing } else { rune::Cursor::Grab })
                .on_drag(move |s: &mut State, d: &mut Drag, tx: &mut Tx| drag_entry(s, d, tx, &pid_drag, i, n))
                .on_press(|_: &mut State, tx: &mut Tx| tx.live_only())
                .child(icon(&icons::GRIP, 16.0).color(t.text_secondary).a11y_hidden());
            let art = if it.kind == "Audio" {
                view::picture(s, ui, format!("playlist/art/{}", e.entry_id), entry_art_url(s, it), it.image_hash.as_ref(), &it.title)
                    .size(50.0, 50.0).radius(6.0).clip_rounded(6.0)
            } else {
                view::picture(s, ui, format!("playlist/art/{}", e.entry_id), entry_art_url(s, it), it.image_hash.as_ref(), &it.title)
                    .size(88.0, 50.0).radius(6.0).clip_rounded(6.0)
            };
            let sub_row = if it.kind == "Audio" {
                row().gap(6.0).items_center()
                    .child(icon(&icons::MUSIC, 12.0).color(t.text_secondary).a11y_hidden())
                    .child(text(it.sub.as_str()).font(view::SMALL).color(t.text_secondary).truncate())
            } else {
                row().gap(6.0).items_center()
                    .child(text(it.sub.as_str()).font(view::SMALL).color(t.text_secondary).truncate())
            };
            let pid_rm = pid.clone();
            let eid_rm = eid.clone();
            let remove = el().key(format!("playlist/{}/remove/{}", p.id, e.entry_id))
                .role("button").label(format!("Remove {} from playlist", it.title)).help("Remove from playlist").focusable(true)
                .size(32.0, 32.0).center().radius(8.0).hover_fill(t.control_off).cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut State| remove_playlist_entry(s, &pid_rm, &eid_rm))
                .child(icon(&rune_kit_core::glyphs::CLOSE, 14.0).color(t.text_secondary).a11y_hidden());
            let click_item = it.clone();
            let target = Target::item(it);
            let pid_click = pid.clone();
            let mut row_el = row().key(row_key).role("button").label(it.title.clone()).focusable(true)
                .w_full().h(LIST_ROW_H).gap(12.0).px(8.0).pr(10.0).items_center().radius(10.0)
                .hover_fill(t.hover).focus_inset(ui).cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut State| {
                    if reordering(&pid_click).is_some() { return; }
                    play_entry(s, &click_item);
                })
                .on_secondary_press(move |s: &mut State, press: rune::PointerPress, tx: &mut Tx| {
                    crate::card_menu::open(s, target.clone(), crate::card_menu::Place::Card(false), press, tx);
                })
                .child(drag_handle)
                .child(text(format!("{}", i + 1)).font(view::SMALL).color(t.text_secondary).w(22.0).center())
                .child(art)
                .child(col().gap(4.0).grow(1.0).shrink().min_w(0.0)
                    .child(text(it.title.as_str()).font(view::BODY).color(t.text).truncate())
                    .child(sub_row))
                .child(text(fmt_duration_secs(it.runtime_secs, it.kind == "Audio")).font(view::SMALL).color(t.text_secondary))
                .child(remove);
            if let Some((from, to, dy)) = drag && from == i {
                if !ui.reduced { row_el = row_el.shadow(14.0, 24.0, t.shadow); }
                row_el = row_el.offset(0.0, (from as f32 - to as f32) * LIST_PITCH + dy);
            }
            col_rows = col_rows.child(row_el);
        }
        col().key("playlist/list").w_full().pt(8.0).child(col_rows)
    };
    col().key(format!("playlist/body/{}", p.id)).w_full().gap(18.0)
        .child(header)
        .child(list.px(DETAIL_PX))
}
// ── Overlay: pickers and dialogs ───────────────────────────────────────────────────────

fn dialog_input(ui: &Ui, key: &str, edit: &TextEdit, label: &str, placeholder: &str) -> El {
    text_input(edit, view::BODY).key(key.to_owned()).label(label).placeholder(placeholder, ui.t.text_secondary).color(ui.t.text)
        .single_line().w_full().h(40.0).px(12.0).align_y(Align::Center).radius(8.0).fill(ui.t.control_off)
}

fn field_label(ui: &Ui, label: &str) -> El {
    text(label).font(view::SMALL).color(ui.t.text_secondary)
}

fn checkbox(ui: &Ui, checked: bool) -> El {
    let t = &ui.t;
    let base = el().size(18.0, 18.0).shrink().center();
    if checked {
        base.radius(5.0).fill(t.text).child(icon(&icons::CHECK, 13.0).color(t.bg).a11y_hidden())
    } else {
        base.radius(5.0).border(1.5, t.text_secondary.alpha(0.55))
    }
}

pub fn overlay(s: &State, ui: &Ui, layer: &mut Vec<El>) {
    if let Some(ip) = &s.lists.item_picker {
        let k = ip.kind;
        let name = ip.name.clone();
        let q = ip.query.text.trim().to_lowercase();
        let matches: Vec<&Item> = s.index.iter()
            .filter(|i| q.is_empty() || i.title.to_lowercase().contains(&q))
            .take(80).collect();
        let selected_count = ip.selected.len();
        let mut rows = col().key("lists/item-picker/list").w_full().gap(2.0);
        if matches.is_empty() {
            rows = rows.child(text(if s.index.is_empty() { "Your library index hasn't loaded yet." } else { "No matching titles." })
                .font(view::SMALL).color(ui.t.text_secondary).py(18.0).center().w_full());
        }
        for it in matches {
            let id = it.id.clone();
            let sel = ip.selected.contains(&it.id);
            let sub = match it.kind.as_str() {
                "Series" => if it.year.is_empty() { "Series".into() } else { format!("Series · {}", it.year) },
                _ => if it.year.is_empty() { it.kind.clone() } else { format!("{} · {}", if it.kind.is_empty() { "Title" } else { &it.kind }, it.year) },
            };
            let pic = view::picture(s, ui, format!("lists/item-picker/pic/{}", it.id),
                s.poster_url_w(it.image.as_ref(), 28.0), it.image_hash.as_ref(), &it.title)
                .size(28.0, 42.0).radius(4.0).clip_rounded(4.0);
            let title = it.title.clone();
            let row_el = row().key(format!("lists/item-picker/row/{}", it.id)).role("checkbox").checked(sel).label(title.clone())
                .focusable(true).w_full().h(52.0).gap(12.0).px(8.0).items_center().radius(8.0)
                .fill(if sel { ui.t.control_off } else { Color::TRANSPARENT })
                .hover_fill(ui.t.hover).cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut State| {
                    if let Some(p) = s.lists.item_picker.as_mut() {
                        if !p.selected.remove(&id) { p.selected.insert(id.clone()); }
                    }
                })
                .child(pic)
                .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
                    .child(text(title).font(view::BODY).color(ui.t.text).truncate())
                    .child(text(sub).font(view::SMALL).color(ui.t.text_secondary).truncate()))
                .child(checkbox(ui, sel));
            rows = rows.child(row_el);
        }
        let body = col().w_full().gap(12.0)
            .child(dialog_input(ui, "lists/item-picker/search", &ip.query, "Search", "Search movies and shows")
                .on_edit(item_picker_query_mut)
                .on_input_change(|_: &mut State, tx: &mut Tx| tx.instant()))
            .child(col().key("lists/item-picker/scroll").w_full().max_h(360.0).scroll(ScrollSpec::default()).scroll_margin(4.0).child(rows));
        let add_label = if selected_count == 0 { "Add".to_string() } else {
            format!("Add {selected_count} {}", if selected_count == 1 { "item" } else { "items" })
        };
        let footer = row().gap(8.0).items_center()
            .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.lists.item_picker = None).build(&ui.k).key("lists/item-picker/cancel"))
            .child(if selected_count == 0 {
                Button::new(add_label).variant(ButtonVariant::Submit).disabled(true).build(&ui.k).key("lists/item-picker/add")
            } else {
                Button::new(add_label).variant(ButtonVariant::Submit)
                    .on_press(|s: &mut State, _: &mut Tx| submit_item_picker(s)).build(&ui.k).key("lists/item-picker/add")
            });
        let _ = k;
        let title = format!("Add items to “{name}”");
        Dialog::new("lists/item-picker", title)
            .description("Choose titles from your library.")
            .width(540.0).fit().open(true).body_padded(true)
            .on_close(|s: &mut State| s.lists.item_picker = None)
            .child(body).footer(footer).build(&ui.k, layer);
    }
    if let Some(p) = &s.lists.picker {
        let kind = p.kind;
        let items = &p.items;
        let q = p.query.text.trim().to_lowercase();
        let state = browse_state(s, kind);
        let desc = match items.len() {
            1 => format!("Choose a {} for “{}”.", kind.lower(), items[0].title),
            n => format!("Choose a {} for {n} items.", kind.lower()),
        };
        let mut body = col().w_full().gap(10.0)
            .child(dialog_input(ui, "lists/picker/search", &p.query, "Search", &format!("Search {}", plural_lower(kind)))
                .on_edit(picker_query_mut)
                .on_input_change(|_: &mut State, tx: &mut Tx| tx.instant()));
        let list_el = match state {
            None | Some(Load::Loading) => {
                let mut sk = col().key("lists/picker/skeleton").w_full().gap(4.0).transition(Transition::none()).instant_entrances();
                for i in 0..3 {
                    sk = sk.child(row().key(format!("lists/picker/skeleton/{i}")).w_full().h(52.0).gap(12.0).px(8.0).items_center()
                        .child(el().size(28.0, 42.0).radius(4.0).fill(ui.t.control_track))
                        .child(col().gap(7.0).grow(1.0)
                            .child(view::bar(ui, 140.0, 11.0))
                            .child(view::bar(ui, 70.0, 9.0))));
                }
                sk
            }
            Some(Load::Failed(e)) => {
                let kind_copy = kind;
                col().key("lists/picker/failed").w_full().py(16.0).gap(10.0).items_center()
                    .child(text(e.as_str()).font(view::SMALL).color(ui.danger()).wrap().center())
                    .child(view::button_icon(ui, "lists/picker/retry", None, "Try again", false).h(30.0)
                        .on_press(move |s: &mut State| {
                            s.fresh.remove(if kind_copy == Kind::Collection { "lists-collections" } else { "lists-playlists" });
                            ensure_kind(s, kind_copy, true);
                        }))
            }
            Some(Load::Ready(list)) if list.is_empty() => {
                col().key("lists/picker/empty").w_full().py(20.0).gap(4.0).items_center()
                    .child(text(format!("No {} yet", plural_lower(kind))).font(view::BODY).color(ui.t.text))
                    .child(text(format!("Create one below and it'll be added right away.")).font(view::SMALL).color(ui.t.text_secondary))
            }
            Some(Load::Ready(list)) => {
                let filtered: Vec<&MediaSummary> = list.iter()
                    .filter(|m| q.is_empty() || m.name.to_lowercase().contains(&q))
                    .collect();
                let mut rows = col().key("lists/picker/list").w_full().gap(2.0);
                if filtered.is_empty() {
                    rows = rows.child(text(format!("No {} match “{}”.", plural_lower(kind), p.query.text.trim()))
                        .font(view::SMALL).color(ui.t.text_secondary).py(18.0).center().w_full());
                }
                for m in filtered {
                    let id = m.id.clone();
                    let name = m.name.clone();
                    let name_for_click = name.clone();
                    let sub = card_sub(kind, m.child_count);
                    let pic = view::picture(s, ui, format!("lists/picker/pic/{}", m.id),
                        s.poster_url_w(m.poster.as_ref(), 30.0), m.poster_hash.as_ref(), &m.name)
                        .size(30.0, 45.0).radius(4.0).clip_rounded(4.0);
                    let row_el = row().key(format!("lists/picker/row/{}", m.id)).role("button").label(name.clone())
                        .focusable(true).w_full().h(56.0).gap(12.0).px(8.0).items_center().radius(8.0)
                        .hover_fill(ui.t.hover).cursor(rune::Cursor::Pointer)
                        .on_press(move |s: &mut State| submit_picker_row(s, kind, id.clone(), name_for_click.clone()))
                        .child(pic)
                        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
                            .child(text(name).font(view::BODY).color(ui.t.text).truncate())
                            .child(text(sub).font(view::SMALL).color(ui.t.text_secondary).truncate()))
                        .child(icon(&icons::PLUS, 15.0).color(ui.t.text_secondary).a11y_hidden());
                    rows = rows.child(row_el);
                }
                col().key("lists/picker/scroll").w_full().max_h(300.0).scroll(ScrollSpec::default()).scroll_margin(4.0).child(rows)
            }
        };
        body = body.child(list_el);
        let footer = row().gap(8.0).items_center()
            .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.lists.picker = None).build(&ui.k).key("lists/picker/cancel"))
            .child(Button::new(format!("New {}…", kind.lower())).variant(ButtonVariant::Submit)
                .on_press(move |s: &mut State| {
                    let Some(p) = s.lists.picker.take() else { return };
                    open_create_for_subject(s, kind, p.items);
                }).build(&ui.k).key("lists/picker/new"));
        Dialog::new("lists/picker", format!("Add to {}", kind.lower()))
            .description(desc).width(500.0).fit().open(true).body_padded(true)
            .on_close(|s: &mut State| s.lists.picker = None)
            .child(body).footer(footer).build(&ui.k, layer);
    }
    if let Some(d) = &s.lists.create {
        let kind = d.kind;
        let mut body = col().w_full().gap(8.0)
            .child(field_label(ui, "Name"))
            .child(dialog_input(ui, "lists/create/name", &d.name, "Name", &format!("{} name", kind.label()))
                .on_edit(create_name_mut)
                .on_submit(|s: &mut State, tx: &mut Tx| submit_create(s, tx)));
        if let Some(err) = &d.error {
            body = body.child(text(err.as_str()).key("lists/create/error").font(view::SMALL).color(ui.danger()).wrap());
        }
        let mut footer = row().gap(8.0).items_center()
            .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.lists.create = None).build(&ui.k).key("lists/create/cancel"));
        if d.busy {
            footer = footer.child(Spinner::new().size(14.0).color(ui.t.text_secondary).build(&ui.k));
            footer = footer.child(Button::new("Create").variant(ButtonVariant::Submit).disabled(true).build(&ui.k).key("lists/create/submit"));
        } else {
            footer = footer.child(Button::new("Create").variant(ButtonVariant::Submit)
                .on_press(|s: &mut State, tx: &mut Tx| submit_create(s, tx)).build(&ui.k).key("lists/create/submit"));
        }
        let desc = match &d.subject {
            Some(items) if !items.is_empty() => format!("Creates the {} and adds {} {}.", kind.lower(), items.len(), if items.len() == 1 { "item" } else { "items" }),
            _ => format!("Give it a name. You can add items afterwards."),
        };
        Dialog::new("lists/create", format!("New {}", kind.lower()))
            .description(desc).width(420.0).fit().open(true).body_padded(true)
            .on_close(|s: &mut State| s.lists.create = None)
            .child(body).footer(footer).build(&ui.k, layer);
    }
    if let Some(d) = &s.lists.rename {
        let kind = d.kind;
        let mut body = col().w_full().gap(8.0)
            .child(field_label(ui, "Name"))
            .child(dialog_input(ui, "lists/rename/name", &d.name, "Name", &format!("{} name", kind.label()))
                .on_edit(rename_name_mut)
                .on_submit(|s: &mut State, tx: &mut Tx| submit_rename(s, tx)));
        if let Some(err) = &d.error {
            body = body.child(text(err.as_str()).key("lists/rename/error").font(view::SMALL).color(ui.danger()).wrap());
        }
        let footer = row().gap(8.0).items_center()
            .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.lists.rename = None).build(&ui.k).key("lists/rename/cancel"))
            .child(Button::new("Save").variant(ButtonVariant::Submit)
                .on_press(|s: &mut State, tx: &mut Tx| submit_rename(s, tx)).build(&ui.k).key("lists/rename/save"));
        Dialog::new("lists/rename", format!("Rename {}", kind.lower()))
            .description(format!("Choose a new name for this {}.", kind.lower()))
            .width(420.0).fit().open(true).body_padded(true)
            .on_close(|s: &mut State| s.lists.rename = None)
            .child(body).footer(footer).build(&ui.k, layer);
    }
    if let Some(d) = &s.lists.delete {
        let kind = d.kind;
        let name = d.name.clone();
        let what = match kind {
            Kind::Collection => "This removes the collection for everyone. The titles themselves stay in your library.",
            Kind::Playlist => "This removes the playlist and its order for everyone. The media files themselves aren't deleted.",
        };
        let title = match kind {
            Kind::Collection => format!("Delete collection “{name}”?"),
            Kind::Playlist => format!("Delete playlist “{name}”?"),
        };
        let footer = row().gap(8.0).items_center()
            .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.lists.delete = None).build(&ui.k).key("lists/delete/cancel"))
            .child(Button::new("Delete").variant(ButtonVariant::Danger)
                .on_press(|s: &mut State| confirm_delete(s)).build(&ui.k).key("lists/delete/confirm"));
        Dialog::new("lists/delete", title).description(what)
            .width(420.0).fit().open(true)
            .on_close(|s: &mut State| s.lists.delete = None)
            .footer(footer).build(&ui.k, layer);
    }
}