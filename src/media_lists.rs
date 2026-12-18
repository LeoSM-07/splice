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

/// The two kinds of media list this module edits.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Kind { Collection, Playlist }

/// The sort order of a Collections/Playlists "See all" page.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortKey { TitleAsc, TitleDesc, CountDesc, CountAsc }

impl SortKey {
    pub fn label(self) -> &'static str {
        match self { SortKey::TitleAsc => "Title A–Z", SortKey::TitleDesc => "Title Z–A", SortKey::CountDesc => "Most titles", SortKey::CountAsc => "Fewest titles" }
    }
    fn id(self) -> &'static str {
        match self { SortKey::TitleAsc => "title-asc", SortKey::TitleDesc => "title-desc", SortKey::CountDesc => "count-desc", SortKey::CountAsc => "count-asc" }
    }
    fn from_id(id: &str) -> SortKey {
        match id { "title-desc" => SortKey::TitleDesc, "count-desc" => SortKey::CountDesc, "count-asc" => SortKey::CountAsc, _ => SortKey::TitleAsc }
    }
}

/// A full grid page for one kind of list, opened from a Home row's "See all".
#[derive(Clone, Copy)]
pub struct BrowsePage { pub kind: Kind, pub sort: SortKey }

impl Kind {
    fn label(self) -> &'static str { match self { Kind::Collection => "Collection", Kind::Playlist => "Playlist" } }
    pub fn lower(self) -> &'static str { match self { Kind::Collection => "collection", Kind::Playlist => "playlist" } }
    pub fn plural(self) -> &'static str { match self { Kind::Collection => "Collections", Kind::Playlist => "Playlists" } }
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
    /// Items already in the target list (checked and disabled for collections; a quiet hint for
    /// playlists, where duplicates are allowed).
    pub existing: HashSet<String>,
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
    pub collections: Option<Load<Vec<MediaSummary>>>,
    pub playlists: Option<Load<Vec<MediaSummary>>>,
    pub picker: Option<Picker>,
    pub item_picker: Option<ItemPicker>,
    pub create: Option<CreateDialog>,
    pub rename: Option<RenameDialog>,
    pub delete: Option<DeleteDialog>,
    /// The playlist row currently under the pointer, so its drag handle and × show on hover.
    pub hovered_row: Option<String>,
}

impl Default for Lists {
    fn default() -> Self {
        Lists {
            collections: None,
            playlists: None,
            picker: None,
            item_picker: None,
            create: None,
            rename: None,
            delete: None,
            hovered_row: None,
        }
    }
}

impl Lists {
    pub(crate) fn reset(&mut self) { *self = Lists::default(); }
}

/// Opens the full grid for one kind ("See all" on a Home row) as an overlay page.
pub fn open_browse(s: &mut State, kind: Kind, tx: Option<&mut Tx>) {
    if !s.overlays.last().is_some_and(|o| matches!(o, crate::Overlay::Browse(b) if b.kind == kind)) {
        s.overlays.push(crate::Overlay::Browse(BrowsePage { kind, sort: SortKey::TitleAsc }));
    }
    ensure_kind(s, kind, false);
    if let Some(tx) = tx {
        let ring = tx.focus_visible();
        tx.focus_when_shown(format!("list-browse/{}", kind.lower()), ring);
    }
}

/// Headless helper for a sort menu selection.
pub fn sort_pick(s: &mut State, kind: Kind, pick: &str) {
    if let Some(b) = s.browse_page_mut(kind) { b.sort = SortKey::from_id(pick); }
}

// ── Loading browse lists and detail pages ─────────────────────────────────────────────

fn want_covers(s: &mut State, list: &[MediaSummary]) {
    if !s.sync { return; }
    let mut urls = Vec::new();
    for m in list {
        for c in &m.covers {
            for w in [75.0f32, 44.0, 13.0] {
                if let Some(u) = s.poster_url_w(c.image.as_ref(), w) { urls.push(u); }
            }
        }
    }
    s.want_urls(urls, false);
}

/// Loads both list collections for the Home shelves, the palette and detail-page collection
/// cards. Cheap when already fresh.
pub fn ensure_home_lists(s: &mut State) {
    if s.offline || s.session.is_none() { return; }
    ensure_collections(s, false);
    ensure_playlists(s, false);
}

