//! Renderers for the 13 Server · Admin pages. All controls are the settings row/card pieces so
//! the admin pages look identical to the rest of Settings; the only signal is the sidebar group.

use crate::admin::{self, AdminPage, CfgTarget, ConfirmTarget, LibTarget, PolicyTarget};
use crate::icons;
use crate::popover;
use crate::settings;
use crate::view::{FocusInset, Ui, SMALL};
use crate::State;
use rune::{El, GrowthSpec, Tx, col, el, icon, row, text, text_input};
use serde_json::{Value, json};

// ── Small helpers ───────────────────────────────────────────────────────────────────

fn group(ui: &Ui, title: &str, rows: Vec<El>) -> El {
    settings::grouped(ui, title, rows, None)
}

fn card_note(ui: &Ui, key: impl Into<String>, msg: &str) -> El {
    row().key(key.into()).w_full().px(settings::CARD_PX).py(12.0)
        .child(text(msg.to_owned()).font(SMALL).color(ui.t.text_secondary).wrap().grow(1.0).shrink().min_w(0.0))
}

fn muted(ui: &Ui, key: impl Into<String>, msg: &str) -> El {
    text(msg.to_owned()).key(key.into()).font(SMALL).color(ui.t.text_secondary).wrap()
}

fn cfg_target(page: AdminPage, snap: &'static str, get: &'static str, post: &'static str, field: &'static str) -> CfgTarget {
    CfgTarget { page, snap, get, post, field }
}

fn server_cfg(field: &'static str) -> CfgTarget {
    cfg_target(AdminPage::General, "config", "/System/Configuration", "/System/Configuration", field)
}

fn server_cfg_page(page: AdminPage, snap: &'static str, field: &'static str) -> CfgTarget {
    // Both General and Libraries/Logs/Playback store a copy of ServerConfiguration under "config".
    cfg_target(page, "config", "/System/Configuration", "/System/Configuration", field)
}

fn named_cfg(page: AdminPage, snap: &'static str, key: &'static str, field: &'static str) -> CfgTarget {
    cfg_target(page, snap, &format_static_get(key), &format_static_post(key), field)
}