fn ensure_collections(s: &mut State, force: bool) {
    if let Some(c) = s.cached::<Vec<MediaSummary>>("lists-collections") {
        if !matches!(s.lists.collections, Some(Load::Ready(_))) { s.lists.collections = Some(Load::Ready(c)); }
    } else if s.lists.collections.is_none() {
        s.lists.collections = Some(Load::Loading);
    }
    s.revalidate("lists-collections".into(), force, api::collections, |s, r| match r {
        Ok(list) => {
            want_covers(s, &list);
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
            want_covers(s, &list);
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

pub fn retry_browse(s: &mut State) {
    if let Some(b) = s.browse_page() { ensure_kind(s, b.kind, true); }
}

pub fn retry_page(s: &mut State) {
    if let Some(p) = s.top_list_page() { load_page(s, p.id.clone(), p.kind, true); }
}

fn want_cover_cells(s: &mut State, covers: &[api::Cover], width: f32) {
    if !s.sync { return; }
    let urls: Vec<String> = covers.iter().filter_map(|c| s.poster_url_w(c.image.as_ref(), width)).collect();
    s.want_urls(urls, false);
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
                let Some(p) = s.list_page_mut(Kind::Collection, &id) else { return };
                match r {
                    Ok(d) => {
                        p.name = d.info.title.clone();
                        p.info = Load::Ready(d.info.clone());
                        p.data = PageData::Collection(Load::Ready(d.items.clone()));
                        if s.sync {
                            let info = d.info.clone();
                            want_hero_images(s, &info);
                            want_collection_items(s, &d.items);
                            let covers: Vec<api::Cover> = d.items.iter().take(4).map(|i| api::Cover { image: i.image.clone(), hash: i.image_hash.clone() }).collect();
                            want_cover_cells(s, &covers, 75.0);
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
                let Some(p) = s.list_page_mut(Kind::Playlist, &id) else { return };
                match r {
                    Ok(d) => {
                        p.name = d.info.title.clone();
                        p.info = Load::Ready(d.info.clone());
                        p.data = PageData::Playlist(Load::Ready(d.entries.clone()));
                        if s.sync {
                            let info = d.info.clone();
                            want_hero_images(s, &info);
                            want_playlist_entries(s, &d.entries);
                            let covers: Vec<api::Cover> = d.entries.iter().take(4).map(|e| api::Cover { image: e.item.image.clone(), hash: e.item.image_hash.clone() }).collect();
                            want_cover_cells(s, &covers, 75.0);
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
    if matches!(s.overlays.last(), Some(crate::Overlay::List(p)) if p.kind == kind && p.id == id) { return; }
    s.lists.hovered_row = None;
    let page = ListPage { id: id.into(), kind, info, data, overview_open: false, name: name.to_string() };
    s.overlays.push(crate::Overlay::List(Box::new(page)));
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
    if s.list_page(kind, id).is_some() {
        load_page(s, id.to_string(), kind, force);
    }
}

fn restore_list_page(s: &mut State, kind: Kind, id: &str, prev: &Option<ListPage>) {
    if let Some(prev) = prev {
        if let Some(p) = s.list_page_mut(kind, id) { *p = prev.clone(); }
    }
}

/// Called by the card menu's "Remove from collection" on a collection detail page.
pub fn remove_from_collection_id(s: &mut State, collection_id: &str, item_id: &str) {
    remove_items_from_collection(s, collection_id, &[item_id.to_string()]);
}

fn remove_items_from_collection(s: &mut State, collection_id: &str, ids: &[String]) {
    if ids.is_empty() { return; }
    let Some(session) = s.session.clone() else { return };
    let cid_owned = collection_id.to_string();
    let prev_page = s.list_page(Kind::Collection, collection_id).cloned();
    let prev_list = s.lists.collections.clone();
    let id_set: HashSet<&str> = ids.iter().map(|x| x.as_str()).collect();
    if let Some(p) = s.list_page_mut(Kind::Collection, collection_id) {
        if let PageData::Collection(Load::Ready(items)) = &mut p.data { items.retain(|i| !id_set.contains(i.id.as_str())); }
    }
    patch_summary(s, Kind::Collection, collection_id, |m| {
        let before = m.item_ids.len();
        m.item_ids.retain(|id| !id_set.contains(id.as_str()));
        let removed = before - m.item_ids.len();
        m.child_count = m.child_count.saturating_sub(removed);
    });
    let (cid, work_ids) = (cid_owned.clone(), ids.to_vec());
    s.run(move || api::remove_from_collection(&session, &cid, &work_ids), move |s, r| match r {
        Ok(()) => {
            crate::toast::action(s, "Removed from collection");
            reload_open_page(s, Kind::Collection, &cid_owned, true);
            reload_kind(s, Kind::Collection, true);
        }
        Err(e) => {
            restore_list_page(s, Kind::Collection, &cid_owned, &prev_page);
            if prev_list.is_some() { s.lists.collections = prev_list; }
            crate::toast::action_failed(s, format!("Couldn't remove from collection: {e}"));
        }
    });
}

fn add_items_to(s: &mut State, kind: Kind, target_id: &str, target_name: &str, items: &[Item]) {
    if items.is_empty() { return; }
    let Some(session) = s.session.clone() else { return };
    let ids: Vec<String> = items.iter().map(|i| i.id.clone()).collect();
    let prev_page = s.list_page(kind, target_id).cloned();
    let prev_list = summary_list_read(s, kind).cloned();
    let n = items.len();
    // Optimistic browse count and membership.
    patch_summary(s, kind, target_id, |m| {
        m.child_count += n;
        m.item_ids.extend(ids.iter().cloned());
    });
    // Optimistic open page update.
    if let Some(p) = s.list_page_mut(kind, target_id) {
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
    let label = format!("{n} {}", if n == 1 { "title" } else { "titles" });
    let (work_kind, work_ids, work_tid) = (kind, ids, tid.clone());
    s.run(move || match work_kind {
        Kind::Collection => api::add_to_collection(&session, &work_tid, &work_ids),
        Kind::Playlist => api::add_to_playlist(&session, &work_tid, &work_ids),
    }, move |s, r| match r {
        Ok(()) => {
            crate::toast::action(s, format!("Added {label} to “{tname}”"));
            reload_open_page(s, kind, &tid, true);
            reload_kind(s, kind, true);
        }
        Err(e) => {
            restore_list_page(s, kind, &tid, &prev_page);
            if prev_list.is_some() { *summary_list(s, kind) = prev_list; }
            crate::toast::action_failed(s, format!("Couldn't add to {}: {e}", kind.lower()));
        }
    });
}

fn remove_playlist_entry(s: &mut State, playlist_id: &str, entry_id: &str) {
    if entry_id.starts_with("pending-") { return; }
    let Some(session) = s.session.clone() else { return };
    let pid_owned = playlist_id.to_string();
    let prev_page = s.list_page(Kind::Playlist, playlist_id).cloned();
    let prev_list = s.lists.playlists.clone();
    let mut removed_name = String::new();
    if let Some(p) = s.list_page_mut(Kind::Playlist, playlist_id) {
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
            crate::toast::action(s, msg);
            reload_open_page(s, Kind::Playlist, &pid_owned, true);
            reload_kind(s, Kind::Playlist, true);
        }
        Err(e) => {
            restore_list_page(s, Kind::Playlist, &pid_owned, &prev_page);
            if prev_list.is_some() { s.lists.playlists = prev_list; }
            crate::toast::action_failed(s, format!("Couldn't remove from playlist: {e}"));
        }
    });
}

fn move_playlist_entry(s: &mut State, playlist_id: &str, from: usize, to: usize) {
    if from == to { return; }
    let Some(session) = s.session.clone() else { return };
    let pid_owned = playlist_id.to_string();
    let prev_page = s.list_page(Kind::Playlist, playlist_id).cloned();
    let mut moved: Option<(String, usize)> = None;
    if let Some(p) = s.list_page_mut(Kind::Playlist, playlist_id) {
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
            restore_list_page(s, Kind::Playlist, &pid_owned, &prev_page);
            crate::toast::action_failed(s, format!("Couldn't reorder playlist: {e}"));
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
                format!(" and added {} {}", ids.len(), if ids.len() == 1 { "title" } else { "titles" })
            };
            crate::toast::action(s, format!("Created {} “{name}”{added}", kind.lower()));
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
                crate::toast::action_failed(s, format!("Couldn't create {}: {e}", kind.lower()));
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
    if let Some(p) = s.list_page_mut(kind, &id) {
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
            crate::toast::action(s, format!("Renamed to “{name}”"));
            reload_kind(s, kind, true);
            reload_open_page(s, kind, &id, true);
        }
        Err(e) => {
            patch_summary(s, kind, &id, |m| m.name = old.clone());
            if let Some(p) = s.list_page_mut(kind, &id) {
                p.name = old.clone();
                if let Load::Ready(i) = &mut p.info { i.title = old.clone(); }
            }
            crate::toast::action_failed(s, format!("Couldn't rename {}: {e}", kind.lower()));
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
    let had_page = s.list_page(d.kind, &d.id).is_some();
    let taken = if had_page { s.take_list_page(d.kind, &d.id) } else { None };
    if let Some(Load::Ready(list)) = summary_list(s, d.kind) { list.retain(|m| m.id != d.id); }
    let (kind, id, name) = (d.kind, d.id.clone(), d.name.clone());
    s.run(move || match kind {
        Kind::Collection => api::delete_collection(&session, &id),
        Kind::Playlist => api::delete_playlist(&session, &id),
    }, move |s, r| match r {
        Ok(()) => {
            crate::toast::action(s, format!("Deleted {} “{name}”", kind.lower()));
            reload_kind(s, kind, true);
        }
        Err(e) => {
            if prev_list.is_some() { *summary_list(s, kind) = prev_list; }
            if let Some((at, page)) = taken {
                let at = at.min(s.overlays.len());
                s.overlays.insert(at, crate::Overlay::List(Box::new(page)));
            }
            reload_kind(s, kind, true);
            crate::toast::action_failed(s, format!("Couldn't delete {}: {e}", kind.lower()));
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
        // Mosaic row thumbs use the 13pt cover bucket already preloaded with the list.
        let list = match kind {
            Kind::Collection => s.lists.collections.clone(),
            Kind::Playlist => s.lists.playlists.clone(),
        };
        if let Some(Load::Ready(list)) = list { want_covers(s, &list); }
    }
    s.lists.picker = Some(Picker { kind, items, query: TextEdit::new("") });
}

fn picker_query_mut(s: &mut State) -> &mut TextEdit {
    &mut s.lists.picker.as_mut().expect("picker open").query
}

pub fn open_item_picker(s: &mut State, kind: Kind, id: &str, name: &str) {
    let mut existing: HashSet<String> = HashSet::new();
    if let Some(p) = s.list_page(kind, id) {
        match (&p.data, kind) {
            (PageData::Collection(Load::Ready(items)), Kind::Collection) => existing.extend(items.iter().map(|i| i.id.clone())),
            (PageData::Playlist(Load::Ready(entries)), Kind::Playlist) => existing.extend(entries.iter().map(|e| e.item.id.clone())),
            _ => {}
        }
    }
    if existing.is_empty() {
        let summary = match kind {
            Kind::Collection => s.lists.collections.as_ref().and_then(|l| match l { Load::Ready(v) => v.iter().find(|m| m.id == id), _ => None }),
            Kind::Playlist => s.lists.playlists.as_ref().and_then(|l| match l { Load::Ready(v) => v.iter().find(|m| m.id == id), _ => None }),
        };
        if let Some(m) = summary { existing.extend(m.item_ids.iter().cloned()); }
    }
    if s.sync {
        let urls: Vec<String> = s.index.iter().take(80).filter_map(|i| s.poster_url_w(i.image.as_ref(), 32.0)).collect();
        s.want_urls(urls, false);
    }
    s.lists.item_picker = Some(ItemPicker { kind, id: id.to_string(), name: name.to_string(), query: TextEdit::new(""), selected: HashSet::new(), existing });
}

fn item_picker_query_mut(s: &mut State) -> &mut TextEdit {
    &mut s.lists.item_picker.as_mut().expect("item picker open").query
}

fn submit_item_picker(s: &mut State) {
    let Some(p) = s.lists.item_picker.take() else { return };
    if p.selected.is_empty() { return; }
    let items: Vec<Item> = s.index.iter()
        .filter(|i| p.selected.contains(&i.id) && (p.kind != Kind::Collection || !p.existing.contains(&i.id)))
        .cloned().collect();
    if items.is_empty() { return; }
    add_items_to(s, p.kind, &p.id, &p.name, &items);
}

/// Clicking a playlist row adds the subject titles and leaves the picker open, so a second
/// click can add a duplicate and the row flips to "Already in playlist" in place.
fn add_picker_row(s: &mut State, kind: Kind, id: String, name: String) {
    let Some(items) = s.lists.picker.as_ref().map(|p| p.items.clone()) else { return };
    if items.is_empty() { return; }
    add_items_to(s, kind, &id, &name, &items);
}

fn create_from_picker(s: &mut State, kind: Kind) {
    let Some(p) = s.lists.picker.take() else { return };
    open_create_for_subject(s, kind, p.items);
}

/// Clicking a collection row in the picker: adds missing subject items or removes all present
/// ones, keeping the picker open so the check/Added state flips in place.
fn toggle_collection_picker(s: &mut State, collection_id: &str, collection_name: &str) {
    let Some(subject) = s.lists.picker.as_ref().map(|p| p.items.clone()) else { return };
    if subject.is_empty() { return; }
    let existing: HashSet<String> = s.lists.collections.as_ref()
        .and_then(|l| match l { Load::Ready(v) => v.iter().find(|m| m.id == collection_id).map(|m| m.item_ids.clone()), _ => None })
        .map(|ids| ids.into_iter().collect()).unwrap_or_default();
    let present: Vec<&Item> = subject.iter().filter(|it| existing.contains(&it.id)).collect();
    if present.len() == subject.len() {
        let ids: Vec<String> = subject.iter().map(|it| it.id.clone()).collect();
        remove_items_from_collection(s, collection_id, &ids);
    } else {
        let missing: Vec<Item> = subject.iter().filter(|it| !existing.contains(&it.id)).cloned().collect();
        add_items_to(s, Kind::Collection, collection_id, collection_name, &missing);
    }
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

pub fn open_sort_menu(s: &mut State, kind: Kind, current: SortKey, tx: &mut Tx) {
    let rows = [SortKey::TitleAsc, SortKey::TitleDesc, SortKey::CountDesc, SortKey::CountAsc].into_iter()
        .map(|k| popover::Item::new(k.id(), k.label()).checked(k == current)).collect();
    let menu = popover::Menu::new("Sort", 176.0,
        popover::Anchor::Element { key: "lists/sort".into(), side: Side::Bottom, align: Align::End }, rows);
    crate::menu::open(s, menu, crate::menu::Action::ListSort { kind }, tx);
}

/// Headless helper: opens a card menu for a collection/playlist at a fixed point.
pub fn open_card_menu_headless(s: &mut State, kind: Kind, id: &str, name: &str) {
    let menu = list_menu(name, popover::Anchor::Point(rune::Vec2::new(360.0, 220.0)), true, false);
    s.menu = Some(crate::menu::Open { menu, action: crate::menu::Action::ListCard { kind, id: id.to_string(), name: name.to_string() }, target_card: None });
}
// ── Cover mosaics, cards and list pages ────────────────────────────────────────────────

fn plural_lower(kind: Kind) -> &'static str {
    match kind { Kind::Collection => "collections", Kind::Playlist => "playlists" }
}

fn card_sub(_kind: Kind, n: usize) -> String {
    format!("{n} {}", if n == 1 { "title" } else { "titles" })
}

fn browse_state<'a>(s: &'a State, kind: Kind) -> Option<&'a Load<Vec<MediaSummary>>> {
    match kind { Kind::Collection => s.lists.collections.as_ref(), Kind::Playlist => s.lists.playlists.as_ref() }
}

fn count_label(kind: Kind, n: usize) -> String {
    let noun = match kind {
        Kind::Collection => if n == 1 { "collection" } else { "collections" },
        Kind::Playlist => if n == 1 { "playlist" } else { "playlists" },
    };
    format!("{n} {noun}")
}

pub fn collection_subtitle(m: &MediaSummary) -> String {
    if m.child_count == 0 { return "Empty".into(); }
    card_sub(Kind::Collection, m.child_count)
}

pub fn playlist_subtitle(m: &MediaSummary) -> String {
    if m.child_count == 0 { return "Empty".into(); }
    let base = format!("{} {}", m.child_count, if m.child_count == 1 { "title" } else { "titles" });
    if m.runtime_secs > 0.0 { format!("{base} · {}", fmt_total(m.runtime_secs)) } else { base }
}

pub fn palette_info(kind: Kind, m: &MediaSummary) -> String {
    match kind {
        Kind::Collection => format!("{} · Collection", collection_subtitle(m)),
        Kind::Playlist => format!("{} · Playlist", card_sub(Kind::Playlist, m.child_count)),
    }
}

fn play_badge(ui: &Ui, d: f32) -> El {
    el().size(d, d).radius(d / 2.0).fill(Color::srgb(0x000000).alpha(0.72)).center()
        .child(icon(&icons::PLAY, d * 0.38).color(ui.t.text))
}

fn cover_cell(s: &State, ui: &Ui, key: String, cover: &api::Cover, w: f32, h: f32, fallback: &str) -> El {
    let url = s.poster_url_w(cover.image.as_ref(), w);
    view::picture(s, ui, key, url, cover.hash.as_ref(), fallback).size(w, h)
}

/// A collection/playlist cover mosaic: one poster for one cover, two side-by-side halves for
/// two, a 1+2 bento for three, and the 2×2 grid for four or more. Passing `playlist = true`
/// adds the small play badge in the lower-left corner; only card-sized covers ask for it.
pub fn mosaic(s: &State, ui: &Ui, key: String, covers: &[api::Cover], w: f32, h: f32, r: f32, playlist: bool, fallback_name: &str) -> El {
    let gap = 2.0;
    let mut root = el().key(key).size(w, h).radius(r).clip_rounded(r).fill(ui.t.bg);
    let n = covers.len();
    if n == 0 {
        let glyph = if playlist { &icons::LIST } else { &icons::COLLECTION };
        root = root.center().child(icon(glyph, (w.min(h) * 0.34).clamp(16.0, 40.0)).color(ui.t.text_secondary));
    } else if n == 1 {
        root = root.child(cover_cell(s, ui, "cell/0".into(), &covers[0], w, h, fallback_name));
    } else if n == 2 {
        let cw = (w - gap) / 2.0;
        root = root.child(row().gap(gap)
            .child(cover_cell(s, ui, "cell/0".into(), &covers[0], cw, h, fallback_name))
            .child(cover_cell(s, ui, "cell/1".into(), &covers[1], cw, h, fallback_name)));
    } else if n == 3 {
        let cw = (w - gap) / 2.0;
        let ch = (h - gap) / 2.0;
        root = root.child(row().gap(gap)
            .child(cover_cell(s, ui, "cell/0".into(), &covers[0], cw, h, fallback_name))
            .child(col().gap(gap)
                .child(cover_cell(s, ui, "cell/1".into(), &covers[1], cw, ch, fallback_name))
                .child(cover_cell(s, ui, "cell/2".into(), &covers[2], cw, ch, fallback_name))));
    } else {
        let cw = (w - gap) / 2.0;
        let ch = (h - gap) / 2.0;
        root = root.child(col().gap(gap)
            .child(row().gap(gap)
                .child(cover_cell(s, ui, "cell/0".into(), &covers[0], cw, ch, fallback_name))
                .child(cover_cell(s, ui, "cell/1".into(), &covers[1], cw, ch, fallback_name)))
            .child(row().gap(gap)
                .child(cover_cell(s, ui, "cell/2".into(), &covers[2], cw, ch, fallback_name))
                .child(cover_cell(s, ui, "cell/3".into(), &covers[3], cw, ch, fallback_name))));
    }
    if playlist {
        root = root.child(el().absolute(8.0, (h - 8.0 - 26.0).max(0.0)).inert().a11y_hidden().child(play_badge(ui, 26.0)));
    }
    root
}

/// One collection/playlist card: mosaic art (2:3 for collections, square for playlists), title
/// and a count/runtime subtitle. Used on Home shelves, "See all" grids and search pickers.
pub fn list_card(s: &State, ui: &Ui, kind: Kind, m: &MediaSummary, w: f32, key_prefix: &str) -> El {
    let t = &ui.t;
    let h = if kind == Kind::Collection { w * 1.5 } else { w };
    let art = mosaic(s, ui, format!("{key_prefix}/art/{}", m.id), &m.covers, w, h, 8.0, kind == Kind::Playlist, &m.name);
    let sub = match kind { Kind::Collection => collection_subtitle(m), Kind::Playlist => playlist_subtitle(m) };
    let (id, name) = (m.id.clone(), m.name.clone());
    let (id_sec, name_sec) = (id.clone(), name.clone());
    let focus = el().absolute(0.0, 0.0).size(w, h).radius(8.0)
        .focus_ring(view::FOCUS_RING_W, -view::FOCUS_RING_W, ui.focus).inert().a11y_hidden();
    col().key(format!("{key_prefix}/{}/{}", kind.lower(), m.id)).role("button").label(name.clone()).focusable(true)
        .w(w).gap(6.0).cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| match kind {
            Kind::Collection => open_collection(s, &id, &name, Some(tx)),
            Kind::Playlist => open_playlist(s, &id, &name, Some(tx)),
        })
        .on_secondary_press(move |s: &mut State, press: rune::PointerPress, tx: &mut Tx| open_card_menu(s, kind, &id_sec, &name_sec, press, tx))
        .child(art)
        .child(text(m.name.as_str()).font(view::BODY).color(t.text).truncate())
        .child(text(sub).font(view::SMALL).color(t.text_secondary).truncate())
        .child(focus)
}

/// The Home shelf heading for "Your Playlists" / "Collections": title on the left, a quiet
/// "See all ›" link on the right.
pub fn home_row_head(ui: &Ui, title: &str, kind: Kind) -> El {
    let t = &ui.t;
    let link = row().key(format!("home/see-all/{}", kind.lower())).role("link").label(format!("See all {}", plural_lower(kind)))
        .focusable(true).gap(3.0).items_center().cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| open_browse(s, kind, Some(tx)))
        .child(text("See all").font(view::SMALL).color(t.text_secondary))
        .child(icon(&rune_kit_core::glyphs::CHEVRON_RIGHT, 12.0).color(t.text_secondary));
    row().key(format!("rowhead/{title}")).w_full().px(PAD).gap(8.0).items_center()
        .child(text(title).font(view::H2).color(t.text).grow(1.0))
        .child(link)
}

// ── "See all" grid pages ───────────────────────────────────────────────────────────────

fn sorted_summaries(s: &State, kind: Kind, sort: SortKey) -> Vec<MediaSummary> {
    let mut list = match browse_state(s, kind) {
        Some(Load::Ready(v)) => v.clone(),
        _ => Vec::new(),
    };
    match sort {
        SortKey::TitleAsc => list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id))),
        SortKey::TitleDesc => list.sort_by(|a, b| b.name.to_lowercase().cmp(&a.name.to_lowercase()).then_with(|| a.id.cmp(&b.id))),
        SortKey::CountDesc => list.sort_by(|a, b| b.child_count.cmp(&a.child_count).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))),
        SortKey::CountAsc => list.sort_by(|a, b| a.child_count.cmp(&b.child_count).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))),
    }
    list
}

pub fn browse_page(s: &State, ui: &Ui, b: BrowsePage) -> El {
    let t = &ui.t;
    let kind = b.kind;
    let root = el().key(format!("list-browse/{}", kind.lower())).role("region").label(kind.plural())
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(t.card)
        .focusable(true).tab_index(-1).no_focus_ring()
        .transition(Transition::none())
        .on_escape(|s: &mut State, _: &mut Tx| crate::close_detail(s));
    let state = browse_state(s, kind);
    let count = match state {
        Some(Load::Ready(list)) => count_label(kind, list.len()),
        _ => "\u{00a0}".to_string(),
    };
    let title = kind.plural();
    let new_label = format!("New {}", kind.lower());
    let new_key = format!("lists/new/{}", kind.lower());
    let sort_key = "lists/sort";
    let sort_label = format!("Sort: {}", b.sort.label());
    let header = row().key("list-browse/header").w_full().items_center().gap(12.0)
        .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
            .child(text(title).font(view::PAGE_TITLE).color(t.text))
            .child(view::swap(format!("lists/count/{}/{}", kind.lower(), count), text(count.as_str()).font(view::SMALL).color(t.text_secondary))))
        .child(el().key(sort_key).role("button").label(sort_label.as_str()).help("Sort").focusable(true)
            .h(38.0).px(12.0).center().radius(8.0).fill(t.control_off).hover_fill(t.control_track).cursor(rune::Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| open_sort_menu(s, kind, b.sort, tx))
            .child(row().gap(7.0).items_center()
                .child(icon(&icons::SLIDERS, 14.0).color(t.text).a11y_hidden())
                .child(text(sort_label.as_str()).font(view::BUTTON).color(t.text))))
        .child(view::button_icon(ui, &new_key, Some(&icons::PLUS), &new_label, true)
            .on_press(move |s: &mut State| open_create(s, kind)));
    let body = match state {
        None | Some(Load::Loading) => browse_skeleton(ui, kind),
        Some(Load::Failed(e)) => view::failed(s, ui, &e, retry_browse)
            .key(format!("lists/failed/{}", kind.lower())).transition(Transition::none()),
        Some(Load::Ready(list)) if list.is_empty() => browse_empty(ui, kind, &new_label),
        Some(Load::Ready(_)) => {
            let entries = sorted_summaries(s, kind, b.sort);
            browse_grid(s, ui, kind, &entries)
        }
    };
    let body = col().key(format!("list-browse/body/{}", kind.lower())).w_full().gap(18.0).padding(PAD)
        .child(header).child(body);
    let scroll = el().key("list-browse/scroll").w_full().h_full().scroll(ScrollSpec::default()).scroll_margin(4.0)
        .on_scroll_offset(|pos| crate::images::note_scroll_y(pos.offset[1]))
        .child(body.pb(16.0));
    root.child(scroll)
}

fn browse_skeleton(ui: &Ui, kind: Kind) -> El {
    let t = &ui.t;
    let card_w = grid_card_w(ui.w);
    let h = if kind == Kind::Collection { card_w * 1.5 } else { card_w };
    let cols = ((ui.w - 2.0 * (PAD + INSET) + GAP) / (POSTER_W + GAP)).floor().max(2.0) as usize;
    let count = (cols * 2).max(8);
    let mut cards = row().key(format!("lists/skeleton-cards/{}", kind.lower())).w_full().gap(GAP).flex_wrap();
    for i in 0..count {
        cards = cards.child(col().key(format!("lists/skeleton/{}/{i}", kind.lower())).w(card_w).gap(6.0)
            .child(el().size(card_w, h).radius(8.0).fill(t.control_track))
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
    let card_w = grid_card_w(ui.w);
    let motion = crate::filters::grid_move_motion(ui);
    let presence = crate::filters::poster_motion(ui);
    let mut grid = row().key(format!("lists/grid/{}", kind.lower())).w_full().gap(GAP).flex_wrap()
        .child_exit(presence);
    for m in list {
        grid = grid.child(list_card(s, ui, kind, m, card_w, "lists/browse-card")
            .motion(motion).transition(presence));
    }
    grid
}


// ── Collection and Playlist detail pages ──────────────────────────────────────────────

pub fn toggle_overview(s: &mut State) {
    if let Some(p) = s.top_list_page_mut() { p.overview_open = !p.overview_open; }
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
    let Some(p) = s.top_list_page() else { return Vec::new() };
    let want = |i: &&Item| is_playable_kind(&i.kind) || i.kind == "Series";
    match &p.data {
        PageData::Collection(Load::Ready(items)) => items.iter().filter(want).cloned().collect(),
        PageData::Playlist(Load::Ready(entries)) => entries.iter().map(|e| &e.item).filter(want).cloned().collect(),
        _ => Vec::new(),
    }
}

/// Turns a movie/episode playlist entry into a play entry for the shared player queue.
fn play_entry_from_item(it: &Item) -> Option<crate::playback::PlayEntry> {
    if !is_playable_kind(&it.kind) { return None; }
    let (season, number, title, parent, subtitle) = if it.kind == "Episode" {
        let (se, t) = it.sub.split_once(" · ").map(|(a, b)| (a, b.to_string())).unwrap_or(("", it.sub.clone()));
        let mut season = None;
        let mut number = None;
        if let Some(rest) = se.strip_prefix('S') && let Some((a, b)) = rest.split_once(":E") {
            season = a.parse().ok();
            number = b.parse().ok();
        }
        let title = if t.is_empty() { it.title.clone() } else { t };
        let sub = if se.is_empty() { title.clone() } else { format!("{se} · {title}") };
        (season, number, title, if it.title.is_empty() { None } else { Some(it.title.clone()) }, Some(sub))
    } else {
        (None, None, it.title.clone(), Some(it.title.clone()), Some(it.sub.clone()))
    };
    let resume = if it.played { 0.0 } else { it.position };
    Some(crate::playback::PlayEntry {
        id: it.id.clone(),
        title: it.title.clone(),
        subtitle: it.sub.clone(),
        resume,
        queue: crate::player_api::QueueEp {
            id: it.id.clone(), season, number, title,
            still: it.image.clone(), played: it.played, progress: it.progress,
            resume, runtime: it.runtime_secs,
            parent, subtitle,
        },
    })
}

fn pick_next_episode(eps: &[crate::player_api::QueueEp]) -> Option<crate::player_api::QueueEp> {
    eps.iter().find(|e| !e.played && e.resume > 0.0)
        .or_else(|| eps.iter().find(|e| !e.played))
        .or_else(|| eps.first())
        .cloned()
}

fn play_page(s: &mut State, shuffle: bool) {
    let items = page_playable(s);
    if items.is_empty() { return; }
    let Some(session) = s.session.clone() else { return };
    s.run(move || {
        let mut entries: Vec<crate::playback::PlayEntry> = Vec::new();
        for it in &items {
            if it.kind == "Series" {
                if let Ok(eps) = crate::player_api::series_episodes(&session, &it.id) {
                    if let Some(mut ep) = pick_next_episode(&eps) {
                        let se = match (ep.season, ep.number) {
                            (Some(a), Some(b)) => format!("S{a}:E{b} · "),
                            (None, Some(b)) => format!("E{b} · "),
                            _ => String::new(),
                        };
                        let subtitle = format!("{se}{}", ep.title);
                        ep.parent = Some(it.title.clone());
                        ep.subtitle = Some(subtitle.clone());
                        entries.push(crate::playback::PlayEntry {
                            id: ep.id.clone(),
                            title: it.title.clone(),
                            subtitle,
                            resume: if ep.played { 0.0 } else { ep.resume },
                            queue: ep,
                        });
                    }
                }
            } else if let Some(entry) = play_entry_from_item(it) {
                entries.push(entry);
            }
        }
        Ok(entries)
    }, move |s, r| match r {
        Ok(entries) if !entries.is_empty() => crate::playback::play_many(s, entries, shuffle),
        Ok(_) => crate::toast::action(s, "Nothing to play here yet."),
        Err(e) => crate::toast::action_failed(s, format!("Couldn't start playback: {e}")),
    });
}

/// The Collections/Playlists item actions offered in card, detail and multi-selection menus.
pub fn provider_rows(_s: &State, targets: &[Target]) -> Vec<popover::Item> {
    let any = targets.iter().any(|t| !t.picker_items().is_empty());
    if !any { return Vec::new(); }
    vec![
        popover::Item::new("add-collection", "Add to collection…").glyph(&icons::COLLECTION).group(0),
        popover::Item::new("add-playlist", "Add to playlist…").glyph(&icons::LIST).group(0),
    ]
}

pub fn provider_pick(s: &mut State, targets: &[Target], id: &str, tx: &mut Tx) -> bool {
    let kind = match id { "add-collection" => Kind::Collection, "add-playlist" => Kind::Playlist, _ => return false };
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    for t in targets {
        for it in t.picker_items() {
            if seen.insert(it.id.clone()) { items.push(it); }
        }
    }
    if items.is_empty() { return false; }
    tx.animated();
    open_add_picker(s, kind, items);
    true
}

fn play_entry(s: &mut State, item: &Item) {
    if item.kind == "Audio" {
        crate::toast::action(s, "Audio playback isn't available in Splice yet.");
        return;
    }
    if is_playable_kind(&item.kind) {
        // A double-click starts with the first click's press, then lands the double-press on the
        // same row: don't restart what is already playing.
        if s.playing.as_ref().is_some_and(|p| p.item_id == item.id) { return; }
        crate::playback::play(s, item.id.clone(), item.title.clone(), item.sub.clone(), if item.played { 0.0 } else { item.position });
    } else {
        crate::open_item(s, item, None);
    }
}

pub fn page(s: &State, ui: &Ui, p: &ListPage) -> El {
    let root = el().key(format!("list-page/{}", p.id)).role("region").label(p.name.clone())
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(ui.t.card)
        .focusable(true).tab_index(-1).no_focus_ring()
        .transition(Transition::none())
        .on_escape(|s: &mut State, _: &mut Tx| crate::close_detail(s));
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

/// The collection membership card(s) on a movie/show detail page: at most two collections that
/// contain this item, each with its mini mosaic, name, "2 titles · A, B" subtitle and a quiet
/// chevron at the right edge. The whole card opens the collection.
pub fn detail_collections(s: &State, ui: &Ui, info: &Info) -> El {
    let Load::Ready(list) = (match &s.lists.collections { Some(l) => l.clone(), None => return el() }) else { return el() };
    let t = &ui.t;
    let found: Vec<&MediaSummary> = list.iter().filter(|m| m.item_ids.iter().any(|id| id == &info.id)).take(2).collect();
    if found.is_empty() { return el(); }
    let mut cards = col().key("detail/collections/list").w_full().gap(10.0);
    for m in found {
        let mini = mosaic(s, ui, format!("detail/collection/{}/cover", m.id), &m.covers, 44.0, 66.0, 6.0, false, &m.name);
        let names = m.names.join(", ");
        let sub = if names.is_empty() { collection_subtitle(m) } else { format!("{} · {names}", collection_subtitle(m)) };
        let (id, name) = (m.id.clone(), m.name.clone());
        let (id_sec, name_sec) = (id.clone(), name.clone());
        let card = row().key(format!("detail/collection/{}", m.id)).role("button").label(format!("View collection {}", m.name)).focusable(true)
            .w_full().max_w(720.0).padding(14.0).gap(14.0).items_center().radius(12.0)
            .fill(t.control_track).border(1.0, t.card_border).cursor(rune::Cursor::Pointer)
            .hover_brightness(1.06)
            .on_press(move |s: &mut State, tx: &mut Tx| open_collection(s, &id, &name, Some(tx)))
            .on_secondary_press(move |s: &mut State, press: rune::PointerPress, tx: &mut Tx| open_card_menu(s, Kind::Collection, &id_sec, &name_sec, press, tx))
            .child(mini)
            .child(col().gap(3.0).grow(1.0).shrink().min_w(0.0)
                .child(text(m.name.as_str()).font(view::STRONG).color(t.text).truncate())
                .child(text(sub).font(view::SMALL).color(t.text_secondary).truncate()))
            .child(icon(&rune_kit_core::glyphs::CHEVRON_RIGHT, 14.0).color(t.text_secondary).a11y_hidden());
        cards = cards.child(card);
    }
    col().key("detail/collections").w_full().px(DETAIL_PX).pt(28.0).child(cards)
}

/// The first four covers of a collection or playlist page, for its adaptive header mosaic.
fn page_covers(p: &ListPage, info: &Info) -> Vec<api::Cover> {
    let mut covers: Vec<api::Cover> = match &p.data {
        PageData::Collection(Load::Ready(items)) => items.iter().take(4)
            .map(|i| api::Cover { image: i.image.clone(), hash: i.image_hash.clone() }).collect(),
        PageData::Playlist(Load::Ready(entries)) => entries.iter().take(4)
            .map(|e| api::Cover { image: e.item.image.clone(), hash: e.item.image_hash.clone() }).collect(),
        _ => Vec::new(),
    };
    if covers.is_empty() && info.poster.is_some() {
        covers.push(api::Cover { image: info.poster.clone(), hash: info.poster_hash.clone() });
    }
    covers
}

/// The detail hero (backdrop, poster, title, meta), shared by collections and playlists and by
/// the loading state so the page never shifts when the data lands.
fn detail_header(s: &State, ui: &Ui, p: &ListPage, info: &Info) -> El {
    let t = &ui.t;
    let hero_h = (ui.w * 9.0 / 16.0).clamp(320.0, 520.0);
    let hero_w = (ui.w - 2.0 * INSET).max(0.0);
    let (backdrop, backdrop_hash) = match (&p.data, p.kind) {
        (PageData::Playlist(Load::Ready(entries)), Kind::Playlist) => {
            let first_video = entries.iter().find(|e| e.item.kind != "Audio").map(|e| &e.item);
            let first = entries.first().map(|e| &e.item);
            let backdrop = info.backdrop.clone().or_else(|| first_video.and_then(|i| i.backdrop.clone()))
                .or_else(|| first.and_then(|i| i.backdrop.clone()));
            let backdrop_hash = info.backdrop_hash.clone().or_else(|| first_video.and_then(|i| i.backdrop_hash.clone()));
            (backdrop, backdrop_hash)
        }
        _ => (info.backdrop.clone(), info.backdrop_hash.clone()),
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
    let title = view::swap(format!("list/title/{}", info.title), text(info.title.as_str()).font(view::HERO).color(t.text).wrap().max_lines(2).max_w(720.0));
    let title_box = col().key("list/title-box").w_full().h(TITLE_BOX_H).justify_end().child(title);
    let mut meta_parts: Vec<String> = Vec::new();
    let mut total = 0.0;
    match &p.data {
        PageData::Collection(Load::Ready(items)) => {
            meta_parts.push(card_sub(Kind::Collection, items.len()));
            total += items.iter().map(|i| i.runtime_secs).sum::<f64>();
        }
        PageData::Playlist(Load::Ready(entries)) => {
            meta_parts.push(card_sub(Kind::Playlist, entries.len()));
            total += entries.iter().map(|e| e.item.runtime_secs).sum::<f64>();
        }
        _ => {}
    }
    if total > 0.0 { meta_parts.push(fmt_total(total)); }
    if let Some(runtime) = &info.runtime && meta_parts.is_empty() { meta_parts.push(runtime.clone()); }
    let meta = meta_parts.join("  ·  ");
    let meta_line = el().key("list/meta").w_full().h(20.0).items_center()
        .child(view::swap(format!("list/meta/{meta}"), text(meta.as_str()).font(view::BODY).color(t.text_secondary).truncate()));
    let poster_w = 140.0;
    let poster_h = if p.kind == Kind::Collection { 210.0 } else { 140.0 };
    let covers = page_covers(p, info);
    let poster_el = if covers.is_empty() {
        let glyph = if p.kind == Kind::Playlist { &icons::MUSIC } else { &icons::COLLECTION };
        let size = if p.kind == Kind::Playlist { 48.0 } else { 32.0 };
        el().key("list/poster").size(poster_w, poster_h).radius(8.0).fill(t.control_track).center()
            .child(icon(glyph, size).color(t.text_secondary))
    } else {
        mosaic(s, ui, "list/poster".into(), &covers, poster_w, poster_h, 8.0, false, &info.title)
    };
    let block = col().gap(10.0).shrink().grow(1.0).min_w(0.0).child(title_box).child(meta_line);
    let over = row().key("list/hero/over").pin(Some(DETAIL_PX), None, Some(DETAIL_PX), Some(24.0))
        .gap(24.0).items_end().child(poster_el).child(block);
    col().w_full().gap(18.0).child(stage.child(scrim).child(over))
}

fn action_button(ui: &Ui, key: &str, glyph: &'static rune::Icon, label: &str, primary: bool, enabled: bool, help: Option<&str>) -> El {
    let t = &ui.t;
    let ink = if !enabled {
        if primary { t.bg.alpha(0.75) } else { t.text_secondary }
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
    let add = action_button(ui, "list/add-items", &icons::PLUS, "Add titles", false, true, None)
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
    if !open { txt = txt.max_lines(4); }
    // Natural height (the overview arrives with the page, so there is no loading shift), matching
    // the movie/show detail page's paragraph and leaving no dead space before the next section.
    let mut c = col().key("list/overview").w_full().max_w(820.0 + 64.0).px(DETAIL_PX).gap(6.0)
        .child(view::swap(format!("list/overview/{}", info.overview.len()), txt));
    if info.overview.len() > 380 {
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
    let mut header = detail_header(s, ui, p, info).child(detail_actions(s, ui, p, info));
    if !info.overview.trim().is_empty() { header = header.child(overview_block(s, ui, p, info)); }
    let grid = if items.is_empty() {
        col().key("collection/empty").w_full().py(36.0).gap(10.0).items_center()
            .child(text("No titles yet").font(view::H2).color(t.text))
            .child(text("Add films and shows from your library to build this collection.").font(view::SMALL).color(t.text_secondary))
            .child(view::button_icon(ui, "collection/empty-add", Some(&icons::PLUS), "Add titles", true).mt(4.0)
                .on_press(move |s: &mut State| open_item_picker(s, Kind::Collection, &pid, &pname)))
    } else {
        let avail = ui.w - 2.0 * (DETAIL_PX + INSET);
        let cols = ((avail + GAP) / (POSTER_W + GAP)).floor().max(2.0);
        let card_w = ((avail - (cols - 1.0) * GAP) / cols).floor();
        let page_scope = format!("collection/{}", p.id);
        let sel_scope = format!("grid/list-{}", p.id);
        let mut cards = row().key("collection/items-grid").w_full().gap(GAP).flex_wrap();
        for it in items {
            cards = cards.child(view::poster(s, ui, &page_scope, it, card_w, Some(&page_scope), &sel_scope));
        }
        col().key("collection/items").w_full().gap(14.0)
            .child(text("Titles").font(view::H2).color(t.text))
            .child(cards)
    };
    col().key(format!("collection/body/{}", p.id)).w_full()
        .child(header)
        .child(grid.px(DETAIL_PX).pt(28.0))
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
    let mut header = header;
    if let Some(note) = note { header = header.child(note); }
    if !info.overview.trim().is_empty() { header = header.child(overview_block(s, ui, p, info)); }
    let list = if entries.is_empty() {
        let (pid, pname) = (p.id.clone(), info.title.clone());
        col().key("playlist/empty").w_full().py(36.0).gap(10.0).items_center()
            .child(text("This playlist is empty").font(view::H2).color(t.text))
            .child(text("Add films, episodes and songs from your library.").font(view::SMALL).color(t.text_secondary))
            .child(view::button_icon(ui, "playlist/empty-add", Some(&icons::PLUS), "Add titles", true).mt(4.0)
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
            let row_hovered = s.lists.hovered_row.as_deref() == Some(row_key.as_str());
            let show_handle = row_hovered || drag.is_some_and(|(from, _, _)| from == i);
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
            // The index and the drag handle share one fixed-width slot, so hovering never shifts
            // the row; at rest the number is what shows.
            let lead = el().size(26.0, 44.0).center().child(if show_handle {
                drag_handle
            } else {
                text(format!("{}", i + 1)).key(format!("playlist/{}/index/{}", p.id, e.entry_id))
                    .font(view::SMALL).color(t.text_secondary)
            });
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
            // The remove button only appears on the hovered row, but its slot is always reserved.
            let remove_slot = if row_hovered && drag.is_none() { remove } else { el().size(32.0, 32.0) };
            let click_item = it.clone();
            let double_item = it.clone();
            let target = Target::item(it);
            let pid_click = pid.clone();
            let pid_double = pid.clone();
            let hover_key = row_key.clone();
            let mut row_el = row().key(row_key).role("button").label(it.title.clone()).focusable(true)
                .w_full().h(LIST_ROW_H).gap(12.0).px(8.0).pr(10.0).items_center().radius(10.0)
                .hover_fill(t.hover).focus_inset(ui).cursor(rune::Cursor::Pointer)
                .on_hover_change(move |s: &mut State, inside: bool, tx: &mut Tx| {
                    let changed = if inside {
                        if s.lists.hovered_row.as_deref() != Some(hover_key.as_str()) {
                            s.lists.hovered_row = Some(hover_key.clone());
                            true
                        } else { false }
                    } else if s.lists.hovered_row.as_deref() == Some(hover_key.as_str()) {
                        s.lists.hovered_row = None;
                        true
                    } else { false };
                    if changed { tx.instant(); } else { tx.live_only(); }
                })
                .on_press(move |s: &mut State| {
                    if reordering(&pid_click).is_some() { return; }
                    play_entry(s, &click_item);
                })
                .on_double_press(move |s: &mut State, _tx: &mut Tx| {
                    if reordering(&pid_double).is_some() { return; }
                    play_entry(s, &double_item);
                })
                .on_secondary_press(move |s: &mut State, press: rune::PointerPress, tx: &mut Tx| {
                    crate::card_menu::open(s, target.clone(), crate::card_menu::Place::Card(false), press, tx);
                })
                .child(lead)
                .child(art)
                .child(col().gap(4.0).grow(1.0).shrink().min_w(0.0)
                    .child(text(it.title.as_str()).font(view::BODY).color(t.text).truncate())
                    .child(sub_row))
                .child(text(fmt_duration_secs(it.runtime_secs, it.kind == "Audio")).font(view::SMALL).color(t.text_secondary))
                .child(remove_slot);
            if let Some((from, to, dy)) = drag && from == i {
                if !ui.reduced { row_el = row_el.shadow(14.0, 24.0, t.shadow); }
                row_el = row_el.offset(0.0, (from as f32 - to as f32) * LIST_PITCH + dy);
            }
            col_rows = col_rows.child(row_el);
        }
        col().key("playlist/list").w_full().child(col_rows)
    };
    col().key(format!("playlist/body/{}", p.id)).w_full()
        .child(header)
        .child(list.pt(28.0).px(DETAIL_PX))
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
    let surface_bg = popover::menu_bg(&ui.t);
    if let Some(ip) = &s.lists.item_picker {
        let name = ip.name.clone();
        let kind = ip.kind;
        let q = ip.query.text.trim().to_lowercase();
        let matches: Vec<&Item> = s.index.iter()
            .filter(|i| q.is_empty() || i.title.to_lowercase().contains(&q))
            .take(80).collect();
        let selected_count = ip.selected.len();
        let mut rows = col().key("lists/item-picker/list").w_full().gap(2.0);
        if matches.is_empty() {
            rows = rows.child(el().w_full().h(64.0).center()
                .child(text(if s.index.is_empty() { "Your library index hasn't loaded yet." } else { "No matching titles." })
                    .font(view::SMALL).color(ui.t.text_secondary)));
        }
        for it in &matches {
            let id = it.id.clone();
            let existing = ip.existing.contains(&it.id);
            let locked = kind == Kind::Collection && existing;
            let sel = !locked && (ip.selected.contains(&it.id) || locked);
            let sub = match it.kind.as_str() {
                "Series" => if it.year.is_empty() { "Series".into() } else { format!("Series · {}", it.year) },
                _ => if it.year.is_empty() { if it.kind.is_empty() { "Title".into() } else { it.kind.clone() } }
                     else { format!("{} · {}", if it.kind.is_empty() { "Title" } else { &it.kind }, it.year) },
            };
            let pic = view::picture(s, ui, format!("lists/item-picker/pic/{}", it.id),
                s.poster_url_w(it.image.as_ref(), 32.0), it.image_hash.as_ref(), &it.title)
                .size(32.0, 48.0).radius(4.0).clip_rounded(4.0);
            let title = it.title.clone();
            let mut row_el = row().key(format!("lists/item-picker/row/{}", it.id))
                .role("checkbox").checked(sel).label(title.clone())
                .w_full().h(52.0).gap(12.0).px(8.0).items_center().radius(8.0)
                .fill(if sel { ui.t.control_off } else { Color::TRANSPARENT });
            if locked {
                row_el = row_el.opacity(0.72).aria_disabled(true).focusable(false)
                    .help("Already in this collection");
            } else {
                row_el = row_el.focusable(true).hover_fill(ui.t.hover).cursor(rune::Cursor::Pointer)
                    .on_press(move |s: &mut State| {
                        if let Some(p) = s.lists.item_picker.as_mut() {
                            if !p.selected.remove(&id) { p.selected.insert(id.clone()); }
                        }
                    });
            }
            let trailing = if locked {
                row().child(checkbox(ui, true))
            } else if existing && kind == Kind::Playlist {
                row().gap(8.0).items_center()
                    .child(text("Already in playlist").font(view::SMALL).color(ui.t.text_secondary))
                    .child(checkbox(ui, sel))
            } else {
                row().child(checkbox(ui, sel))
            };
            row_el = row_el
                .child(pic)
                .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
                    .child(text(title).font(view::BODY).color(ui.t.text).truncate())
                    .child(text(sub).font(view::SMALL).color(ui.t.text_secondary).truncate()))
                .child(trailing);
            rows = rows.child(row_el);
        }
        let visible_h = if matches.is_empty() { 64.0 } else { (matches.len() as f32 * 52.0).min(360.0) };
        let overflow = matches.len() as f32 * 52.0 > 360.5;
        let scroll = col().key("lists/item-picker/scroll").w_full().h(visible_h).scroll(ScrollSpec::default()).scroll_margin(4.0).child(rows);
        let mut list_wrap = el().key("lists/item-picker/list-wrap").w_full().h(visible_h).child(scroll);
        if overflow {
            let fade = el().key("lists/item-picker/fade").pin(Some(0.0), None, Some(0.0), Some(0.0))
                .w_full().h(40.0).inert().a11y_hidden()
                .linear_gradient(std::f32::consts::PI, [(0.0, surface_bg.alpha(0.0)), (1.0, surface_bg)]);
            list_wrap = list_wrap.child(fade);
        }
        let body = col().w_full().gap(12.0)
            .child(dialog_input(ui, "lists/item-picker/search", &ip.query, "Search", "Search movies and shows")
                .on_edit(item_picker_query_mut)
                .on_input_change(|_: &mut State, tx: &mut Tx| tx.instant()))
            .child(list_wrap);
        let add_label = if selected_count == 0 { "Add".to_string() } else {
            format!("Add {selected_count} {}", if selected_count == 1 { "title" } else { "titles" })
        };
        let footer = row().gap(10.0).items_center()
            .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State, _: &mut Tx| s.lists.item_picker = None).build(&ui.k).key("lists/item-picker/cancel"))
            .child(if selected_count == 0 {
                Button::new(add_label).variant(ButtonVariant::Submit).disabled(true).build(&ui.k).key("lists/item-picker/add")
            } else {
                Button::new(add_label).variant(ButtonVariant::Submit)
                    .on_press(|s: &mut State, _: &mut Tx| submit_item_picker(s)).build(&ui.k).key("lists/item-picker/add")
            });
        let title = format!("Add titles to “{name}”");
        layer.push(crate::dialog_modal::modal(ui, "lists/item-picker", title,
            Some("Choose titles from your library.".into()), 540.0, ui.h * 0.78, Some(body), Some(footer), close_item_picker));
    }
    if let Some(p) = &s.lists.picker {
        let kind = p.kind;
        let items = &p.items;
        let q = p.query.text.trim().to_lowercase();
        let state = browse_state(s, kind);
        let subject_ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        let thumb_w = 30.0;
        let thumb_h = if kind == Kind::Collection { 45.0 } else { 30.0 };
        let mut body = col().w_full().gap(10.0)
            .child(dialog_input(ui, "lists/picker/search", &p.query, "Search", &format!("Search {}", plural_lower(kind)))
                .on_edit(picker_query_mut)
                .on_input_change(|_: &mut State, tx: &mut Tx| tx.instant()));
        let mut rows = col().key("lists/picker/list").w_full().gap(2.0);
        let new_label = format!("New {}…", kind.lower());
        rows = rows.child(row().key("lists/picker/new").role("button").label(new_label.clone()).focusable(true)
            .w_full().h(56.0).gap(12.0).px(8.0).items_center().radius(8.0)
            .hover_fill(ui.t.hover).cursor(rune::Cursor::Pointer)
            .on_press(move |s: &mut State| create_from_picker(s, kind))
            .child(el().size(thumb_w, thumb_h).center().child(icon(&icons::PLUS, 16.0).color(ui.t.text_secondary).a11y_hidden()))
            .child(text(new_label).font(view::BODY).color(ui.t.text)));
        match state {
            None | Some(Load::Loading) => {
                let mut sk = col().key("lists/picker/skeleton").w_full().gap(4.0).transition(Transition::none()).instant_entrances();
                for i in 0..3 {
                    sk = sk.child(row().key(format!("lists/picker/skeleton/{i}")).w_full().h(56.0).gap(12.0).px(8.0).items_center()
                        .child(el().size(30.0, 45.0).radius(4.0).fill(ui.t.control_track))
                        .child(col().gap(7.0).grow(1.0)
                            .child(view::bar(ui, 140.0, 11.0))
                            .child(view::bar(ui, 70.0, 9.0))));
                }
                rows = rows.child(sk);
            }
            Some(Load::Failed(e)) => {
                let kind_copy = kind;
                rows = rows.child(col().key("lists/picker/failed").w_full().py(16.0).gap(10.0).items_center()
                    .child(text(e.as_str()).font(view::SMALL).color(ui.danger()).wrap().center())
                    .child(view::button_icon(ui, "lists/picker/retry", None, "Try again", false).h(30.0)
                        .on_press(move |s: &mut State| {
                            s.fresh.remove(if kind_copy == Kind::Collection { "lists-collections" } else { "lists-playlists" });
                            ensure_kind(s, kind_copy, true);
                        })));
            }
            Some(Load::Ready(list)) if list.is_empty() => {
                rows = rows.child(col().key("lists/picker/empty").w_full().py(20.0).gap(4.0).items_center()
                    .child(text(format!("No {} yet", plural_lower(kind))).font(view::BODY).color(ui.t.text))
                    .child(text("Create one and it'll be added right away.").font(view::SMALL).color(ui.t.text_secondary)));
            }
            Some(Load::Ready(list)) => {
                let filtered: Vec<&MediaSummary> = list.iter()
                    .filter(|m| q.is_empty() || m.name.to_lowercase().contains(&q))
                    .collect();
                if filtered.is_empty() {
                    rows = rows.child(text(format!("No {} match “{}”.", plural_lower(kind), p.query.text.trim()))
                        .font(view::SMALL).color(ui.t.text_secondary).py(18.0).center().w_full());
                }
                for m in filtered {
                    let id = m.id.clone();
                    let name = m.name.clone();
                    let name_for_click = name.clone();
                    let sub = match kind {
                        Kind::Collection => collection_subtitle(m),
                        Kind::Playlist => playlist_subtitle(m),
                    };
                    let thumb = mosaic(s, ui, format!("lists/picker/mosaic/{}", m.id), &m.covers, thumb_w, thumb_h, 4.0, false, &m.name);
                    let present = subject_ids.iter().filter(|sid| m.item_ids.iter().any(|x| x == *sid)).count();
                    let all_present = present == subject_ids.len() && !subject_ids.is_empty();
                    let trailing: El = match kind {
                        Kind::Collection => {
                            if all_present {
                                row().gap(6.0).items_center()
                                    .child(text("Added").font(view::SMALL).color(ui.t.text))
                                    .child(icon(&icons::CHECK, 15.0).color(ui.accent()).a11y_hidden())
                            } else if present > 0 {
                                row().gap(6.0).items_center()
                                    .child(text(format!("{present} of {} added", subject_ids.len())).font(view::SMALL).color(ui.t.text_secondary))
                                    .child(icon(&icons::CHECK, 15.0).color(ui.t.text_secondary).a11y_hidden())
                            } else {
                                icon(&icons::PLUS, 15.0).color(ui.t.text_secondary).a11y_hidden()
                            }
                        }
                        Kind::Playlist => {
                            let mut tail = row().gap(8.0).items_center();
                            if present > 0 {
                                tail = tail.child(text("Already in playlist").font(view::SMALL).color(ui.t.text_secondary));
                            }
                            tail.child(icon(&icons::PLUS, 15.0).color(ui.t.text_secondary).a11y_hidden())
                        }
                    };
                    let mut row_el = row().key(format!("lists/picker/row/{}", m.id))
                        .role("button").label(name.clone()).focusable(true)
                        .w_full().h(56.0).gap(12.0).px(8.0).items_center().radius(8.0)
                        .hover_fill(ui.t.hover).cursor(rune::Cursor::Pointer);
                    if kind == Kind::Collection {
                        let id_click = id.clone();
                        let name_click = name.clone();
                        row_el = row_el.on_press(move |s: &mut State| toggle_collection_picker(s, &id_click, &name_click));
                    } else {
                        row_el = row_el.on_press(move |s: &mut State| add_picker_row(s, kind, id.clone(), name_for_click.clone()));
                    }
                    rows = rows.child(row_el
                        .child(thumb)
                        .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
                            .child(text(name).font(view::BODY).color(ui.t.text).truncate())
                            .child(text(sub).font(view::SMALL).color(ui.t.text_secondary).truncate()))
                        .child(trailing));
                }
            }
        }
        let list_el = col().key("lists/picker/scroll").w_full().max_h(336.0).scroll(ScrollSpec::default()).scroll_margin(4.0).child(rows);
        body = body.child(list_el);
        let footer = row().gap(10.0).items_center()
            .child(Button::new("Done").variant(ButtonVariant::Submit)
                .on_press(close_picker).build(&ui.k).key("lists/picker/done"));
        layer.push(crate::dialog_modal::modal(ui, "lists/picker", format!("Add to {}", kind.lower()),
            None, 500.0, ui.h * 0.78, Some(body), Some(footer), close_picker));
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
        let mut footer = row().gap(10.0).items_center()
            .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State, _: &mut Tx| s.lists.create = None).build(&ui.k).key("lists/create/cancel"));
        if d.busy {
            footer = footer.child(Spinner::new().size(14.0).color(ui.t.text_secondary).build(&ui.k));
            footer = footer.child(Button::new("Create").variant(ButtonVariant::Submit).disabled(true).build(&ui.k).key("lists/create/submit"));
        } else {
            footer = footer.child(Button::new("Create").variant(ButtonVariant::Submit)
                .on_press(|s: &mut State, tx: &mut Tx| submit_create(s, tx)).build(&ui.k).key("lists/create/submit"));
        }
        let desc = match &d.subject {
            Some(items) if !items.is_empty() => format!("Creates the {} and adds {} {}.", kind.lower(), items.len(), if items.len() == 1 { "title" } else { "titles" }),
            _ => "Give it a name. You can add titles afterwards.".to_string(),
        };
        layer.push(crate::dialog_modal::modal(ui, "lists/create", format!("New {}", kind.lower()),
            Some(desc), 420.0, ui.h * 0.8, Some(body), Some(footer), close_create));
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
        let footer = row().gap(10.0).items_center()
            .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State, _: &mut Tx| s.lists.rename = None).build(&ui.k).key("lists/rename/cancel"))
            .child(Button::new("Save").variant(ButtonVariant::Submit)
                .on_press(|s: &mut State, tx: &mut Tx| submit_rename(s, tx)).build(&ui.k).key("lists/rename/save"));
        layer.push(crate::dialog_modal::modal(ui, "lists/rename", format!("Rename {}", kind.lower()),
            Some(format!("Choose a new name for this {}.", kind.lower())), 420.0, ui.h * 0.8, Some(body), Some(footer), close_rename));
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
        let footer = row().gap(10.0).items_center()
            .child(Button::new("Cancel").variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State, _: &mut Tx| s.lists.delete = None).build(&ui.k).key("lists/delete/cancel"))
            .child(Button::new("Delete").variant(ButtonVariant::Danger)
                .on_press(|s: &mut State, _: &mut Tx| confirm_delete(s)).build(&ui.k).key("lists/delete/confirm"));
        layer.push(crate::dialog_modal::modal(ui, "lists/delete", title, Some(what.to_string()),
            420.0, ui.h * 0.8, None, Some(footer), close_delete));
    }
}

fn close_item_picker(s: &mut State, _: &mut Tx) { s.lists.item_picker = None; }
fn close_picker(s: &mut State, _: &mut Tx) { s.lists.picker = None; }
fn close_create(s: &mut State, _: &mut Tx) { s.lists.create = None; }
fn close_rename(s: &mut State, _: &mut Tx) { s.lists.rename = None; }
fn close_delete(s: &mut State, _: &mut Tx) { s.lists.delete = None; }