// Small static path helpers (Jellyfin named configs have fixed URL paths).
fn format_static_get(key: &'static str) -> &'static str {
    match key {
        "encoding" => "/System/Configuration/encoding",
        "network" => "/System/Configuration/network",
        "metadata" => "/System/Configuration/metadata",
        "xbmcmetadata" => "/System/Configuration/xbmcmetadata",
        "livetv" => "/System/Configuration/livetv",
        _ => "/System/Configuration",
    }
}

fn format_static_post(key: &'static str) -> &'static str {
    match key {
        "branding" => "/System/Configuration/Branding",
        _ => format_static_get(key),
    }
}

fn cfg_toggle_row(s: &State, ui: &Ui, _key: &str, title: &str, detail: &str, target: CfgTarget, on: bool) -> El {
    admin::toggle_setting(s, ui, target.error_key(), title, detail, on, move |s, v| admin::apply_cfg_bool(s, target, v))
}

fn cfg_text_row(
    s: &State, ui: &Ui, key: &str, title: &str, detail: &str, input_key: &str, target: CfgTarget,
    multiline: bool, secure: bool,
) -> El {
    admin::text_row(s, ui, target.error_key(), title, detail, input_key.to_string(), multiline, secure,
        move |s, v, _tx| admin::apply_cfg_text(s, target, v))
}

fn cfg_num_row(
    s: &State, ui: &Ui, key: &str, title: &str, detail: &str, input_key: &str, target: CfgTarget,
) -> El {
    let _ = key;
    admin::number_row(s, ui, target.error_key(), title, detail, input_key.to_string(),
        move |s, n, _tx| admin::apply_cfg_num(s, target, n))
}

fn cfg_list_editor(
    s: &State, ui: &Ui, key: &str, title: &str, detail: &str, items: &[String], input_key: &str,
    add_hint: &str, target: CfgTarget,
) -> Vec<El> {
    let mut rows = Vec::new();
    let err = s.admin.error(&target.error_key());
    rows.push(admin::field_row(ui, format!("{key}/head"), title, detail, None, err));
    let mut row_el = row().w_full().px(settings::CARD_PX).pb(12.0).gap(8.0).items_center();
    let field_key = format!("input/{input_key}");
    let input_k = input_key.to_string();
    let edit = s.admin.input(input_key);
    let field = text_input(edit, settings::CONTROL).key(field_key.clone()).label(add_hint)
        .placeholder(add_hint, ui.t.text_secondary).color(ui.t.text)
        .on_edit(move |s: &mut State| s.admin.input_mut(&input_k))
        .single_line().grow(1.0).h(32.0).px(10.0).align_y(rune::Align::Center).radius(8.0)
        .fill(settings::select_fill(ui)).border(1.0, settings::select_border(ui));
    let add_key = input_key.to_string();
    let target2 = target;
    let items_owned = items.to_vec();
    let add = settings::action_link(ui, format!("{key}/add"), "Add", ui.accent(), move |s: &mut State, tx: &mut Tx| {
        let v = s.admin.input(&add_key).text.trim().to_string();
        if v.is_empty() { return; }
        let mut next = items_owned.clone();
        if !next.iter().any(|x| x == &v) { next.push(v); }
        s.admin.clear_form(&add_key);
        admin::apply_cfg_list(s, target2, next);
        tx.animated();
    });
    row_el = row_el.child(field).child(add);
    rows.push(row_el);
    for (i, item) in items.iter().enumerate() {
        let item2 = item.clone();
        let target2 = target;
        let list2 = items.to_vec();
        let remove = settings::action_link(ui, format!("{key}/remove/{i}"), "Remove", ui.danger(), move |s: &mut State, tx: &mut Tx| {
            let next: Vec<String> = list2.iter().filter(|x| *x != &item2).cloned().collect();
            admin::apply_cfg_list(s, target2, next);
            tx.animated();
        });
        rows.push(admin::field_row(ui, format!("{key}/item/{i}"), item, "", Some(remove), None));
    }
    rows
}

fn policy_target(user: &str, field: &'static str) -> PolicyTarget {
    PolicyTarget { user: user.to_string(), field }
}

fn policy_toggle_row(s: &State, ui: &Ui, _key: &str, title: &str, detail: &str, user: &str, field: &'static str, on: bool) -> El {
    let target = policy_target(user, field);
    admin::toggle_setting(s, ui, target.error_key(), title, detail, on, move |s, v| admin::apply_policy_bool(s, &target.user, target.field, v))
}

fn policy_text_row(
    s: &State, ui: &Ui, title: &str, detail: &str, user: &str, field: &'static str, input_key: &str,
    numeric: bool,
) -> El {
    let target = policy_target(user, field);
    if numeric {
        admin::number_row(s, ui, target.error_key(), title, detail, input_key.to_string(), move |s, n, _tx| {
            let target = target.clone();
            admin::apply_policy(s, target, json!(n));
        })
    } else {
        admin::text_row(s, ui, target.error_key(), title, detail, input_key.to_string(), false, false, move |s, v, _tx| {
            let target = target.clone();
            admin::apply_policy_text(s, &target.user, target.field, v);
        })
    }
}

fn policy_list_editor(
    s: &State, ui: &Ui, key: &str, title: &str, detail: &str, user: &str, field: &'static str,
    items: &[String], input_key: &str, add_hint: &str,
) -> Vec<El> {
    let target = policy_target(user, field);
    let mut rows = Vec::new();
    let err = s.admin.error(&target.error_key());
    rows.push(admin::field_row(ui, format!("{key}/head"), title, detail, None, err));
    let input_k = input_key.to_string();
    let field_key = format!("input/{input_key}");
    let edit = s.admin.input(input_key);
    let field_el = text_input(edit, settings::CONTROL).key(field_key).label(add_hint)
        .placeholder(add_hint, ui.t.text_secondary).color(ui.t.text)
        .on_edit(move |s: &mut State| s.admin.input_mut(&input_k))
        .single_line().grow(1.0).h(32.0).px(10.0).align_y(rune::Align::Center).radius(8.0)
        .fill(settings::select_fill(ui)).border(1.0, settings::select_border(ui));
    let add_key = input_key.to_string();
    let target2 = target.clone();
    let items_owned = items.to_vec();
    let add = settings::action_link(ui, format!("{key}/add"), "Add", ui.accent(), move |s: &mut State, tx: &mut Tx| {
        let v = s.admin.input(&add_key).text.trim().to_string();
        if v.is_empty() { return; }
        let mut next = items_owned.clone();
        if !next.iter().any(|x| x == &v) { next.push(v); }
        s.admin.clear_form(&add_key);
        admin::apply_policy_list(s, &target2.user, target2.field, next);
        tx.animated();
    });
    rows.push(row().w_full().px(settings::CARD_PX).pb(12.0).gap(8.0).items_center().child(field_el).child(add));
    for (i, item) in items.iter().enumerate() {
        let item2 = item.clone();
        let target2 = target.clone();
        let list2 = items.to_vec();
        let remove = settings::action_link(ui, format!("{key}/remove/{i}"), "Remove", ui.danger(), move |s: &mut State, tx: &mut Tx| {
            let next: Vec<String> = list2.iter().filter(|x| *x != &item2).cloned().collect();
            admin::apply_policy_list(s, &target2.user, target2.field, next);
            tx.animated();
        });
        rows.push(admin::field_row(ui, format!("{key}/item/{i}"), item, "", Some(remove), None));
    }
    rows
}

fn check_box(ui: &Ui, on: bool) -> El {
    let t = &ui.t;
    let base = el().size(16.0, 16.0).shrink().center();
    if on {
        base.radius(4.5).fill(t.text).child(icon(&icons::CHECK, 12.0).color(t.bg).a11y_hidden())
    } else {
        base.radius(4.5).border(1.5, t.text_secondary.alpha(0.55))
    }
}

fn check_row(ui: &Ui, key: String, label: &str, checked: bool, press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let t = &ui.t;
    row().key(key).role("checkbox").label(label.to_owned()).checked(checked).focusable(true)
        .focus_inset(ui).focus_ring_radius(8.0)
        .w_full().px(settings::CARD_PX).py(8.0).gap(10.0).items_center().cursor(rune::Cursor::Pointer)
        .hover_fill(t.control_off)
        .on_press(press)
        .child(check_box(ui, checked))
        .child(text(label.to_owned()).font(settings::ROW_TEXT).color(t.text).grow(1.0).shrink().min_w(0.0).wrap())
}

fn loc_options(s: &State, page: AdminPage) -> Vec<(String, String)> {
    let loc = admin::page_root(s, page, "loc");
    let mut out: Vec<(String, String)> = loc.as_array().cloned().unwrap_or_default().into_iter().filter_map(|o| {
        let value = admin::jstr(&o, "Value");
        if value.is_empty() { return None; }
        Some((value, admin::jstr(&o, "Name")))
    }).collect();
    if out.is_empty() {
        out.push(("en-US".into(), "English".into()));
    }
    out
}

fn country_options(s: &State, page: AdminPage) -> Vec<(String, String)> {
    let list = admin::page_root(s, page, "countries");
    let mut out: Vec<(String, String)> = list.as_array().cloned().unwrap_or_default().into_iter().filter_map(|o| {
        let code = {
            let c = admin::jstr(&o, "TwoLetterISORegionName");
            if c.is_empty() { admin::jstr(&o, "Name") } else { c }
        };
        if code.is_empty() { return None; }
        let label = {
            let d = admin::jstr(&o, "DisplayName");
            if d.is_empty() { admin::jstr(&o, "Name") } else { d }
        };
        Some((code, label))
    }).collect();
    if out.is_empty() {
        out.push(("US".into(), "United States".into()));
        out.push(("GB".into(), "United Kingdom".into()));
    }
    out
}

fn select_tabs(s: &State, ui: &Ui, page: AdminPage, names: &[&str], keys: &[&str]) -> El {
    let active = s.admin.tab(page);
    let page2 = page;
    admin::tab_row(ui, &format!("admin/{}", page.key()), names, active, move |s, i, tx| {
        set_tab(s, page2, i, tx);
        let _ = keys;
    })
}

fn set_tab(s: &mut State, page: AdminPage, i: usize, tx: &mut Tx) {
    if s.admin.tab(page) == i { return; }
    s.admin.set_tab(page, i);
    s.admin.errors.clear();
    tx.animated();
}

fn page_heading(s: &State, page: AdminPage) -> (String, String) {
    match page {
        AdminPage::Users => {
            if let Some(uid) = &s.admin.users_detail {
                let user = admin::snapshot(s, &format!("user|{uid}")).cloned().unwrap_or(Value::Null);
                let name = {
                    let n = admin::jstr(&user, "Name");
                    if n.is_empty() { "User".to_string() } else { n }
                };
                if s.admin.user_prefs {
                    return ("Users".into(), format!("{name} · Preferences"));
                }
                let tab = ["Profile", "Access", "Parental control", "Password"].get(s.admin.user_tab).copied().unwrap_or("Profile");
                return ("Users".into(), format!("{name} · {tab}"));
            }
        }
        AdminPage::Libraries => {
            if let Some(lib) = &s.admin.library_detail {
                let folders = admin::page_root(s, page, "folders");
                let name = folders.as_array().and_then(|a| a.iter().find(|f| {
                    admin::jstr(f, "ItemId") == *lib || admin::jstr(f, "Name") == *lib
                })).map(|f| admin::jstr(f, "Name")).unwrap_or_else(|| lib.clone());
                return ("Libraries".into(), format!("{name} · Options"));
            }
        }
        AdminPage::Tasks => {
            if let Some(id) = &s.admin.task_detail {
                let task = admin::snapshot(s, &format!("task|{id}")).cloned().unwrap_or(Value::Null);
                let name = {
                    let n = admin::jstr(&task, "Name");
                    if n.is_empty() { "Task".to_string() } else { n }
                };
                return ("Scheduled Tasks".into(), format!("{name} · Details"));
            }
        }
        AdminPage::Logs => {
            if let Some(name) = &s.admin.log_open {
                return ("Logs".into(), format!("{name}"));
            }
        }
        _ => {}
    }
    (page.label().to_string(), page.subtitle().to_string())
}

fn back_link(ui: &Ui, key: &str, label: &str, press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    settings::action_link(ui, key, label, ui.accent(), press)
}

// ── Overview ────────────────────────────────────────────────────────────────────────

fn overview_page(s: &State, ui: &Ui) -> El {
    let t = &ui.t;
    let info = admin::snapshot(s, "system").unwrap_or(&admin::NULL);
    let page = admin::snapshot(s, AdminPage::Overview.loader_key()).unwrap_or(&admin::NULL);
    let mut groups: Vec<El> = Vec::new();

    // Server identity + paths
    let os = {
        let d = admin::jstr(info, "OperatingSystemDisplayName");
        if d.is_empty() { {
            let o = admin::jstr(info, "OperatingSystem");
            if o.is_empty() { "—".into() } else { o }
        } } else { d }
    };
    let arch = {
        let a = admin::jstr(info, "SystemArchitecture");
        if a.is_empty() { "—".into() } else { a }
    };
    let mut server_rows = vec![
        admin::info_row(ui, "admin/overview/name", "Server name", &admin::jstr(info, "ServerName")),
        admin::info_row(ui, "admin/overview/version", "Version", &format!("{} · {}", admin::jstr(info, "Version"), admin::jstr(info, "ProductName"))),
        admin::info_row(ui, "admin/overview/os", "Operating system", &format!("{os} · {arch}")),
    ];
    for (key, label, field) in [
        ("program", "Program data", "ProgramDataPath"),
        ("cache", "Cache", "CachePath"),
        ("logs", "Logs", "LogPath"),
        ("metadata", "Metadata", "InternalMetadataPath"),
        ("transcode", "Transcode temp", "TranscodingTempPath"),
    ] {
        let v = admin::jstr(info, field);
        if !v.is_empty() {
            server_rows.push(admin::info_row(ui, format!("admin/overview/path/{key}"), label, &v));
        }
    }
    if admin::jbool(info, "HasUpdateAvailable") {
        server_rows.push(admin::info_row(ui, "admin/overview/update", "Update available", "A newer server version is available for this installation."));
    }
    groups.push(group(ui, "Server", server_rows));

    // Counts
    let counts = admin::root(page, "counts");
    let mut count_rows = Vec::new();
    for (key, label, field) in [
        ("movies", "Movies", "MovieCount"), ("series", "Shows", "SeriesCount"),
        ("episodes", "Episodes", "EpisodeCount"), ("songs", "Songs", "SongCount"),
        ("albums", "Albums", "AlbumCount"), ("artists", "Artists", "ArtistCount"),
        ("books", "Books", "BookCount"), ("boxsets", "Box sets", "BoxSetCount"),
    ] {
        let n = admin::jnum(counts, field);
        if n > 0 || matches!(key, "movies" | "series" | "episodes") {
            count_rows.push(admin::info_row(ui, format!("admin/overview/count/{key}"), label, &n.to_string()));
        }
    }
    if !count_rows.is_empty() { groups.push(group(ui, "Library counts", count_rows)); }

    // Running tasks
    let tasks = admin::root(page, "tasks");
    let mut running_rows = Vec::new();
    if let Some(arr) = tasks.as_array() {
        for (i, task) in arr.iter().enumerate() {
            let state = admin::jstr(task, "State");
            if state == "Running" || state == "Cancelling" {
                let progress = task.get("CurrentProgressPercentage").and_then(Value::as_f64);
                let detail = match progress {
                    Some(p) => format!("{state} · {:.0}%", p),
                    None => state.clone(),
                };
                running_rows.push(admin::info_row(ui, format!("admin/overview/running/{i}"), &admin::jstr(task, "Name"), &detail));
            }
        }
    }
    if running_rows.is_empty() {
        running_rows.push(card_note(ui, "admin/overview/running/none", "No scheduled tasks are running."));
    }
    let go_tasks = back_link(ui, "admin/overview/go-tasks", "Open Scheduled Tasks", |s, tx| {
        crate::settings::open_at(s, crate::settings::Section::Admin(AdminPage::Tasks));
        tx.instant();
    });
    running_rows.push(row().w_full().px(settings::CARD_PX).pb(12.0).justify_end().child(go_tasks));
    groups.push(group(ui, "Running tasks", running_rows));

    // Sessions
    let sessions = admin::root(page, "sessions");
    let mut session_rows = Vec::new();
    let active_sessions: Vec<&Value> = sessions.as_array().map(|a| a.iter().filter(|x| admin::jbool(x, "IsActive")).collect()).unwrap_or_default();
    if active_sessions.is_empty() {
        session_rows.push(card_note(ui, "admin/overview/sessions/none", "No active sessions."));
    }
    for (i, sess) in active_sessions.iter().enumerate() {
        let id = admin::jstr(sess, "Id");
        let who = admin::jstr(sess, "UserName");
        let device = {
            let dn = admin::jstr(sess, "DeviceName");
            if dn.is_empty() { admin::jstr(sess, "Client") } else { dn }
        };
        let now_playing = sess.get("NowPlayingItem").and_then(|x| x.get("Name")).and_then(Value::as_str).unwrap_or("");
        let paused = sess.get("PlayState").is_some_and(|p| admin::jbool(p, "IsPaused"));
        let detail = if now_playing.is_empty() {
            format!("{who} · {device}")
        } else {
            format!("{who} · {device} · {} {now_playing}", if paused { "Paused:" } else { "Playing:" })
        };
        let sid = id.clone();
        let stop = settings::action_link(ui, format!("admin/overview/session/{i}/stop"), "Stop", ui.danger(), move |s: &mut State, tx: &mut Tx| {
            let sid = sid.clone();
            admin::mutate(s, &format!("session-stop-{sid}"), "row/overview-session-stop",
                move |session| admin::send(session, "POST", &format!("/Sessions/{}/Playing/Stop", admin::urlencode(&sid)), None),
                |s, r| { if r.is_ok() { ensure_overview_reload(s); } });
            tx.animated();
        });
        let sid2 = id.clone();
        let msg = settings::action_link(ui, format!("admin/overview/session/{i}/message"), "Message", ui.accent(), move |s: &mut State, tx: &mut Tx| {
            if s.admin.session_msg.as_deref() == Some(&sid2) {
                s.admin.session_msg = None;
            } else {
                s.admin.session_msg = Some(sid2.clone());
                s.admin.seed_input(&format!("session-msg-{sid2}"), "");
                tx.focus_when_shown(format!("input/session-msg-{sid2}"), false);
            }
            tx.animated();
        });
        let controls = row().gap(12.0).items_center().child(msg).child(stop);
        session_rows.push(admin::field_row(ui, format!("admin/overview/session/{i}"), &device, &detail, Some(controls),
            s.admin.error("row/overview-session-stop").or_else(|| s.admin.error("row/overview-session-msg"))));
        if s.admin.session_msg.as_deref() == Some(id.as_str()) {
            let input_key = format!("session-msg-{id}");
            let field_key = format!("input/{input_key}");
            let ik = input_key.clone();
            let edit = s.admin.input(&input_key);
            let field = text_input(edit, settings::CONTROL).key(field_key.clone()).label("Message")
                .placeholder("Message to show on that device", ui.t.text_secondary).color(ui.t.text)
                .on_edit(move |s: &mut State| s.admin.input_mut(&ik))
                .single_line().h(32.0).px(10.0).align_y(rune::Align::Center).radius(8.0)
                .fill(settings::select_fill(ui)).border(1.0, settings::select_border(ui));
            let sid3 = id.clone();
            let ik2 = input_key.clone();
            let send_btn = settings::action_link(ui, format!("admin/overview/session/{i}/send"), "Send", ui.accent(), move |s: &mut State, tx: &mut Tx| {
                let text_val = s.admin.input(&ik2).text.trim().to_string();
                if text_val.is_empty() { return; }
                let sid = sid3.clone();
                admin::mutate(s, &format!("session-msg-{sid}"), "row/overview-session-msg",
                    move |session| admin::send(session, "POST", &format!("/Sessions/{}/Message", admin::urlencode(&sid)),
                        Some(&json!({"Header": "Message from the server", "Text": text_val, "TimeoutMs": 15000}))),
                    |s, r| {
                        if r.is_ok() {
                            s.admin.session_msg = None;
                            s.admin.status = Some("Message sent.".into());
                        }
                    });
                tx.animated();
            });
            session_rows.push(row().w_full().px(settings::CARD_PX).pb(12.0).gap(8.0).items_center().child(field.grow(1.0)).child(send_btn));
        }
    }
    groups.push(group(ui, "Active sessions", session_rows));

    // Recent activity
    let activity = admin::root(page, "activity");
    let mut act_rows = Vec::new();
    if let Some(items) = activity.get("Items").and_then(Value::as_array) {
        for (i, item) in items.iter().enumerate() {
            let overview = {
                let o = admin::jstr(item, "ShortOverview");
                if o.is_empty() { admin::rel_time(&admin::jstr(item, "Date")) } else { format!("{} · {}", admin::rel_time(&admin::jstr(item, "Date")), o) }
            };
            act_rows.push(admin::info_row(ui, format!("admin/overview/activity/{i}"), &admin::jstr(item, "Name"), &overview));
        }
    }
    if act_rows.is_empty() {
        act_rows.push(card_note(ui, "admin/overview/activity/none", "No recent activity."));
    }
    let go_act = back_link(ui, "admin/overview/go-activity", "Open Activity", |s, tx| {
        s.admin.set_tab(AdminPage::Devices, 1);
        crate::settings::open_at(s, crate::settings::Section::Admin(AdminPage::Devices));
        tx.instant();
    });
    act_rows.push(row().w_full().px(settings::CARD_PX).pb(12.0).justify_end().child(go_act));
    groups.push(group(ui, "Recent activity", act_rows));

    // Storage
    let mut storage_rows = Vec::new();
    let storage = admin::root(page, "storage");
    if let Some(obj) = storage.as_object() {
        for (key, label) in [("ProgramDataFolder", "Program data"), ("CacheFolder", "Cache"), ("LogFolder", "Logs"), ("InternalMetadataFolder", "Metadata")] {
            if let Some(folder) = obj.get(key) {
                let path = admin::jstr(folder, "Path");
                let free = admin::jnum(folder, "FreeSpace");
                let used = admin::jnum(folder, "UsedSpace");
                let detail = if free > 0 || used > 0 {
                    format!("{path} · {} free of {}", admin::format_bytes(free), admin::format_bytes(free + used))
                } else { path };
                storage_rows.push(admin::info_row(ui, format!("admin/overview/storage/{key}"), label, &detail));
            }
        }
    }
    let drives = admin::root(page, "drives");
    if let Some(arr) = drives.as_array() {
        for (i, d) in arr.iter().enumerate() {
            let name = admin::jstr(d, "Name");
            let path = admin::jstr(d, "Path");
            let detail = if path != name { format!("{} · {}", path, admin::jstr(d, "Type")) } else { admin::jstr(d, "Type") };
            storage_rows.push(admin::info_row(ui, format!("admin/overview/drive/{i}"), &name, &detail));
        }
    }
    if storage_rows.is_empty() { storage_rows.push(card_note(ui, "admin/overview/storage/empty", "No storage information available.")); }
    groups.push(group(ui, "Storage", storage_rows));

    // Server control
    let restart = settings::action_link(ui, "admin/overview/restart", "Restart server", ui.danger(), |s: &mut State, tx: &mut Tx| {
        admin::open_confirm(s, ConfirmTarget::RestartServer, tx);
    });
    let shutdown = settings::action_link(ui, "admin/overview/shutdown", "Shut down server", ui.danger(), |s: &mut State, tx: &mut Tx| {
        admin::open_confirm(s, ConfirmTarget::ShutdownServer, tx);
    });
    let controls = row().gap(14.0).items_center().child(restart).child(shutdown);
    groups.push(group(ui, "Server control", vec![
        admin::field_row(ui, "admin/overview/restart-row", "Restart or shut down", "Restarting applies pending changes; shutting down stops the server until it is started on its host.", Some(controls), s.admin.error("row/admin-restart").or_else(|| s.admin.error("row/admin-shutdown"))),
    ]));

    let _ = t;
    col().key("admin/overview/body").w_full().gap(20.0).children(groups)
}

fn ensure_overview_reload(s: &mut State) {
    // Overview itself has a loader; use task to reload it.
    admin::ensure_page_reload(s, AdminPage::Overview);
}

// ── General ─────────────────────────────────────────────────────────────────────────

fn general_page(s: &State, ui: &Ui) -> El {
    let page = AdminPage::General;
    let cfg = admin::page_root(s, page, "config");
    let branding = admin::page_root(s, page, "branding");
    let loc = loc_options(s, page);
    let mut groups = Vec::new();

    let name_row = cfg_text_row(s, ui, "admin/general/name", "Server name", "The name shown in Splice and other clients.", "general-server-name", server_cfg("ServerName"), false, false);
    let lang_row = admin::cfg_select_row(s, ui, "admin/general/ui-culture", "Preferred display language", "Default language for the server interface.", server_cfg("UICulture"), loc, &admin::jstr(cfg, "UICulture"));
    let quick = cfg_toggle_row(s, ui, "admin/general/quick-connect", "Enable Quick Connect", "Let clients sign in by approving a short code from an already signed-in account.", server_cfg("QuickConnectAvailable"), admin::jbool(cfg, "QuickConnectAvailable"));
    let fanout = cfg_num_row(s, ui, "admin/general/fanout", "Library scan fan-out concurrency", "How many libraries scan at once. 0 lets the server choose.", "general-fanout", server_cfg("LibraryScanFanoutConcurrency"));
    let image_limit = cfg_num_row(s, ui, "admin/general/image-limit", "Parallel image encoding limit", "How many images are encoded at once. 0 lets the server choose.", "general-image-limit", server_cfg("ParallelImageEncodingLimit"));
    let cache_path = admin::jstr(cfg, "CachePath");
    let meta_path = admin::jstr(cfg, "MetadataPath");
    let cache_row = admin::info_row(ui, "admin/general/cache-path", "Cache path", &format!("{} · read-only in Splice", if cache_path.is_empty() { "Default" } else { cache_path.as_str() }));
    let meta_row = admin::info_row(ui, "admin/general/metadata-path", "Metadata path", &format!("{} · read-only in Splice", if meta_path.is_empty() { "Default" } else { meta_path.as_str() }));
    groups.push(group(ui, "Identity", vec![name_row, lang_row]));
    groups.push(group(ui, "Paths", vec![cache_row, meta_row, card_note(ui, "admin/general/paths-note", "Server filesystem paths are shown read-only in this version.")]));
    groups.push(group(ui, "Quick Connect", vec![quick]));
    groups.push(group(ui, "Performance", vec![fanout, image_limit]));

    // Branding
    let brand_toggle = {
        let target = cfg_target(AdminPage::General, "branding", "/Branding/Configuration", "/System/Configuration/Branding", "SplashscreenEnabled");
        admin::toggle_setting(s, ui, "admin/general/splash-enabled", "Enable splash screen", "Show a splash screen while clients start up.", admin::jbool(branding, "SplashscreenEnabled"), move |s, v| admin::apply_cfg_bool(s, target, v))
    };
    let splash_remove = settings::action_link(ui, "admin/general/splash-remove", "Remove custom image", ui.danger(), |s, tx| {
        admin::open_confirm(s, ConfirmTarget::RemoveSplash, tx);
    });
    let splash = admin::field_row(ui, "admin/general/splash-image", "Custom splash image", "Uploading an image from Splice isn't available yet. You can remove a custom image if one is set.", Some(splash_remove), s.admin.error("row/general-splash"));
    let css_target = cfg_target(AdminPage::General, "branding", "/Branding/Configuration", "/System/Configuration/Branding", "CustomCss");
    let css = cfg_text_row(s, ui, "admin/general/css", "Custom CSS", "CSS added to the server's login and web pages.", "general-css", css_target, true, false);
    let disc_target = cfg_target(AdminPage::General, "branding", "/Branding/Configuration", "/System/Configuration/Branding", "LoginDisclaimer");
    let disc = cfg_text_row(s, ui, "admin/general/disclaimer", "Login disclaimer", "Text shown to people signing in.", "general-disclaimer", disc_target, true, false);
    groups.push(group(ui, "Branding", vec![brand_toggle, splash, css, disc]));
    col().key("admin/general/body").w_full().gap(20.0).children(groups)
}

// ── Users ───────────────────────────────────────────────────────────────────────────

fn users_page(s: &State, ui: &Ui) -> El {
    let page = AdminPage::Users;
    let data = snapshot_or_empty(s, page);
    let mut groups = Vec::new();
    if let Some(uid) = s.admin.users_detail.clone() {
        let user = admin::snapshot(s, &format!("user|{uid}")).cloned().unwrap_or_else(|| {
            data.get("users").and_then(Value::as_array).and_then(|a| a.iter().find(|u| admin::jstr(u, "Id") == uid).cloned()).unwrap_or(Value::Null)
        });
        if !user.is_object() {
            return col().w_full().gap(12.0)
                .child(back_link(ui, "admin/users/back", "Back to all users", |s, tx| { s.admin.users_detail = None; s.admin.user_prefs = false; tx.instant(); }))
                .child(muted(ui, "admin/users/missing", "That user could not be loaded."));
        }
        let name = admin::jstr(&user, "Name");
        let tabs = ["Profile", "Access", "Parental control", "Password"];
        let active_tab = s.admin.user_tab;
        let back = back_link(ui, "admin/users/back", "← All users", |s, tx| { s.admin.users_detail = None; s.admin.user_prefs = false; tx.instant(); });
        let mut head = col().key("admin/users/detail/head").w_full().gap(14.0).child(back);
        if !s.admin.user_prefs {
            head = head.child(admin::segmented_tabs(ui, "admin/users/detail/tabs", "User sections", &tabs, active_tab, move |s, i, tx| {
                s.admin.set_user_tab(i);
                s.admin.user_prefs = false;
                s.admin.errors.clear();
                tx.animated();
            }));
        }
        groups.push(head);
        if s.admin.user_prefs {
            groups.push(user_prefs_view(s, ui, &uid, &user));
            return col().key(format!("admin/users/detail/{uid}")).w_full().gap(16.0).children(groups);
        }
        let content = match active_tab {
            0 => user_profile_tab(s, ui, &uid, &user, &data),
            1 => user_access_tab(s, ui, &uid, &user, &data),
            2 => user_parental_tab(s, ui, &uid, &user, &data),
            _ => user_password_tab(s, ui, &uid, &user),
        };
        let _ = name;
        groups.push(crate::segmented::swipe_page(ui, "admin/users/detail/swipe",
            format!("admin/users/detail/tab/{active_tab}"), s.admin.user_tab_dir(), content));
        return col().key(format!("admin/users/detail/{uid}")).w_full().gap(24.0).children(groups);
    }

    let users = admin::root(&data, "users");
    let mut user_rows = Vec::new();
    let me_id = s.session.as_ref().map(|x| x.user_id.clone()).unwrap_or_default();
    if let Some(arr) = users.as_array() {
        for (i, u) in arr.iter().enumerate() {
            let id = admin::jstr(u, "Id");
            let name = admin::jstr(u, "Name");
            let policy = u.get("Policy").cloned().unwrap_or(Value::Null);
            let mut badges = Vec::new();
            if admin::jbool(&policy, "IsAdministrator") { badges.push("Administrator"); }
            if admin::jbool(&policy, "IsHidden") { badges.push("Hidden"); }
            if admin::jbool(&policy, "IsDisabled") { badges.push("Disabled"); }
            let last = admin::rel_time(&admin::jstr(u, "LastActivityDate"));
            let mut detail = badges.join(" · ");
            if !last.is_empty() && last != "—" {
                if !detail.is_empty() { detail.push_str(" · "); }
                detail.push_str(&format!("Last active {last}"));
            }
            if detail.is_empty() { detail = "No recent activity".into(); }
            let uid_edit = id.clone();
            let edit = settings::action_link(ui, format!("admin/users/{i}/edit"), "Edit", ui.accent(), move |s: &mut State, tx: &mut Tx| {
                s.admin.users_detail = Some(uid_edit.clone());
                s.admin.set_user_tab(0);
                s.admin.user_prefs = false;
                s.admin.errors.clear();
                admin::ensure_user_public(s, &uid_edit);
                tx.focus_when_shown("admin/users/back", false);
                tx.instant();
            });
            let mut controls = row().gap(12.0).items_center().child(edit);
            if id != me_id {
                let uid_del = id.clone();
                let name_del = name.clone();
                let del = settings::action_link(ui, format!("admin/users/{i}/delete"), "Delete", ui.danger(), move |s: &mut State, tx: &mut Tx| {
                    admin::open_confirm(s, ConfirmTarget::DeleteUser { id: uid_del.clone(), name: name_del.clone() }, tx);
                });
                controls = controls.child(del);
            }
            user_rows.push(admin::field_row(ui, format!("admin/users/{i}"), &name, &detail, Some(controls), None));
        }
    }
    if user_rows.is_empty() { user_rows.push(card_note(ui, "admin/users/empty", "No users on this server.")); }
    if let Some(e) = s.admin.error("page/users") { user_rows.push(admin::error_text(ui, "admin/users/page-error", e)); }
    groups.push(group(ui, "Users", user_rows));

    // Add user form
    if s.admin.adding_user {
        let name_field = simple_input(s, ui, "user-new-name", "Username");
        let pw_field = simple_input(s, ui, "user-new-password", "Password (optional)").secure();
        let create = settings::action_link(ui, "admin/users/add/create", "Create user", ui.accent(), |s: &mut State, tx: &mut Tx| {
            let name = s.admin.input("user-new-name").text.trim().to_string();
            if name.is_empty() {
                s.admin.errors.insert("row/new-user".into(), "Enter a name for the user.".into());
                tx.animated();
                return;
            }
            let pw = s.admin.input("user-new-password").text.clone();
            let mut body = json!({"Name": name});
            if !pw.is_empty() { body["Password"] = json!(pw); }
            admin::mutate(s, "new-user", "row/new-user", move |session| admin::send(session, "POST", "/Users/New", Some(&body)), |s, r| {
                if r.is_ok() {
                    s.admin.adding_user = false;
                    s.admin.clear_form("user-new-name");
                    s.admin.clear_form("user-new-password");
                    admin::ensure_page_reload(s, AdminPage::Users);
                }
            });
            tx.animated();
        });
        let cancel = settings::action_link(ui, "admin/users/add/cancel", "Cancel", ui.t.text_secondary, |s, tx| {
            s.admin.adding_user = false; tx.animated();
        });
        let controls = row().gap(12.0).items_center().child(create).child(cancel);
        groups.push(group(ui, "Add user", vec![
            admin::field_row(ui, "admin/users/add/name", "Name", "", Some(name_field), None),
            admin::field_row(ui, "admin/users/add/password", "Password", "Leave empty for no password.", Some(pw_field), None),
            admin::field_row(ui, "admin/users/add/actions", "", "", Some(controls), s.admin.error("row/new-user")),
        ]));
    }
    col().key("admin/users/list").w_full().gap(20.0).children(groups)
}

fn snapshot_or_empty(s: &State, page: AdminPage) -> Value {
    admin::snapshot(s, page.loader_key()).cloned().unwrap_or_else(|| json!({}))
}

fn simple_input(s: &State, ui: &Ui, input_key: &str, placeholder: &str) -> El {
    let field_key = format!("input/{input_key}");
    let ik = input_key.to_string();
    let edit = s.admin.input(input_key);
    text_input(edit, settings::CONTROL).key(field_key).label(placeholder)
        .placeholder(placeholder, ui.t.text_secondary).color(ui.t.text)
        .on_edit(move |s: &mut State| s.admin.input_mut(&ik))
        .single_line().w(220.0).h(32.0).px(10.0).align_y(rune::Align::Center).radius(8.0)
        .fill(settings::select_fill(ui)).border(1.0, settings::select_border(ui))
}

fn user_profile_tab(s: &State, ui: &Ui, uid: &str, user: &Value, data: &Value) -> El {
    let policy = user.get("Policy").cloned().unwrap_or(Value::Null);
    let mut groups = Vec::new();
    let name_row = admin::text_row(s, ui, format!("user-name-{uid}"), "Name", "The visible account name.",
        format!("user-name-{uid}"), false, false, {
            let uid = uid.to_string();
            move |s, v, _tx| admin::apply_user_name(s, &uid, v)
        });
    let bitrate_row = {
        let target = policy_target(uid, "RemoteClientBitrateLimit");
        admin::text_row(s, ui, target.error_key(), "Remote client bitrate limit", "Mbps for clients outside the local network. 0 means no limit.",
            format!("user-bitrate-{uid}"), false, false, move |s, v, _tx| admin::apply_policy_text(s, &target.user, target.field, v))
    };
    let sessions_row = policy_text_row(s, ui, "Max active sessions", "0 means unlimited.", uid, "MaxActiveSessions", &format!("user-sessions-{uid}"), true);
    let attempts_row = policy_text_row(s, ui, "Login attempts before lockout", "-1 disables lockout.", uid, "LoginAttemptsBeforeLockout", &format!("user-login-attempts-{uid}"), true);
    groups.push(group(ui, "Profile", vec![
        name_row,
        policy_toggle_row(s, ui, "admin/user/admin", "Allow this user to manage the server", "Administrators can open Server settings and manage users, libraries and plugins.", uid, "IsAdministrator", admin::jbool(&policy, "IsAdministrator")),
        policy_toggle_row(s, ui, "admin/user/hidden", "Hide user from login screen", "The account can still sign in by typing its name.", uid, "IsHidden", admin::jbool(&policy, "IsHidden")),
        policy_toggle_row(s, ui, "admin/user/disabled", "Disable user", "The account can't sign in or use the server.", uid, "IsDisabled", admin::jbool(&policy, "IsDisabled")),
        policy_toggle_row(s, ui, "admin/user/remote-access", "Allow remote access", "Connections from outside the server's local network.", uid, "EnableRemoteAccess", admin::jbool(&policy, "EnableRemoteAccess")),
        policy_toggle_row(s, ui, "admin/user/collections", "Allow collection management", "Create and edit collections.", uid, "EnableCollectionManagement", admin::jbool(&policy, "EnableCollectionManagement")),
        policy_toggle_row(s, ui, "admin/user/subtitles", "Allow subtitle management", "Search, download and edit subtitles.", uid, "EnableSubtitleManagement", admin::jbool(&policy, "EnableSubtitleManagement")),
        policy_toggle_row(s, ui, "admin/user/lyrics", "Allow lyric management", "Fetch and edit lyrics.", uid, "EnableLyricManagement", admin::jbool(&policy, "EnableLyricManagement")),
    ]));
    let syncplay = admin::policy_select_row(s, ui, "admin/user/syncplay", "SyncPlay access", "Whether the user can create or join shared viewing groups.",
        uid, "SyncPlayAccess", vec![("CreateAndJoinGroups".into(), "Create and join groups".into()), ("JoinGroups".into(), "Join groups".into()), ("None".into(), "None".into())],
        &admin::jstr(&policy, "SyncPlayAccess"));
    groups.push(group(ui, "Access controls", vec![syncplay, bitrate_row, sessions_row, attempts_row]));
    let providers = admin::root(data, "providers");
    let reset_providers = admin::root(data, "reset_providers");
    let provider_opts: Vec<(String, String)> = providers.as_array().cloned().unwrap_or_default().into_iter().map(|p| (admin::jstr(&p, "Id"), admin::jstr(&p, "Name"))).collect();
    let reset_opts: Vec<(String, String)> = reset_providers.as_array().cloned().unwrap_or_default().into_iter().map(|p| (admin::jstr(&p, "Id"), admin::jstr(&p, "Name"))).collect();
    if provider_opts.len() > 1 {
        groups.push(group(ui, "Authentication", vec![
            admin::policy_select_row(s, ui, "admin/user/auth-provider", "Authentication provider", "How this user signs in.", uid, "AuthenticationProviderId", provider_opts, &admin::jstr(&policy, "AuthenticationProviderId")),
        ]));
    }
    if reset_opts.len() > 1 {
        groups.push(group(ui, "Password reset", vec![
            admin::policy_select_row(s, ui, "admin/user/reset-provider", "Password reset provider", "How this user resets a forgotten password.", uid, "PasswordResetProviderId", reset_opts, &admin::jstr(&policy, "PasswordResetProviderId")),
        ]));
    }
    let prefs = settings::action_link(ui, "admin/user/prefs-open", "Open preferences", ui.accent(), |s, tx| {
        s.admin.user_prefs = true;
        tx.instant();
    });
    groups.push(group(ui, "Preferences", vec![
        admin::field_row(ui, "admin/user/prefs-row", "This user's playback preferences", "Audio, subtitles, next up and home display defaults stored on the server for this user.", Some(prefs), None),
    ]));
    col().w_full().gap(20.0).children(groups)
}

fn user_access_tab(s: &State, ui: &Ui, uid: &str, user: &Value, data: &Value) -> El {
    let policy = user.get("Policy").cloned().unwrap_or(Value::Null);
    let mut groups = Vec::new();
    let folders = media_folders(data);
    let mut lib_rows = vec![
        admin::policy_select_row(s, ui, "admin/user/all-folders", "Library access", "All libraries or only the selected ones.",
            uid, "EnableAllFolders", vec![("true".into(), "All libraries".into()), ("false".into(), "Selected libraries".into())], if admin::jbool(&policy, "EnableAllFolders") { "true" } else { "false" }),
    ];
    if !admin::jbool(&policy, "EnableAllFolders") {
        let list = admin::jstrs(&policy, "EnabledFolders");
        for (i, (id, name)) in folders.iter().enumerate() {
            let on = list.iter().any(|x| x == id);
            let uid2 = uid.to_string(); let id2 = id.clone();
            lib_rows.push(check_row(ui, format!("admin/user/folder/{i}"), name, on, move |s, tx| {
                admin::toggle_policy_list_item(s, &uid2, "EnabledFolders", &id2, !on);
                tx.animated();
            }));
        }
        if let Some(e) = s.admin.error(&format!("row/policy::{}::EnabledFolders", uid)) {
            lib_rows.push(admin::error_text(ui, "admin/user/folders-error", e));
        }
    }
    groups.push(group(ui, "Library access", lib_rows));

    // Channels
    let channels = channels_list(data);
    if !channels.is_empty() {
        let mut rows = vec![admin::policy_select_row(s, ui, "admin/user/all-channels", "Channel access", "All channels or selected plugins.",
            uid, "EnableAllChannels", vec![("true".into(), "All channels".into()), ("false".into(), "Selected channels".into())], if admin::jbool(&policy, "EnableAllChannels") { "true" } else { "false" })];
        if !admin::jbool(&policy, "EnableAllChannels") {
            let list = admin::jstrs(&policy, "EnabledChannels");
            for (i, (id, name)) in channels.iter().enumerate() {
                let on = list.iter().any(|x| x == id);
                let uid2 = uid.to_string(); let id2 = id.clone();
                rows.push(check_row(ui, format!("admin/user/channel/{i}"), name, on, move |s, tx| {
                    admin::toggle_policy_list_item(s, &uid2, "EnabledChannels", &id2, !on);
                    tx.animated();
                }));
            }
            if let Some(e) = s.admin.error(&format!("row/policy::{}::EnabledChannels", uid)) {
                rows.push(admin::error_text(ui, "admin/user/channels-error", e));
            }
        }
        groups.push(group(ui, "Channel access", rows));
    }

    // Devices
    let devices = devices_list(data);
    let mut dev_rows = vec![admin::policy_select_row(s, ui, "admin/user/all-devices", "Device access", "All devices or only the selected ones.",
        uid, "EnableAllDevices", vec![("true".into(), "All devices".into()), ("false".into(), "Selected devices".into())], if admin::jbool(&policy, "EnableAllDevices") { "true" } else { "false" })];
    if !admin::jbool(&policy, "EnableAllDevices") {
        let list = admin::jstrs(&policy, "EnabledDevices");
        for (i, (id, name)) in devices.iter().enumerate() {
            let on = list.iter().any(|x| x == id);
            let uid2 = uid.to_string(); let id2 = id.clone();
            dev_rows.push(check_row(ui, format!("admin/user/device/{i}"), name, on, move |s, tx| {
                admin::toggle_policy_list_item(s, &uid2, "EnabledDevices", &id2, !on);
                tx.animated();
            }));
        }
        if let Some(e) = s.admin.error(&format!("row/policy::{}::EnabledDevices", uid)) {
            dev_rows.push(admin::error_text(ui, "admin/user/devices-error", e));
        }
    }
    groups.push(group(ui, "Device access", dev_rows));

    groups.push(group(ui, "Playback", vec![
        policy_toggle_row(s, ui, "admin/user/media", "Allow media playback", "The user can stream media.", uid, "EnableMediaPlayback", admin::jbool(&policy, "EnableMediaPlayback")),
        policy_toggle_row(s, ui, "admin/user/audio-transcode", "Allow audio transcoding", "The server may transcode audio.", uid, "EnableAudioPlaybackTranscoding", admin::jbool(&policy, "EnableAudioPlaybackTranscoding")),
        policy_toggle_row(s, ui, "admin/user/video-transcode", "Allow video transcoding", "The server may transcode video.", uid, "EnableVideoPlaybackTranscoding", admin::jbool(&policy, "EnableVideoPlaybackTranscoding")),
        policy_toggle_row(s, ui, "admin/user/remux", "Allow playback remuxing", "The server may remux containers without re-encoding.", uid, "EnablePlaybackRemuxing", admin::jbool(&policy, "EnablePlaybackRemuxing")),
        policy_toggle_row(s, ui, "admin/user/force-transcode", "Force remote-source transcoding", "Remote sources are always transcoded.", uid, "ForceRemoteSourceTranscoding", admin::jbool(&policy, "ForceRemoteSourceTranscoding")),
    ]));
    groups.push(group(ui, "Remote control", vec![
        policy_toggle_row(s, ui, "admin/user/control-others", "Remote control other users", "Can control other people's playback sessions.", uid, "EnableRemoteControlOfOtherUsers", admin::jbool(&policy, "EnableRemoteControlOfOtherUsers")),
        policy_toggle_row(s, ui, "admin/user/shared-device", "Shared device control", "Can control playback on shared devices.", uid, "EnableSharedDeviceControl", admin::jbool(&policy, "EnableSharedDeviceControl")),
    ]));
    let mut dl_rows = vec![
        policy_toggle_row(s, ui, "admin/user/downloading", "Allow content downloading", "The user can download media for offline viewing.", uid, "EnableContentDownloading", admin::jbool(&policy, "EnableContentDownloading")),
        policy_toggle_row(s, ui, "admin/user/deletion", "Allow content deletion", "The user can delete media from the server.", uid, "EnableContentDeletion", admin::jbool(&policy, "EnableContentDeletion")),
    ];
    if !admin::jbool(&policy, "EnableContentDeletion") {
        let list = admin::jstrs(&policy, "EnableContentDeletionFromFolders");
        for (i, (id, name)) in folders.iter().enumerate() {
            let on = list.iter().any(|x| x == id);
            let uid2 = uid.to_string(); let id2 = id.clone();
            dl_rows.push(check_row(ui, format!("admin/user/delete-folder/{i}"), &format!("Allow deletion in {name}"), on, move |s, tx| {
                admin::toggle_policy_list_item(s, &uid2, "EnableContentDeletionFromFolders", &id2, !on);
                tx.animated();
            }));
        }
    }
    groups.push(group(ui, "Downloads and deletion", dl_rows));
    groups.push(group(ui, "Live TV", vec![
        policy_toggle_row(s, ui, "admin/user/livetv-access", "Allow Live TV access", "Can watch live TV and recordings.", uid, "EnableLiveTvAccess", admin::jbool(&policy, "EnableLiveTvAccess")),
        policy_toggle_row(s, ui, "admin/user/livetv-manage", "Allow Live TV management", "Can manage tuners, guide and recordings.", uid, "EnableLiveTvManagement", admin::jbool(&policy, "EnableLiveTvManagement")),
    ]));
    col().w_full().gap(20.0).children(groups)
}

fn media_folders(data: &Value) -> Vec<(String, String)> {
    let folders = admin::root(data, "folders");
    let items = folders.get("Items").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut out: Vec<(String, String)> = items.into_iter().map(|f| (admin::jstr(&f, "Id"), admin::jstr(&f, "Name"))).collect();
    if out.is_empty() {
        let vf = admin::root(data, "virtual_folders");
        out = vf.as_array().cloned().unwrap_or_default().into_iter().map(|f| {
            let id = {
                let i = admin::jstr(&f, "ItemId");
                if i.is_empty() { admin::jstr(&f, "Name") } else { i }
            };
            (id, admin::jstr(&f, "Name"))
        }).collect();
    }
    out
}

fn channels_list(data: &Value) -> Vec<(String, String)> {
    let ch = admin::root(data, "channels");
    ch.get("Items").and_then(Value::as_array).cloned().unwrap_or_default().into_iter().map(|c| (admin::jstr(&c, "Id"), admin::jstr(&c, "Name"))).collect()
}

fn devices_list(data: &Value) -> Vec<(String, String)> {
    let devices = admin::root(data, "devices");
    devices.get("Items").and_then(Value::as_array).cloned().unwrap_or_default().into_iter().map(|d| {
        let id = admin::jstr(&d, "Id");
        let custom = admin::jstr(&d, "CustomName");
        let name = if custom.is_empty() { admin::jstr(&d, "Name") } else { custom };
        (id, name)
    }).collect()
}

fn user_parental_tab(s: &State, ui: &Ui, uid: &str, user: &Value, data: &Value) -> El {
    let policy = user.get("Policy").cloned().unwrap_or(Value::Null);
    let mut groups = Vec::new();
    // Parental ratings grouped by score/subscore like jellyfin-web.
    let ratings = admin::root(data, "ratings");
    let mut rating_opts: Vec<(String, String)> = Vec::new();
    let mut seen: Vec<(Option<i64>, Option<i64>)> = Vec::new();
    let mut entries: Vec<(Option<i64>, Option<i64>, String)> = Vec::new();
    if let Some(arr) = ratings.as_array() {
        for r in arr {
            let score = r.get("RatingScore").and_then(|x| x.get("score")).and_then(Value::as_i64);
            let sub = r.get("RatingScore").and_then(|x| x.get("subScore")).and_then(Value::as_i64);
            let name = admin::jstr(r, "Name");
            if let Some(pos) = seen.iter().position(|(s, ss)| *s == score && *ss == sub) {
                entries[pos].2.push('/');
                entries[pos].2.push_str(&name);
            } else {
                seen.push((score, sub));
                entries.push((score, sub, name));
            }
        }
    }
    for (score, _sub, name) in entries {
        let value = match score { Some(s) => s.to_string(), None => String::new() };
        rating_opts.push((value, name));
    }
    if rating_opts.is_empty() { rating_opts.push(("".into(), "Unrated".into())); }
    let current_rating = policy.get("MaxParentalRating").and_then(Value::as_i64).map(|n| n.to_string()).unwrap_or_default();
    // Find matching option
    let current_val = if policy.get("MaxParentalRating").is_none_or(Value::is_null) { String::new() } else {
        rating_opts.iter().find(|(v, _)| !v.is_empty() && v.parse::<i64>().ok() == Some(admin::jnum(&policy, "MaxParentalRating"))).map(|(v,_)| v.clone()).unwrap_or(current_rating)
    };
    groups.push(group(ui, "Parental control", vec![
        admin::policy_select_row(s, ui, "admin/user/max-rating", "Maximum parental rating", "Content above this rating is hidden.", uid, "MaxParentalRating", rating_opts, &current_val),
    ]));
    let blocked = admin::jstrs(&policy, "BlockUnratedItems");
    let mut unrated_rows = Vec::new();
    for (i, (label, value)) in [("Movies", "Movie"), ("Shows", "Series"), ("Music", "Music"), ("Books", "Book"), ("Trailers", "Trailer")].into_iter().enumerate() {
        let on = blocked.iter().any(|x| x == value);
        let uid2 = uid.to_string();
        unrated_rows.push(check_row(ui, format!("admin/user/unrated/{i}"), label, on, move |s, tx| {
            admin::toggle_policy_list_item(s, &uid2, "BlockUnratedItems", value, !on);
            tx.animated();
        }));
    }
    if let Some(e) = s.admin.error(&format!("row/policy::{}::BlockUnratedItems", uid)) {
        unrated_rows.push(admin::error_text(ui, "admin/user/unrated-error", e));
    }
    groups.push(group(ui, "Block items with no rating", unrated_rows));
    let mut tag_groups = Vec::new();
    tag_groups.extend(policy_list_editor(s, ui, "admin/user/blocked-tags", "Block content with tags", "Hide items carrying any of these tags.", uid, "BlockedTags", &admin::jstrs(&policy, "BlockedTags"), &format!("tag-blocked-{uid}"), "Add tag"));
    groups.push(group(ui, "Blocked tags", tag_groups));
    let mut allowed_groups = Vec::new();
    allowed_groups.extend(policy_list_editor(s, ui, "admin/user/allowed-tags", "Allow content with tags", "Show items carrying these tags even if another rule would hide them.", uid, "AllowedTags", &admin::jstrs(&policy, "AllowedTags"), &format!("tag-allowed-{uid}"), "Add tag"));
    groups.push(group(ui, "Allowed tags", allowed_groups));

    // Access schedule
    let schedules = policy.get("AccessSchedules").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut sched_rows = Vec::new();
    for (i, sc) in schedules.iter().enumerate() {
        let day = admin::jstr(sc, "DayOfWeek");
        let start = sc.get("StartHour").and_then(Value::as_f64).unwrap_or(0.0);
        let end = sc.get("EndHour").and_then(Value::as_f64).unwrap_or(0.0);
        let detail = format!("{} · {:02}:{:02}–{:02}:{:02}", day, start.floor() as i64, ((start.fract() * 60.0).round() as i64).rem_euclid(60), end.floor() as i64, ((end.fract() * 60.0).round() as i64).rem_euclid(60));
        let uid2 = uid.to_string();
        let remove = settings::action_link(ui, format!("admin/user/schedule/{i}/remove"), "Remove", ui.danger(), move |s, tx| {
            admin::open_confirm(s, ConfirmTarget::RemoveSchedule { user: uid2.clone(), index: i }, tx);
        });
        sched_rows.push(admin::field_row(ui, format!("admin/user/schedule/{i}"), "Access window", &detail, Some(remove), None));
    }
    if schedules.is_empty() {
        sched_rows.push(card_note(ui, "admin/user/schedule/none", "No access schedule. The user can sign in at any time."));
    }
    if !admin::jbool(&policy, "IsAdministrator") {
        let day_opts = vec![
            ("Everyday".to_string(), "Everyday".to_string()), ("Weekday".to_string(), "Weekday".to_string()),
            ("Weekend".to_string(), "Weekend".to_string()), ("Monday".to_string(), "Monday".to_string()),
            ("Tuesday".to_string(), "Tuesday".to_string()), ("Wednesday".to_string(), "Wednesday".to_string()),
            ("Thursday".to_string(), "Thursday".to_string()), ("Friday".to_string(), "Friday".to_string()),
            ("Saturday".to_string(), "Saturday".to_string()), ("Sunday".to_string(), "Sunday".to_string()),
        ];
        let selected_day = s.admin.input("schedule-day").text.clone();
        let day_val = if selected_day.is_empty() { "Everyday".to_string() } else { selected_day };
        let day_label = day_opts.iter().find(|(v,_)| *v == day_val).map(|(_,l)| l.clone()).unwrap_or_else(|| day_val.clone());
        let enc = format!("schedday\u{1f}{}", uid);
        let items = day_opts.iter().map(|(v, l)| popover::Item::new(admin::pick_id_pub(|| enc.clone(), v), l.clone()).checked(*v == day_val)).collect();
        let day_select = admin::select_el(ui, "admin/user/schedule/day", "Day", day_label, items);
        let start_field = admin::edit_input(s, ui, "schedule-start", "Start hour (0–24)");
        let end_field = admin::edit_input(s, ui, "schedule-end", "End hour (0–24)");
        let uid2 = uid.to_string();
        let window = schedules.clone();
        let add = settings::action_link(ui, "admin/user/schedule/add", "Add window", ui.accent(), move |s, tx| {
            let raw_day = s.admin.input("schedule-day").text.clone();
            let day = if raw_day.is_empty() { "Everyday".to_string() } else { raw_day };
            let st = s.admin.input("schedule-start").text.trim().parse::<f64>().unwrap_or(-1.0);
            let en = s.admin.input("schedule-end").text.trim().parse::<f64>().unwrap_or(-1.0);
            if !(0.0..=24.0).contains(&st) || !(0.0..=24.0).contains(&en) {
                s.admin.errors.insert("row/schedule-add".into(), "Enter hours between 0 and 24.".into());
                tx.animated();
                return;
            }
            let mut next = window.clone();
            next.push(json!({"UserId": uid2, "DayOfWeek": day, "StartHour": st, "EndHour": en}));
            admin::apply_policy_schedules(s, &uid2, json!(next));
            s.admin.clear_form("schedule-start");
            s.admin.clear_form("schedule-end");
            s.admin.errors.remove("row/schedule-add");
            tx.animated();
        });
        sched_rows.push(row().w_full().px(settings::CARD_PX).pb(12.0).gap(8.0).items_center()
            .child(day_select).child(start_field).child(end_field).child(add));
        if let Some(e) = s.admin.error("row/schedule-add") { sched_rows.push(admin::error_text(ui, "admin/user/schedule/err", e)); }
    }
    if let Some(e) = s.admin.error(&format!("row/policy::{}::AccessSchedules", uid)) {
        sched_rows.push(admin::error_text(ui, "admin/user/schedule/server-err", e));
    }
    groups.push(group(ui, "Access schedule", sched_rows));
    col().w_full().gap(20.0).children(groups)
}

fn user_password_tab(s: &State, ui: &Ui, uid: &str, _user: &Value) -> El {
    let new_field = simple_input(s, ui, &format!("pw-new-{uid}"), "New password").secure();
    let confirm_field = simple_input(s, ui, &format!("pw-confirm-{uid}"), "Confirm password").secure();
    let reset = settings::action_link(ui, "admin/user/password/reset", "Reset password", ui.danger(), {
        let uid = uid.to_string();
        move |s: &mut State, tx: &mut Tx| {
            let pw = s.admin.input(&format!("pw-new-{uid}")).text.clone();
            let confirm = s.admin.input(&format!("pw-confirm-{uid}")).text.clone();
            if pw.is_empty() {
                s.admin.errors.insert("row/user-password".into(), "Enter a new password.".into());
                tx.animated();
                return;
            }
            if pw != confirm {
                s.admin.errors.insert("row/user-password".into(), "The two passwords don't match.".into());
                tx.animated();
                return;
            }
            let uid2 = uid.clone();
            let uid3 = uid.clone();
            admin::mutate(s, &format!("pw-{uid}"), "row/user-password", move |session| {
                admin::send(session, "POST", &format!("/Users/Password?userId={}", admin::urlencode(&uid2)), Some(&json!({"NewPw": pw})))
            }, move |s, r| {
                if r.is_ok() {
                    s.admin.set_input(&format!("pw-new-{uid3}"), "");
                    s.admin.set_input(&format!("pw-confirm-{uid3}"), "");
                    s.admin.status = Some("Password updated.".into());
                    admin::ensure_user_public(s, &uid3);
                }
            });
            tx.animated();
        }
    });
    let controls = row().gap(12.0).items_center().child(reset);
    group(ui, "Reset password", vec![
        admin::field_row(ui, "admin/user/password/new", "New password", "Set a new password for this user.", Some(new_field), None),
        admin::field_row(ui, "admin/user/password/confirm", "Confirm password", "", Some(confirm_field), None),
        admin::field_row(ui, "admin/user/password/action", "", "", Some(controls), s.admin.error("row/user-password")),
    ])
}

fn user_prefs_view(s: &State, ui: &Ui, uid: &str, user: &Value) -> El {
    let config = user.get("Configuration").cloned().unwrap_or(Value::Null);
    let mut groups = Vec::new();
    groups.push(group(ui, "Playback", vec![
        policy_config_toggle(ui, s, uid, &config, "Play default audio track", "Ignore language preferences and play the default track.", "PlayDefaultAudioTrack"),
        policy_config_toggle(ui, s, uid, &config, "Remember audio selections", "Per-item audio track choices.", "RememberAudioSelections"),
        policy_config_toggle(ui, s, uid, &config, "Remember subtitle selections", "Per-item subtitle choices.", "RememberSubtitleSelections"),
        policy_config_toggle(ui, s, uid, &config, "Play next episode automatically", "Start the next episode when one finishes.", "EnableNextEpisodeAutoPlay"),
    ]));
    let subtitle_mode = admin::jstr(&config, "SubtitleMode");
    groups.push(group(ui, "Subtitles", vec![
        policy_config_select(ui, s, uid, "Subtitle mode", "Default subtitle behaviour.", "SubtitleMode",
            vec![("Default".into(), "Default".into()), ("Smart".into(), "Smart".into()), ("Always".into(), "Always play".into()), ("OnlyForced".into(), "Only forced".into()), ("None".into(), "None".into())], &subtitle_mode),
    ]));
    groups.push(group(ui, "Home screen", vec![
        policy_config_toggle(ui, s, uid, &config, "Hide watched content from Latest", "Keep watched items out of Recently Added.", "HidePlayedInLatest"),
        policy_config_toggle(ui, s, uid, &config, "Display missing episodes", "Show episodes that haven't aired or are missing.", "DisplayMissingEpisodes"),
        policy_config_toggle(ui, s, uid, &config, "Display collections view", "Show collections in the library menu.", "DisplayCollectionsView"),
    ]));
    col().w_full().gap(20.0).children(groups)
}

fn policy_config_toggle(ui: &Ui, s: &State, uid: &str, config: &Value, title: &str, detail: &str, field: &'static str) -> El {
    let on = admin::jbool(config, field);
    let uid2 = uid.to_string();
    admin::toggle_setting(s, ui, format!("admin/user/config/{field}"), title, detail, on, move |s, v| {
        admin::apply_user_config(s, &uid2, field, json!(v));
    })
}

fn policy_config_select(ui: &Ui, s: &State, uid: &str, title: &str, detail: &str, field: &'static str, options: Vec<(String, String)>, current: &str) -> El {
    let key = format!("admin/user/config/{field}");
    let current_label = options.iter().find(|(v, _)| v == current).map(|(_, l)| l.clone()).or_else(|| options.first().map(|(_, l)| l.clone())).unwrap_or_else(|| current.to_string());
    let current_val = if current.is_empty() { options.first().map(|(v,_)| v.clone()).unwrap_or_default() } else { current.to_string() };
    let enc = format!("userconfig\u{1f}{}\u{1f}{}", uid, field);
    let items = options.iter().map(|(v, l)| popover::Item::new(admin::pick_id_pub(|| enc.clone(), v), l.clone()).checked(*v == current_val)).collect();
    let control = admin::select_el(ui, format!("{key}/select"), title, current_label, items);
    admin::field_row(ui, key, title, detail, Some(control), s.admin.error(&format!("row/admin/user/config/{field}")))
}

// ── Libraries ───────────────────────────────────────────────────────────────────────

fn libraries_page(s: &State, ui: &Ui) -> El {
    let page = AdminPage::Libraries;
    if let Some(lib) = s.admin.library_detail.clone() {
        return library_detail_page(s, ui, page, &lib);
    }
    let tabs = select_tabs(s, ui, page, &["Libraries", "Display", "Metadata", "NFO"], &[]);
    let tab = s.admin.tab(page);
    let content = match tab {
        0 => libraries_list_tab(s, ui, page),
        1 => libraries_display_tab(s, ui, page),
        2 => libraries_metadata_tab(s, ui, page),
        _ => libraries_nfo_tab(s, ui, page),
    };
    col().key("admin/libraries/page").w_full().gap(28.0).child(tabs)
        .child(crate::segmented::swipe_page(ui, "admin/libraries/swipe",
            format!("admin/libraries/tab/{tab}"), s.admin.tab_dir(page), content))
}

fn libraries_list_tab(s: &State, ui: &Ui, page: AdminPage) -> El {
    let folders = admin::page_root(s, page, "folders");
    let mut rows = Vec::new();
    if let Some(arr) = folders.as_array() {
        for (i, f) in arr.iter().enumerate() {
            let name = admin::jstr(f, "Name");
            let id = admin::jstr(f, "ItemId");
            let id_use = if id.is_empty() { name.clone() } else { id.clone() };
            let collection = admin::jstr(f, "CollectionType");
            let kind = match collection.as_str() {
                "movies" => "Movies", "tvshows" => "Shows", "music" => "Music", "musicvideos" => "Music videos",
                "homevideos" => "Home videos", "boxsets" => "Box sets", "books" => "Books", "mixed" => "Mixed",
                _ => "Mixed",
            };
            let locs = admin::jstrs(f, "Locations");
            let status = {
                let s = admin::jstr(f, "RefreshStatus");
                if s.is_empty() { "Idle".into() } else { s }
            };
            let detail = format!("{kind} · {} · {status}", if locs.is_empty() { "No folders".into() } else { locs.join(", ") });
            let id2 = id_use.clone(); let name2 = name.clone();
            let options = settings::action_link(ui, format!("admin/libraries/{i}/options"), "Options", ui.accent(), move |s, tx| {
                s.admin.library_detail = Some(id2.clone());
                s.admin.errors.clear();
                admin::prepare_public(s, AdminPage::Libraries);
                admin::ensure_page_reload(s, AdminPage::Libraries);
                tx.focus_when_shown("admin/libraries/back", false);
                tx.instant();
            });
            let id3 = id_use.clone();
            let scan = settings::action_link(ui, format!("admin/libraries/{i}/scan"), "Scan", ui.accent(), move |s, tx| {
                let id = id3.clone();
                admin::mutate(s, &format!("scan-{id}"), "page/libraries",
                    move |session| admin::send(session, "POST", &format!("/Items/{}/Refresh?metadataRefreshMode=Default&imageRefreshMode=Default", admin::urlencode(&id)), None),
                    |s, r| { if r.is_ok() { s.admin.status = Some("Library scan started.".into()); admin::ensure_page_reload(s, AdminPage::Libraries); } });
                let _ = name2;
                tx.animated();
            });
            let name3 = name.clone();
            let remove = settings::action_link(ui, format!("admin/libraries/{i}/remove"), "Remove", ui.danger(), move |s, tx| {
                admin::open_confirm(s, ConfirmTarget::DeleteLibrary { name: name3.clone() }, tx);
            });
            let controls = row().gap(12.0).items_center().child(options).child(scan).child(remove);
            rows.push(admin::field_row(ui, format!("admin/libraries/{i}"), &name, &detail, Some(controls), None));
        }
    }
    if rows.is_empty() { rows.push(card_note(ui, "admin/libraries/empty", "No libraries on this server.")); }
    let scan_all = settings::action_link(ui, "admin/libraries/scan-all", "Scan all libraries", ui.accent(), |s, tx| {
        admin::mutate(s, "scan-all", "page/libraries", |session| admin::send(session, "POST", "/Library/Refresh", None),
            |s, r| { if r.is_ok() { s.admin.status = Some("Scan started for all libraries.".into()); admin::ensure_page_reload(s, AdminPage::Libraries); } });
        tx.animated();
    });
    rows.push(row().w_full().px(settings::CARD_PX).py(12.0).justify_end().child(scan_all));
    if let Some(e) = s.admin.error("page/libraries") { rows.push(admin::error_text(ui, "admin/libraries/page-error", e)); }
    rows.push(card_note(ui, "admin/libraries/deferred", "Adding libraries and editing folder paths isn't available yet. Server folders are shown read-only."));
    group(ui, "Libraries", rows)
}

fn library_detail_page(s: &State, ui: &Ui, page: AdminPage, lib_id: &str) -> El {
    let folders = admin::page_root(s, page, "folders");
    let folder = folders.as_array().and_then(|a| a.iter().find(|f| admin::jstr(f, "ItemId") == lib_id || admin::jstr(f, "Name") == lib_id));
    let Some(folder) = folder else {
        return col().w_full().gap(12.0)
            .child(back_link(ui, "admin/libraries/back", "← All libraries", |s, tx| { s.admin.library_detail = None; tx.instant(); }))
            .child(muted(ui, "admin/libraries/missing", "That library could not be found."));
    };
    let name = admin::jstr(folder, "Name");
    let lib_id = { let i = admin::jstr(folder, "ItemId"); if i.is_empty() { name.clone() } else { i } };
    let opts = folder.get("LibraryOptions").cloned().unwrap_or(Value::Null);
    let back = back_link(ui, "admin/libraries/back", "← All libraries", |s, tx| { s.admin.library_detail = None; tx.instant(); });
    let locs = admin::jstrs(folder, "Locations");
    let mut groups = Vec::new();
    let mut path_rows = Vec::new();
    if admin::editing(s, "library-rename") {
        let old_name = name.clone();
        path_rows.push(admin::display_edit(s, ui, "library-rename", "Library name", "The name shown for this library in Splice and other clients.", &name, false, false, move |s, v, _tx| {
            admin::end_edit(s);
            admin::apply_library_rename(s, old_name.clone(), v);
        }));
    } else {
        let name_edit = name.clone();
        let edit = settings::action_link(ui, "admin/library/rename-edit", "Rename", ui.accent(), move |s, tx| {
            admin::begin_edit(s, "library-rename", &name_edit, tx);
        });
        path_rows.push(admin::field_row(ui, "admin/library/name", "Library name", &name, Some(edit), None));
    }
    for (i, loc) in locs.iter().enumerate() {
        path_rows.push(admin::info_row(ui, format!("admin/library/path/{i}"), "Folder", &format!("{loc} · read-only in Splice")));
    }
    path_rows.push(card_note(ui, "admin/library/path-note", "Server folder paths are shown read-only in this version."));
    groups.push(group(ui, "Folders", path_rows));

    let mut general = Vec::new();
    for (title, detail, field) in [
        ("Enabled", "Include this library in scans and clients.", "Enabled"),
        ("Real-time monitor", "Watch folders for file changes.", "EnableRealtimeMonitor"),
        ("Photos", "Scan photos in this library.", "EnablePhotos"),
        ("Save local metadata", "Keep metadata alongside media files.", "SaveLocalMetadata"),
        ("Internet providers", "Look up metadata online.", "EnableInternetProviders"),
        ("Automatic series grouping", "Group episodes into series automatically.", "EnableAutomaticSeriesGrouping"),
        ("Embedded titles", "Read titles embedded in files.", "EnableEmbeddedTitles"),
        ("Embedded extras titles", "Read extras titles embedded in files.", "EnableEmbeddedExtrasTitles"),
        ("Embedded episode information", "Read episode numbers and season info from files.", "EnableEmbeddedEpisodeInfos"),
    ] {
        let on = admin::jbool(&opts, field);
        let id2 = lib_id.clone(); let name2 = name.clone();
        let tkey = format!("row/lib::{}::{}", lib_id, field);
        general.push(admin::toggle_setting(s, ui, tkey, title, detail, on, move |s, v| {
            admin::apply_libopt_bool(s, &id2, &name2, field, v);
        }));
    }
    let refresh_days = {
        let field = "AutomaticRefreshIntervalDays";
        let old = admin::jnum(&opts, field);
        let key = format!("row/lib::{}::{}", lib_id, field);
        let input_key = format!("lib-refresh-{lib_id}");
        let id2 = lib_id.clone(); let name2 = name.clone();
        let err = s.admin.error(&key);
        let field_key = format!("input/{input_key}");
        let edit = s.admin.input(&input_key);
        let ik = input_key.clone();
        let save_id = id2.clone(); let save_name = name2.clone();
        let field_el = text_input(edit, settings::CONTROL).key(field_key.clone()).label("Automatic refresh interval (days)")
            .placeholder("0 to disable", ui.t.text_secondary).color(ui.t.text)
            .on_edit(move |s: &mut State| s.admin.input_mut(&ik))
            .single_line().w(100.0).h(32.0).px(10.0).align_y(rune::Align::Center).radius(8.0)
            .fill(settings::select_fill(ui)).border(1.0, settings::select_border(ui));
        let save = settings::action_link(ui, format!("{field_key}/save"), "Save", ui.accent(), move |s, tx| {
            let raw = s.admin.input(&ik2_or(&input_key)).text.clone();
            if let Ok(n) = raw.trim().parse::<i64>() {
                admin::apply_libopt(s, LibTarget { lib_id: save_id.clone(), lib_name: save_name.clone(), field: "AutomaticRefreshIntervalDays" }, json!(n));
            }
            tx.animated();
        });
        let _ = old;
        let control = row().gap(8.0).items_center().child(field_el).child(save);
        admin::field_row(ui, key.clone(), "Automatic refresh interval", "Days between automatic metadata refreshes. 0 disables it.", Some(control), err)
    };
    general.push(refresh_days);
    groups.push(group(ui, "General", general));

    let mut chapter_rows = Vec::new();
    for (title, detail, field) in [
        ("Chapter image extraction", "Extract chapter thumbnails.", "EnableChapterImageExtraction"),
        ("Extract chapters during scan", "Run chapter extraction as part of library scans.", "ExtractChapterImagesDuringLibraryScan"),
        ("Trickplay image extraction", "Generate scrubbing previews.", "EnableTrickplayImageExtraction"),
        ("Extract trickplay during scan", "Generate previews during library scans.", "ExtractTrickplayImagesDuringLibraryScan"),
    ] {
        let on = admin::jbool(&opts, field);
        let id2 = lib_id.clone(); let name2 = name.clone();
        let tkey = format!("row/lib::{}::{}", lib_id, field);
        chapter_rows.push(admin::toggle_setting(s, ui, tkey, title, detail, on, move |s, v| {
            admin::apply_libopt_bool(s, &id2, &name2, field, v);
        }));
    }
    groups.push(group(ui, "Chapters and trickplay", chapter_rows));

    let mut meta_rows = Vec::new();
    let log = loc_options(s, page);
    let countries = country_options(s, page);
    let cur_lang = admin::jstr(&opts, "PreferredMetadataLanguage");
    let cur_country = admin::jstr(&opts, "MetadataCountryCode");
    meta_rows.push(admin::lib_select_row(s, ui, "admin/library/lang", "Metadata language", "Preferred language for metadata lookups.", &lib_id, &name, "PreferredMetadataLanguage", log, &cur_lang));
    meta_rows.push(admin::lib_select_row(s, ui, "admin/library/country", "Metadata country", "Preferred country for ratings and metadata.", &lib_id, &name, "MetadataCountryCode", countries, &cur_country));
    let season_zero_input = format!("lib-season-zero-{lib_id}");
    // seed from current value
    let season_zero_field = "SeasonZeroDisplayName";
    let sz_key = format!("row/lib::{}::{}", lib_id, season_zero_field);
    let season_val = admin::jstr(&opts, season_zero_field);
    let sz_field = admin::edit_input_seeded(s, ui, &season_zero_input, &season_val, "Season zero name");
    let id2 = lib_id.clone(); let name2 = name.clone(); let ik = season_zero_input.clone();
    let save = settings::action_link(ui, format!("admin/library/season-zero/save"), "Save", ui.accent(), move |s, tx| {
        let raw = s.admin.input(&ik).text.clone();
        admin::apply_libopt(s, LibTarget { lib_id: id2.clone(), lib_name: name2.clone(), field: "SeasonZeroDisplayName" }, json!(raw));
        tx.animated();
    });
    meta_rows.push(admin::field_row(ui, sz_key, "Season zero name", "Name shown for specials.", Some(row().gap(8.0).items_center().child(sz_field).child(save)), s.admin.error(&format!("row/lib::{}::SeasonZeroDisplayName", lib_id))));
    let embedded = admin::jstr(&opts, "AllowEmbeddedSubtitles");
    meta_rows.push(admin::lib_select_row(s, ui, "admin/library/embedded-subs", "Allow embedded subtitles", "Which embedded subtitle kinds are allowed.", &lib_id, &name, "AllowEmbeddedSubtitles",
        vec![("AllowAll".into(), "Allow all".into()), ("AllowText".into(), "Text only".into()), ("AllowImage".into(), "Image only".into()), ("AllowNone".into(), "None".into())], if embedded.is_empty() { "AllowAll" } else { embedded.as_str() }));
    for (title, detail, field) in [
        ("Save subtitles with media", "Keep downloaded subtitles beside media files.", "SaveSubtitlesWithMedia"),
        ("Save lyrics with media", "Keep lyrics beside media files.", "SaveLyricsWithMedia"),
        ("Save trickplay with media", "Keep trickplay images beside media files.", "SaveTrickplayWithMedia"),
        ("Require perfect subtitle match", "Only download subtitles that match the video exactly.", "RequirePerfectSubtitleMatch"),
        ("Skip subtitles if embedded present", "Don't download subtitles when the file already has some.", "SkipSubtitlesIfEmbeddedSubtitlesPresent"),
        ("Skip subtitles if audio matches", "Don't download subtitles when the audio language matches.", "SkipSubtitlesIfAudioTrackMatches"),
        ("Automatically add to collection", "Add new items to a matching collection.", "AutomaticallyAddToCollection"),
        ("Prefer nonstandard artist tags", "Read artist tags from nonstandard fields.", "PreferNonstandardArtistsTag"),
        ("Use custom tag delimiters", "Split tags on custom delimiters.", "UseCustomTagDelimiters"),
    ] {
        let on = admin::jbool(&opts, field);
        let id2 = lib_id.clone(); let name2 = name.clone();
        let tkey = format!("row/lib::{}::{}", lib_id, field);
        meta_rows.push(admin::toggle_setting(s, ui, tkey, title, detail, on, move |s, v| {
            admin::apply_libopt_bool(s, &id2, &name2, field, v);
        }));
    }
    for (title, detail, field, hint_text) in [
        ("Metadata savers", "Writers that can store metadata beside media.", "MetadataSavers", "Add metadata saver name"),
        ("Local metadata readers", "Order in which local metadata files are read.", "LocalMetadataReaderOrder", "Add reader name"),
        ("Subtitle fetchers", "Order of subtitle download providers.", "SubtitleFetcherOrder", "Add subtitle fetcher"),
        ("Lyric fetchers", "Order of lyric providers.", "LyricFetcherOrder", "Add lyric fetcher"),
        ("Media segment providers", "Order of intro/recap segment providers.", "MediaSegmentProviderOrder", "Add provider"),
    ] {
        let input_key = format!("lib-list-{lib_id}-{field}");
        let mut rows = Vec::new();
        let items = admin::jstrs(&opts, field);
        let id2 = lib_id.clone(); let name2 = name.clone();
        let target = LibTarget { lib_id: lib_id.clone(), lib_name: name.clone(), field };
        rows.extend(lib_list_editor(s, ui, &format!("admin/library/{field}"), title, detail, &items, &input_key, hint_text, target));
        meta_rows.extend(rows);
        let _ = id2; let _ = name2;
    }
    // Read-only summaries of type-specific options and download languages
    for (title, field) in [("Subtitle languages", "SubtitleDownloadLanguages"), ("Disabled metadata fetchers", "DisabledMetadataFetchers"), ("Disabled subtitle fetchers", "DisabledSubtitleFetchers")] {
        let items = admin::jstrs(&opts, field);
        if !items.is_empty() {
            meta_rows.push(admin::info_row(ui, format!("admin/library/ro/{field}"), title, &format!("{} · editing not available in this version", items.join(", "))));
        }
    }
    if let Some(types) = opts.get("TypeOptions").and_then(Value::as_array) {
        for (i, to) in types.iter().enumerate() {
            let ty = admin::jstr(to, "Type");
            let fetchers = admin::jstrs(to, "MetadataFetchers");
            let images = admin::jstrs(to, "ImageFetchers");
            let detail = format!("Metadata: {} · Images: {}", if fetchers.is_empty() { "none".to_string() } else { fetchers.join(", ") }, if images.is_empty() { "none".to_string() } else { images.join(", ") });
            meta_rows.push(admin::info_row(ui, format!("admin/library/type/{i}"), &format!("{ty} providers"), &format!("{detail} · read-only in this version")));
        }
    }
    groups.push(group(ui, "Metadata", meta_rows));
    col().w_full().gap(20.0).child(back).children(groups)
}

fn ik2_or(k: &str) -> String { k.to_string() }

fn lib_list_editor(
    s: &State, ui: &Ui, key: &str, title: &str, detail: &str, items: &[String], input_key: &str, hint_text: &str, target: LibTarget,
) -> Vec<El> {
    let mut rows = Vec::new();
    let err_key = target.error_key();
    rows.push(admin::field_row(ui, format!("{key}/head"), title, detail, None, s.admin.error(&err_key)));
    let field_key = format!("input/{input_key}");
    let ik = input_key.to_string();
    let edit = s.admin.input(input_key);
    let field_el = text_input(edit, settings::CONTROL).key(field_key).label(hint_text)
        .placeholder(hint_text, ui.t.text_secondary).color(ui.t.text)
        .on_edit(move |s: &mut State| s.admin.input_mut(&ik))
        .single_line().grow(1.0).h(32.0).px(10.0).align_y(rune::Align::Center).radius(8.0)
        .fill(settings::select_fill(ui)).border(1.0, settings::select_border(ui));
    let add_key = input_key.to_string();
    let target2 = target.clone();
    let items2 = items.to_vec();
    let add = settings::action_link(ui, format!("{key}/add"), "Add", ui.accent(), move |s, tx| {
        let v = s.admin.input(&add_key).text.trim().to_string();
        if v.is_empty() { return; }
        let mut next = items2.clone();
        if !next.iter().any(|x| x == &v) { next.push(v); }
        s.admin.clear_form(&add_key);
        admin::apply_libopt_list(s, &target2.lib_id, &target2.lib_name, target2.field, next);
        tx.animated();
    });
    rows.push(row().w_full().px(settings::CARD_PX).pb(12.0).gap(8.0).items_center().child(field_el).child(add));
    for (i, item) in items.iter().enumerate() {
        let item2 = item.clone();
        let target2 = target.clone();
        let list2 = items.to_vec();
        let remove = settings::action_link(ui, format!("{key}/remove/{i}"), "Remove", ui.danger(), move |s, tx| {
            let next: Vec<String> = list2.iter().filter(|x| *x != &item2).cloned().collect();
            admin::apply_libopt_list(s, &target2.lib_id, &target2.lib_name, target2.field, next);
            tx.animated();
        });
        rows.push(admin::field_row(ui, format!("{key}/item/{i}"), item, "", Some(remove), None));
    }
    rows
}

fn libraries_display_tab(s: &State, ui: &Ui, page: AdminPage) -> El {
    let cfg = admin::page_root(s, page, "config");
    let metadata = admin::page_root(s, page, "metadata");
    let t = |field| server_cfg_page(page, "config", field);
    let date_added = admin::jbool(metadata, "UseFileCreationTimeForDateAdded");
    let date_target = cfg_target(page, "metadata", "/System/Configuration/metadata", "/System/Configuration/metadata", "UseFileCreationTimeForDateAdded");
    let date_select = {
        let enc = format!("cfg\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}", page.key(), "metadata", date_target.get, date_target.post, date_target.field);
        let _ = enc;
        let current = if date_added { "true" } else { "false" };
        let items = vec![
            admin::cfg_select_item(ui, date_target, "true", "File creation time", current == "true"),
            admin::cfg_select_item(ui, date_target, "false", "Import time", current == "false"),
        ];
        let control = admin::select_el(ui, "admin/libraries/date-added/select", "Date added behaviour", if date_added { "File creation time" } else { "Import time" }.to_string(), items);
        admin::field_row(ui, "admin/libraries/date-added", "Date added behaviour", "Which timestamp becomes an item's date added.", Some(control), s.admin.error(&date_target.error_key()))
    };
    let mut rows = vec![date_select];
    for (title, detail, field) in [
        ("Special zero within seasons", "Show specials inside their season rather than a separate Specials group.", "DisplaySpecialsWithinSeasons"),
        ("Group movies into collections", "Combine movies in a series into a collection.", "EnableGroupingMoviesIntoCollections"),
        ("Group shows into collections", "Combine series in a franchise into a collection.", "EnableGroupingShowsIntoCollections"),
        ("Display folder view", "Show plain folders in the library menu.", "EnableFolderView"),
        ("External content in suggestions", "Include internet content in suggestions.", "EnableExternalContentInSuggestions"),
    ] {
        let on = admin::jbool(cfg, field);
        let target = t(field);
        rows.push(cfg_toggle_row(s, ui, &format!("admin/libraries/display/{field}"), title, detail, target, on));
    }
    group(ui, "Display", rows)
}

fn libraries_metadata_tab(s: &State, ui: &Ui, page: AdminPage) -> El {
    let cfg = admin::page_root(s, page, "config");
    let loc = loc_options(s, page);
    let countries = country_options(s, page);
    let lang_target = server_cfg_page(page, "config", "PreferredMetadataLanguage");
    let country_target = server_cfg_page(page, "config", "MetadataCountryCode");
    let resolution_target = server_cfg_page(page, "config", "ChapterImageResolution");
    let duration_target = server_cfg_page(page, "config", "DummyChapterDuration");
    let resolution = admin::jstr(cfg, "ChapterImageResolution");
    let mut rows = vec![
        admin::cfg_select_row(s, ui, "admin/libraries/meta-lang", "Preferred metadata language", "Preferred language for metadata lookups.", lang_target, loc, &admin::jstr(cfg, "PreferredMetadataLanguage")),
        admin::cfg_select_row(s, ui, "admin/libraries/meta-country", "Metadata country code", "Preferred country for ratings and metadata.", country_target, countries, &admin::jstr(cfg, "MetadataCountryCode")),
        admin::cfg_select_row(s, ui, "admin/libraries/chapter-resolution", "Chapter image resolution", "Size of extracted chapter thumbnails.", resolution_target,
            vec![("MatchSource".into(), "Match source".into()), ("P144".into(), "144p".into()), ("P240".into(), "240p".into()), ("P360".into(), "360p".into()), ("P480".into(), "480p".into()), ("P720".into(), "720p".into()), ("P1080".into(), "1080p".into())],
            if resolution.is_empty() { "MatchSource" } else { resolution.as_str() }),
        cfg_num_row(s, ui, "admin/libraries/dummy-chapter", "Dummy chapter duration", "Seconds between virtual chapters when none exist. 0 uses the default.", "libraries-dummy-chapter", duration_target),
    ];
    // seed input after snapshot loads
    let dummy = admin::jnum(cfg, "DummyChapterDuration");
    let _ = dummy;
    // Seed lazily on render path is handled by page prepare; use value here only if missing
    if !rows.is_empty() { let _ = &mut rows; }
    group(ui, "Metadata", rows)
}

fn libraries_nfo_tab(s: &State, ui: &Ui, page: AdminPage) -> El {
    let xbmc = admin::page_root(s, page, "xbmc");
    let users = admin::page_root(s, page, "users");
    let user_opts: Vec<(String, String)> = users.as_array().cloned().unwrap_or_default().into_iter().map(|u| (admin::jstr(&u, "Id"), admin::jstr(&u, "Name"))).collect();
    let user_target = cfg_target(page, "xbmc", "/System/Configuration/xbmcmetadata", "/System/Configuration/xbmcmetadata", "UserId");
    let current_user = admin::jstr(xbmc, "UserId");
    let mut rows = vec![
        admin::cfg_select_row(s, ui, "admin/libraries/nfo-user", "User whose NFO settings apply", "NFO options are stored with this user's preferences.", user_target, user_opts, &current_user),
    ];
    for (title, detail, field) in [
        ("Save image paths in NFO", "Write image URLs into NFO files.", "SaveImagePathsInNfo"),
        ("Enable path substitution", "Apply the server's path substitutions in NFO files.", "EnablePathSubstitution"),
        ("Duplicate extra thumbs", "Copy extra thumbnails into the extras folder.", "EnableExtraThumbsDuplication"),
    ] {
        let on = admin::jbool(xbmc, field);
        let target = cfg_target(page, "xbmc", "/System/Configuration/xbmcmetadata", "/System/Configuration/xbmcmetadata", field);
        rows.push(cfg_toggle_row(s, ui, &format!("admin/libraries/nfo/{field}"), title, detail, target, on));
    }
    group(ui, "NFO", rows)
}

// ── Playback & Transcoding ──────────────────────────────────────────────────────────

fn playback_page(s: &State, ui: &Ui) -> El {
    let page = AdminPage::Playback;
    let tabs = select_tabs(s, ui, page, &["Transcoding", "Resume", "Streaming", "Trickplay"], &[]);
    let tab = s.admin.tab(page);
    let content = match tab {
        0 => playback_transcoding_tab(s, ui, page),
        1 => playback_resume_tab(s, ui, page),
        2 => playback_streaming_tab(s, ui, page),
        _ => playback_trickplay_tab(s, ui, page),
    };
    col().key("admin/playback/page").w_full().gap(28.0).child(tabs)
        .child(crate::segmented::swipe_page(ui, "admin/playback/swipe",
            format!("admin/playback/tab/{tab}"), s.admin.tab_dir(page), content))
}

fn enc_t(field: &'static str) -> CfgTarget {
    cfg_target(AdminPage::Playback, "encoding", "/System/Configuration/encoding", "/System/Configuration/encoding", field)
}

fn playback_transcoding_tab(s: &State, ui: &Ui, page: AdminPage) -> El {
    let enc = admin::page_root(s, page, "encoding");
    let info = admin::snapshot(s, "system").unwrap_or(&admin::NULL);
    let hwa = {
        let v = admin::jstr(enc, "HardwareAccelerationType");
        if v.is_empty() { "none".to_string() } else { v }
    };
    let hwa_opts = vec![
        ("none".to_string(), "None".to_string()), ("videotoolbox".into(), "Apple VideoToolbox".into()),
        ("vaapi".into(), "VAAPI".into()), ("qsv".into(), "Intel Quick Sync".into()),
        ("nvenc".into(), "NVIDIA NVENC".into()), ("amf".into(), "AMD AMF".into()),
        ("rkmpp".into(), "Rockchip MPP".into()), ("v4l2m2m".into(), "V4L2 M2M".into()),
    ];
    let mut groups = Vec::new();
    groups.push(group(ui, "Hardware acceleration", vec![
        admin::cfg_select_row(s, ui, "admin/playback/hwa", "Hardware acceleration", "Encoder used for transcoding.", enc_t("HardwareAccelerationType"), hwa_opts, &hwa),
        cfg_toggle_row(s, ui, "admin/playback/hw-encode", "Enable hardware encoding", "Use the hardware encoder.", enc_t("EnableHardwareEncoding"), admin::jbool(enc, "EnableHardwareEncoding")),
        cfg_toggle_row(s, ui, "admin/playback/hevc", "Allow HEVC encoding", "Encode output as HEVC.", enc_t("AllowHevcEncoding"), admin::jbool(enc, "AllowHevcEncoding")),
        cfg_toggle_row(s, ui, "admin/playback/av1", "Allow AV1 encoding", "Encode output as AV1.", enc_t("AllowAv1Encoding"), admin::jbool(enc, "AllowAv1Encoding")),
        cfg_toggle_row(s, ui, "admin/playback/intel-h264", "Intel low-power H.264 encoder", "Use the low-power Quick Sync H.264 encoder.", enc_t("EnableIntelLowPowerH264HwEncoder"), admin::jbool(enc, "EnableIntelLowPowerH264HwEncoder")),
        cfg_toggle_row(s, ui, "admin/playback/intel-hevc", "Intel low-power HEVC encoder", "Use the low-power Quick Sync HEVC encoder.", enc_t("EnableIntelLowPowerHevcHwEncoder"), admin::jbool(enc, "EnableIntelLowPowerHevcHwEncoder")),
        cfg_toggle_row(s, ui, "admin/playback/nvdec", "Enhanced NVDEC decoder", "Use the newer NVDEC decoding path.", enc_t("EnableEnhancedNvdecDecoder"), admin::jbool(enc, "EnableEnhancedNvdecDecoder")),
        cfg_toggle_row(s, ui, "admin/playback/native-decoder", "Prefer system native decoder", "Prefer the operating system's decoder when available.", enc_t("PreferSystemNativeHwDecoder"), admin::jbool(enc, "PreferSystemNativeHwDecoder")),
    ]));
    let mut codec_rows = Vec::new();
    let codecs = ["h264", "hevc", "mpeg2video", "mpeg4", "vc1", "vp8", "vp9", "av1"];
    let selected = admin::jstrs(enc, "HardwareDecodingCodecs");
    for (i, codec) in codecs.iter().enumerate() {
        let on = selected.iter().any(|x| x.eq_ignore_ascii_case(codec));
        let list = selected.clone();
        let codec2 = codec.to_string();
        codec_rows.push(check_row(ui, format!("admin/playback/decoder/{i}"), codec, on, move |s, tx| {
            let mut next = list.clone();
            if on { next.retain(|x| !x.eq_ignore_ascii_case(&codec2)); } else { next.push(codec2.clone()); }
            admin::apply_cfg_list(s, enc_t("HardwareDecodingCodecs"), next);
            tx.animated();
        }));
    }
    groups.push(group(ui, "Hardware decoding", codec_rows));
    let vaapi = admin::jstr(enc, "VaapiDevice");
    let qsv = admin::jstr(enc, "QsvDevice");
    groups.push(group(ui, "Devices", vec![
        admin::info_row(ui, "admin/playback/vaapi", "VAAPI device", &format!("{} · read-only in Splice", if vaapi.is_empty() { "Not set" } else { vaapi.as_str() })),
        admin::info_row(ui, "admin/playback/qsv", "Quick Sync device", &format!("{} · read-only in Splice", if qsv.is_empty() { "Not set" } else { qsv.as_str() })),
    ]));
    let algo = { let v = admin::jstr(enc, "TonemappingAlgorithm"); if v.is_empty() { "bt2390".into() } else { v } };
    let mode = { let v = admin::jstr(enc, "TonemappingMode"); if v.is_empty() { "auto".into() } else { v } };
    let range = { let v = admin::jstr(enc, "TonemappingRange"); if v.is_empty() { "auto".into() } else { v } };
    groups.push(group(ui, "Tone mapping", vec![
        cfg_toggle_row(s, ui, "admin/playback/tonemap", "Enable tone mapping", "Map HDR video to SDR when transcoding.", enc_t("EnableTonemapping"), admin::jbool(enc, "EnableTonemapping")),
        cfg_toggle_row(s, ui, "admin/playback/tonemap-vt", "VideoToolbox tone mapping", "Use VideoToolbox on Apple hardware.", enc_t("EnableVideoToolboxTonemapping"), admin::jbool(enc, "EnableVideoToolboxTonemapping")),
        cfg_toggle_row(s, ui, "admin/playback/tonemap-vpp", "VPP tone mapping", "Use Intel VPP tone mapping.", enc_t("EnableVppTonemapping"), admin::jbool(enc, "EnableVppTonemapping")),
        admin::cfg_select_row(s, ui, "admin/playback/tonemap-algo", "Tone mapping algorithm", "Curve used to map brightness.", enc_t("TonemappingAlgorithm"),
            [("bt2390","BT.2390"),("hable","Hable"),("mobius","Mobius"),("reinhard","Reinhard"),("clip","Clip"),("linear","Linear"),("gamma","Gamma"),("none","None")].into_iter().map(|(a,b)| (a.to_string(), b.to_string())).collect(), &algo),
        admin::cfg_select_row(s, ui, "admin/playback/tonemap-mode", "Tone mapping mode", "Which luminance values are mapped.", enc_t("TonemappingMode"),
            [("auto","Auto"),("max","Max"),("rgb","RGB"),("lum","Luminance"),("itp","ITP")].into_iter().map(|(a,b)| (a.to_string(), b.to_string())).collect(), &mode),
        admin::cfg_select_row(s, ui, "admin/playback/tonemap-range", "Tone mapping range", "Output colour range.", enc_t("TonemappingRange"),
            [("auto","Auto"),("tv","TV (limited)"),("pc","PC (full)")].into_iter().map(|(a,b)| (a.to_string(), b.to_string())).collect(), &range),
        cfg_num_row(s, ui, "admin/playback/tonemap-peak", "Tone mapping peak", "Peak brightness target.", "playback-tonemap-peak", enc_t("TonemappingPeak")),
        cfg_num_row(s, ui, "admin/playback/tonemap-desat", "Tone mapping desaturation", "How much to desaturate bright colours.", "playback-tonemap-desat", enc_t("TonemappingDesat")),
        cfg_num_row(s, ui, "admin/playback/tonemap-param", "Tone mapping parameter", "Algorithm-specific parameter.", "playback-tonemap-param", enc_t("TonemappingParam")),
        cfg_num_row(s, ui, "admin/playback/vpp-brightness", "VPP brightness", "Intel VPP tone mapping brightness.", "playback-vpp-brightness", enc_t("VppTonemappingBrightness")),
        cfg_num_row(s, ui, "admin/playback/vpp-contrast", "VPP contrast", "Intel VPP tone mapping contrast.", "playback-vpp-contrast", enc_t("VppTonemappingContrast")),
    ]));
    let mut enc_rows = Vec::new();
    let preset = admin::jstr(enc, "EncoderPreset");
    enc_rows.push(admin::cfg_select_row(s, ui, "admin/playback/preset", "Encoder preset", "Speed versus quality for software encoding.", enc_t("EncoderPreset"),
        [("auto","Auto"),("ultrafast","Ultrafast"),("superfast","Superfast"),("veryfast","Veryfast"),("faster","Faster"),("fast","Fast"),("medium","Medium"),("slow","Slow"),("slower","Slower"),("veryslow","Veryslow")].into_iter().map(|(a,b)| (a.to_string(), b.to_string())).collect(),
        if preset.is_empty() { "auto" } else { preset.as_str() }));
    enc_rows.push(cfg_num_row(s, ui, "admin/playback/h264-crf", "H.264 CRF", "Quality for H.264 encoding (lower is better).", "playback-h264-crf", enc_t("H264Crf")));
    enc_rows.push(cfg_num_row(s, ui, "admin/playback/h265-crf", "H.265 CRF", "Quality for HEVC encoding (lower is better).", "playback-h265-crf", enc_t("H265Crf")));
    enc_rows.push(cfg_num_row(s, ui, "admin/playback/threads", "Encoding thread count", "-1 lets FFmpeg choose.", "playback-threads", enc_t("EncodingThreadCount")));
    enc_rows.push(cfg_num_row(s, ui, "admin/playback/muxing-queue", "Max muxing queue size", "Packets buffered while muxing.", "playback-muxing", enc_t("MaxMuxingQueueSize")));
    enc_rows.push(cfg_toggle_row(s, ui, "admin/playback/audio-vbr", "Enable audio VBR", "Use variable bitrate for encoded audio.", enc_t("EnableAudioVbr"), admin::jbool(enc, "EnableAudioVbr")));
    enc_rows.push(cfg_num_row(s, ui, "admin/playback/downmix-boost", "Downmix audio boost", "Volume boost when downmixing surround to stereo.", "playback-downmix-boost", enc_t("DownMixAudioBoost")));
    let downmix = admin::jstr(enc, "DownMixStereoAlgorithm");
    enc_rows.push(admin::cfg_select_row(s, ui, "admin/playback/downmix-algo", "Stereo downmix algorithm", "How surround channels fold into stereo.", enc_t("DownMixStereoAlgorithm"),
        [("Dave750","Dave750"),("NightmodeDialogue","Nightmode Dialogue"),("Rfc7845","RFC7845"),("Ac4","AC4"),("None","None")].into_iter().map(|(a,b)| (a.to_string(), b.to_string())).collect(),
        if downmix.is_empty() { "Dave750" } else { downmix.as_str() }));
    let hls_seek = admin::jstr(enc, "HlsAudioSeekStrategy");
    enc_rows.push(admin::cfg_select_row(s, ui, "admin/playback/hls-audio-seek", "HLS audio seek strategy", "How audio seeks are handled in HLS streams.", enc_t("HlsAudioSeekStrategy"),
        [("TrimCopiedAudio","Trim copied audio"),("TranscodeAudio","Transcode audio")].into_iter().map(|(a,b)| (a.to_string(), b.to_string())).collect(),
        if hls_seek.is_empty() { "TrimCopiedAudio" } else { hls_seek.as_str() }));
    enc_rows.push(cfg_toggle_row(s, ui, "admin/playback/throttle", "Enable throttling", "Transcode only as fast as playback needs.", enc_t("EnableThrottling"), admin::jbool(enc, "EnableThrottling")));
    enc_rows.push(cfg_num_row(s, ui, "admin/playback/throttle-delay", "Throttle delay", "Seconds before a transcode is throttled.", "playback-throttle-delay", enc_t("ThrottleDelaySeconds")));
    enc_rows.push(cfg_toggle_row(s, ui, "admin/playback/segment-deletion", "Enable segment deletion", "Remove old HLS segments as playback advances.", enc_t("EnableSegmentDeletion"), admin::jbool(enc, "EnableSegmentDeletion")));
    enc_rows.push(cfg_num_row(s, ui, "admin/playback/segment-keep", "Segment keep seconds", "How long old segments are kept.", "playback-segment-keep", enc_t("SegmentKeepSeconds")));
    let deint = { let v = admin::jstr(enc, "DeinterlaceMethod"); if v.is_empty() { "yadif".into() } else { v } };
    enc_rows.push(admin::cfg_select_row(s, ui, "admin/playback/deinterlace", "Deinterlace method", "Algorithm used for interlaced video.", enc_t("DeinterlaceMethod"),
        [("yadif","YADIF"),("bwdif","BWDIF")].into_iter().map(|(a,b)| (a.to_string(), b.to_string())).collect(), &deint));
    enc_rows.push(cfg_toggle_row(s, ui, "admin/playback/deinterlace-double", "Double deinterlace rate", "Output twice the frame rate when deinterlacing.", enc_t("DeinterlaceDoubleRate"), admin::jbool(enc, "DeinterlaceDoubleRate")));
    enc_rows.push(cfg_toggle_row(s, ui, "admin/playback/subs-extract", "Enable subtitle extraction", "Extract embedded subtitles so they can be streamed as text.", enc_t("EnableSubtitleExtraction"), admin::jbool(enc, "EnableSubtitleExtraction")));
    enc_rows.push(cfg_toggle_row(s, ui, "admin/playback/fallback-font", "Enable fallback font", "Use a fallback font for subtitles missing glyphs.", enc_t("EnableFallbackFont"), admin::jbool(enc, "EnableFallbackFont")));
    let fallback_path = admin::jstr(enc, "FallbackFontPath");
    enc_rows.push(admin::info_row(ui, "admin/playback/fallback-path", "Fallback font path", &format!("{} · read-only in Splice", if fallback_path.is_empty() { "Not set" } else { fallback_path.as_str() })));
    let ffmpeg = {
        let e = admin::jstr(enc, "EncoderAppPathDisplay");
        if e.is_empty() { admin::jstr(info, "EncoderLocation") } else { e }
    };
    let temp = {
        let t = admin::jstr(info, "TranscodingTempPath");
        if t.is_empty() { admin::jstr(enc, "TranscodingTempPath") } else { t }
    };
    enc_rows.push(admin::info_row(ui, "admin/playback/ffmpeg-path", "FFmpeg path", &format!("{} · read-only", if ffmpeg.is_empty() { "Server default" } else { ffmpeg.as_str() })));
    enc_rows.push(admin::info_row(ui, "admin/playback/temp-path", "Transcode temp path", &format!("{} · read-only", if temp.is_empty() { "Server default" } else { temp.as_str() })));
    let keyframes = admin::jstrs(enc, "AllowOnDemandMetadataBasedKeyframeExtractionForExtensions");
    enc_rows.push(admin::info_row(ui, "admin/playback/keyframe-ext", "On-demand keyframe extraction", &format!("{} · read-only", if keyframes.is_empty() { "None".into() } else { keyframes.join(", ") })));
    groups.push(group(ui, "Encoding", enc_rows));
    col().w_full().gap(20.0).children(groups)
}

fn playback_resume_tab(s: &State, ui: &Ui, page: AdminPage) -> El {
    let cfg = admin::page_root(s, page, "config");
    let t = |field| server_cfg_page(page, "config", field);
    let rows = vec![
        cfg_num_row(s, ui, "admin/playback/min-resume", "Minimum resume percentage", "Below this point playback restarts from the beginning.", "playback-min-resume", t("MinResumePct")),
        cfg_num_row(s, ui, "admin/playback/max-resume", "Maximum resume percentage", "Above this point items are marked as watched.", "playback-max-resume", t("MaxResumePct")),
        cfg_num_row(s, ui, "admin/playback/min-duration", "Minimum resume duration", "Seconds before progress is remembered.", "playback-min-duration", t("MinResumeDurationSeconds")),
        cfg_num_row(s, ui, "admin/playback/min-audio-resume", "Minimum audiobook resume percentage", "", "playback-min-audio-resume", t("MinAudiobookResume")),
        cfg_num_row(s, ui, "admin/playback/max-audio-resume", "Maximum audiobook resume percentage", "", "playback-max-audio-resume", t("MaxAudiobookResume")),
    ];
    let _ = cfg;
    group(ui, "Resume", rows)
}

fn playback_streaming_tab(s: &State, ui: &Ui, page: AdminPage) -> El {
    let cfg = admin::page_root(s, page, "config");
    let target = server_cfg_page(page, "config", "RemoteClientBitrateLimit");
    let current = admin::jnum(cfg, "RemoteClientBitrateLimit");
    let mbps = if current > 0 { format!("{}", current as f64 / 1_000_000.0) } else { "0".into() };
    let key = target.error_key();
    let field_key = format!("input/playback-remote-limit");
    let edit = s.admin.input("playback-remote-limit");
    let ik = "playback-remote-limit".to_string();
    let field_el = text_input(edit, settings::CONTROL).key(field_key.clone()).label("Remote client bitrate limit (Mbps)")
        .placeholder("0 for unlimited", ui.t.text_secondary).color(ui.t.text)
        .on_edit(move |s: &mut State| s.admin.input_mut(&ik))
        .single_line().w(140.0).h(32.0).px(10.0).align_y(rune::Align::Center).radius(8.0)
        .fill(settings::select_fill(ui)).border(1.0, settings::select_border(ui));
    let save = settings::action_link(ui, "admin/playback/remote-limit/save", "Save", ui.accent(), move |s, tx| {
        let raw = s.admin.input("playback-remote-limit").text.clone();
        let mbps = raw.trim().parse::<f64>().unwrap_or(-1.0);
        if mbps < 0.0 {
            s.admin.errors.insert("row/playback-remote-limit".into(), "Enter a number of Mbps (0 for unlimited).".into());
        } else {
            s.admin.errors.remove("row/playback-remote-limit");
            admin::apply_cfg_num(s, target, (mbps * 1_000_000.0).round() as i64);
        }
        tx.animated();
    });
    let control = row().gap(8.0).items_center().child(field_el).child(save);
    // seed input if absent
    let _ = mbps;
    group(ui, "Streaming", vec![
        admin::field_row(ui, key, "Remote client bitrate limit", "Upper limit in Mbps for clients outside the local network. 0 means no limit.", Some(control), s.admin.error("row/playback-remote-limit")),
    ])
}

fn playback_trickplay_tab(s: &State, ui: &Ui, page: AdminPage) -> El {
    let cfg = admin::page_root(s, page, "config");
    let tp = cfg.get("TrickplayOptions").cloned().unwrap_or(Value::Null);
    let t = |field| server_cfg_page(page, "config", field);
    let mut groups = Vec::new();
    groups.push(group(ui, "Trickplay", vec![
        cfg_toggle_row(s, ui, "admin/playback/tp-hw", "Enable hardware acceleration", "Use the GPU when generating previews.", t("TrickplayOptions.EnableHwAcceleration"), admin::jbool(&tp, "EnableHwAcceleration")),
        cfg_toggle_row(s, ui, "admin/playback/tp-hw-enc", "Enable hardware encoding", "Encode preview images on the GPU.", t("TrickplayOptions.EnableHwEncoding"), admin::jbool(&tp, "EnableHwEncoding")),
        cfg_toggle_row(s, ui, "admin/playback/tp-keyframes", "Keyframe-only extraction", "Only extract from keyframes.", t("TrickplayOptions.EnableKeyFrameOnlyExtraction"), admin::jbool(&tp, "EnableKeyFrameOnlyExtraction")),
    ]));
    let scan = admin::jstr(&tp, "ScanBehavior");
    let priority = admin::jstr(&tp, "ProcessPriority");
    let mut opts = vec![
        admin::cfg_select_row(s, ui, "admin/playback/tp-scan", "Scan behaviour", "Whether preview generation blocks library scans.", t("TrickplayOptions.ScanBehavior"),
            [("NonBlocking","Non-blocking"),("Blocking","Blocking")].into_iter().map(|(a,b)| (a.to_string(), b.to_string())).collect(), if scan.is_empty() { "NonBlocking" } else { scan.as_str() }),
        admin::cfg_select_row(s, ui, "admin/playback/tp-priority", "Process priority", "Priority of trickplay extraction.", t("TrickplayOptions.ProcessPriority"),
            [("Idle","Idle"),("BelowNormal","Below normal"),("Normal","Normal"),("AboveNormal","Above normal"),("High","High")].into_iter().map(|(a,b)| (a.to_string(), b.to_string())).collect(), if priority.is_empty() { "BelowNormal" } else { priority.as_str() }),
        cfg_num_row(s, ui, "admin/playback/tp-interval", "Image interval (ms)", "Time between preview frames.", "playback-tp-interval", t("TrickplayOptions.Interval")),
        cfg_num_row(s, ui, "admin/playback/tp-tile-w", "Tile width", "Thumbnails per sheet row.", "playback-tp-tile-w", t("TrickplayOptions.TileWidth")),
        cfg_num_row(s, ui, "admin/playback/tp-tile-h", "Tile height", "Thumbnail rows per sheet.", "playback-tp-tile-h", t("TrickplayOptions.TileHeight")),
        cfg_num_row(s, ui, "admin/playback/tp-qscale", "Qscale", "Quality scale (lower is better).", "playback-tp-qscale", t("TrickplayOptions.Qscale")),
        cfg_num_row(s, ui, "admin/playback/tp-jpeg", "JPEG quality", "Quality of preview images.", "playback-tp-jpeg", t("TrickplayOptions.JpegQuality")),
        cfg_num_row(s, ui, "admin/playback/tp-threads", "Process threads", "Worker threads for preview extraction.", "playback-tp-threads", t("TrickplayOptions.ProcessThreads")),
    ];
    let widths = admin::jarr(&tp, "WidthResolutions").iter().filter_map(Value::as_i64).map(|n| n.to_string()).collect::<Vec<_>>().join(", ");
    opts.push(admin::info_row(ui, "admin/playback/tp-widths", "Width resolutions", &format!("{} · read-only", if widths.is_empty() { "Default".into() } else { widths })));
    groups.push(group(ui, "Trickplay options", opts));
    col().w_full().gap(20.0).children(groups)
}

// ── Stubs for pages filled in below ─────────────────────────────────────────────────

pub fn content(s: &State, ui: &Ui, page: AdminPage) -> (String, String, Option<El>, El) {
    let (title, subtitle) = page_heading(s, page);
    let mut action: Option<El> = None;
    if let Some(notice) = admin::loading_or_error(ui, s, page) {
        let body = col().w_full().gap(16.0).child(notice);
        return (title, subtitle, action, body);
    }
    let body = match page {
        AdminPage::Overview => overview_page(s, ui),
        AdminPage::General => general_page(s, ui),
        AdminPage::Users => {
            if s.admin.users_detail.is_none() && !s.admin.adding_user {
                action = Some(settings::action_link(ui, "admin/users/add-open", "Add user", ui.accent(), |s, tx| {
                    s.admin.adding_user = true;
                    s.admin.seed_input("user-new-name", "");
                    s.admin.seed_input("user-new-password", "");
                    tx.focus_when_shown("input/user-new-name", false);
                    tx.animated();
                }));
            }
            users_page(s, ui)
        }
        AdminPage::Libraries => libraries_page(s, ui),
        AdminPage::Playback => playback_page(s, ui),
        AdminPage::Devices => crate::admin_pages_more::devices_page(s, ui),
        AdminPage::Plugins => {
            action = crate::admin_pages_more::plugins_action(s, ui);
            crate::admin_pages_more::plugins_page(s, ui)
        }
        AdminPage::Tasks => crate::admin_pages_more::tasks_page(s, ui),
        AdminPage::Networking => crate::admin_pages_more::networking_page(s, ui),
        AdminPage::ApiKeys => {
            action = crate::admin_pages_more::keys_action(s, ui);
            crate::admin_pages_more::keys_page(s, ui)
        }
        AdminPage::Backups => crate::admin_pages_more::backups_page(s, ui),
        AdminPage::Logs => crate::admin_pages_more::logs_page(s, ui),
        AdminPage::LiveTv => crate::admin_pages_more::livetv_page(s, ui),
    };
    let notices = admin::page_header_notices(s, ui);
    // Reduced motion: notices appear/disappear in place with their height changing at once.
    // The growth stack holds only the notices, so the page body below is not inside a growth
    // row (whose contents snap layout); its sub-pages' pill and height springs run normally.
    let spec = if ui.reduced {
        GrowthSpec { spring: rune::Spring::NONE, ..GrowthSpec::default() }
    } else { GrowthSpec::default() };
    let has_notices = !notices.is_empty();
    let mut stack = col().key("admin/notices").w_full().gap(12.0).growth(spec).children(notices);
    if has_notices { stack = stack.pb(12.0); }
    let body = col().key("admin/notices-body").w_full().child(stack).child(body.key("admin/page-body"));
    (title, subtitle, action, body)
}
