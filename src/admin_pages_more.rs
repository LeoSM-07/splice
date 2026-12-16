//! The remaining Server · Admin pages: Devices & Activity, Plugins, Scheduled Tasks, Networking,
//! API Keys, Backups, Logs and Live TV & DVR.

use crate::admin::{self, AdminError, AdminPage, CfgTarget, ConfirmTarget};
use crate::icons;
use crate::popover;
use crate::settings;
use crate::switch;
use crate::view::{FocusInset, Ui, SMALL};
use crate::State;
use rune::tok::TextStyle;
use rune::{El, Tx, col, el, icon, row, text, text_input};
use serde_json::{Value, json};

// ── Helpers ─────────────────────────────────────────────────────────────────────────

fn group(ui: &Ui, title: &str, rows: Vec<El>) -> El {
    settings::grouped(ui, title, rows, None)
}

fn card_note(ui: &Ui, key: impl Into<String>, msg: &str) -> El {
    row().key(key.into()).w_full().px(settings::CARD_PX).py(12.0)
        .child(text(msg.to_owned()).font(SMALL).color(ui.t.text_secondary).wrap().grow(1.0).shrink().min_w(0.0))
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

fn muted(ui: &Ui, key: impl Into<String>, msg: &str) -> El {
    text(msg.to_owned()).key(key.into()).font(SMALL).color(ui.t.text_secondary).wrap()
}

fn snapshot_or_empty(s: &State, page: AdminPage) -> Value {
    admin::snapshot(s, page.loader_key()).cloned().unwrap_or_else(|| json!({}))
}

fn target(page: AdminPage, snap: &'static str, get: &'static str, post: &'static str, field: &'static str) -> CfgTarget {
    CfgTarget { page, snap, get, post, field }
}

fn server_cfg(page: AdminPage, snap: &'static str, get: &'static str, post: &'static str, field: &'static str) -> CfgTarget {
    target(page, snap, get, post, field)
}

fn simple_input(s: &State, ui: &Ui, input_key: &str, placeholder: &str) -> El {
    let field_key = format!("input/{input_key}");
    let ik = input_key.to_string();
    let edit = s.admin.input(input_key);
    text_input(edit, settings::CONTROL).key(field_key).label(placeholder)
        .placeholder(placeholder, ui.t.text_secondary).color(ui.t.text)
        .on_edit(move |s: &mut State| s.admin.input_mut(&ik))
        .single_line().w(210.0).h(32.0).px(10.0).align_y(rune::Align::Center).radius(8.0)
        .fill(settings::select_fill(ui)).border(1.0, settings::select_border(ui))
}

fn tabs(s: &State, ui: &Ui, page: AdminPage, names: &[&str]) -> El {
    let active = s.admin.tab(page);
    admin::tab_row(ui, &format!("admin/{}", page.key()), names, active, move |s, i, tx| {
        if s.admin.tab(page) == i { return; }
        s.admin.set_tab(page, i);
        s.admin.errors.clear();
        tx.animated();
    })
}

fn cfg_toggle(s: &State, ui: &Ui, key: &str, title: &str, detail: &str, t: CfgTarget, on: bool) -> El {
    admin::toggle_setting(s, ui, key, title, detail, on, move |s, v| admin::apply_cfg_bool(s, t, v))
}

fn cfg_num(s: &State, ui: &Ui, title: &str, detail: &str, input_key: &str, t: CfgTarget) -> El {
    admin::number_row(s, ui, t.error_key(), title, detail, input_key.to_string(), move |s, n, _tx| {
        admin::apply_cfg_num(s, t, n);
    })
}

fn cfg_text(s: &State, ui: &Ui, title: &str, detail: &str, input_key: &str, t: CfgTarget, multiline: bool, secure: bool) -> El {
    admin::text_row(s, ui, t.error_key(), title, detail, input_key.to_string(), multiline, secure, move |s, v, _tx| {
        admin::apply_cfg_text(s, t, v);
    })
}

fn cfg_list_editor(
    s: &State, ui: &Ui, key: &str, title: &str, detail: &str, items: &[String], input_key: &str,
    hint: &str, t: CfgTarget,
) -> Vec<El> {
    let mut rows = Vec::new();
    let err = s.admin.error(&t.error_key());
    rows.push(admin::field_row(ui, format!("{key}/head"), title, detail, None, err));
    let field_key = format!("input/{input_key}");
    let ik = input_key.to_string();
    let edit = s.admin.input(input_key);
    let field_el = text_input(edit, settings::CONTROL).key(field_key).label(hint)
        .placeholder(hint, ui.t.text_secondary).color(ui.t.text)
        .on_edit(move |s: &mut State| s.admin.input_mut(&ik))
        .single_line().grow(1.0).h(32.0).px(10.0).align_y(rune::Align::Center).radius(8.0)
        .fill(settings::select_fill(ui)).border(1.0, settings::select_border(ui));
    let add_key = input_key.to_string();
    let t2 = t;
    let items2 = items.to_vec();
    let add = settings::action_link(ui, format!("{key}/add"), "Add", ui.accent(), move |s: &mut State, tx: &mut Tx| {
        let v = s.admin.input(&add_key).text.trim().to_string();
        if v.is_empty() { return; }
        let mut next = items2.clone();
        if !next.iter().any(|x| x == &v) { next.push(v); }
        s.admin.clear_form(&add_key);
        admin::apply_cfg_list(s, t2, next);
        tx.animated();
    });
    rows.push(row().w_full().px(settings::CARD_PX).pb(12.0).gap(8.0).items_center().child(field_el.grow(1.0)).child(add));
    for (i, item) in items.iter().enumerate() {
        let item2 = item.clone();
        let t2 = t;
        let list2 = items.to_vec();
        let remove = settings::action_link(ui, format!("{key}/remove/{i}"), "Remove", ui.danger(), move |s: &mut State, tx: &mut Tx| {
            let next: Vec<String> = list2.iter().filter(|x| *x != &item2).cloned().collect();
            admin::apply_cfg_list(s, t2, next);
            tx.animated();
        });
        rows.push(admin::field_row(ui, format!("{key}/item/{i}"), item, "", Some(remove), None));
    }
    rows
}

// ── Devices & Activity ──────────────────────────────────────────────────────────────

pub fn devices_page(s: &State, ui: &Ui) -> El {
    let page = AdminPage::Devices;
    let data = snapshot_or_empty(s, page);
    let tab = s.admin.tab(page);
    let t_row = tabs(s, ui, page, &["Devices", "Activity"]);
    let content = if tab == 0 { devices_tab(s, ui, &data) } else { activity_tab(s, ui, &data) };
    col().key("admin/devices/page").w_full().gap(28.0).child(t_row)
        .child(crate::segmented::swipe_page(ui, "admin/devices/swipe",
            format!("admin/devices/tab/{tab}"), s.admin.tab_dir(page), content))
}

fn devices_tab(s: &State, ui: &Ui, data: &Value) -> El {
    let devices = admin::root(data, "devices");
    let mut rows = Vec::new();
    if let Some(arr) = devices.get("Items").and_then(Value::as_array) {
        for (i, d) in arr.iter().enumerate() {
            let id = admin::jstr(d, "Id");
            let custom = admin::jstr(d, "CustomName");
            let name = if custom.is_empty() { admin::jstr(d, "Name") } else { custom.clone() };
            let app = admin::jstr(d, "AppName");
            let ver = admin::jstr(d, "AppVersion");
            let user = admin::jstr(d, "LastUserName");
            let last = admin::rel_time(&admin::jstr(d, "DateLastActivity"));
            let detail = format!("{} {} · {} · Last active {last}", if app.is_empty() { "Unknown app" } else { app.as_str() }, ver, if user.is_empty() { "Unknown user" } else { user.as_str() });
            let edit_key = format!("admin/devices/{i}");
            let row_key = format!("admin/devices/{i}");
            if admin::editing(s, &edit_key) {
                let id2 = id.clone();
                let err_key = format!("row/{row_key}");
                rows.push(admin::display_edit(s, ui, row_key, &name, &detail, &custom, false, false, move |s, v, _tx| {
                    let id = id2.clone();
                    admin::end_edit(s);
                    admin::mutate(s, &format!("device-name-{id}"), &err_key, move |session| {
                        let path = format!("/Devices/Options?id={}", admin::urlencode(&id));
                        let mut opts = admin::get(session, &path).unwrap_or_else(|_| json!({"DeviceId": id, "CustomName": ""}));
                        if !opts.is_object() { opts = json!({"DeviceId": id, "CustomName": ""}); }
                        opts["CustomName"] = json!(v);
                        admin::send(session, "POST", &path, Some(&opts))?;
                        Ok(Value::Null)
                    }, |s, r| { if r.is_ok() { admin::ensure_page_reload(s, AdminPage::Devices); } });
                }));
                continue;
            }
            let edit_key2 = edit_key.clone();
            let edit_btn = settings::action_link(ui, format!("admin/devices/{i}/edit"), "Edit name", ui.accent(), move |s, tx| {
                admin::begin_edit(s, &edit_key2, &custom, tx);
                tx.instant();
            });
            let id2 = id.clone();
            let name2 = name.clone();
            let del = settings::action_link(ui, format!("admin/devices/{i}/delete"), "Delete", ui.danger(), move |s, tx| {
                admin::open_confirm(s, ConfirmTarget::DeleteDevice { id: id2.clone(), name: name2.clone() }, tx);
            });
            let controls = row().gap(12.0).items_center().child(edit_btn).child(del);
            rows.push(admin::field_row(ui, format!("admin/devices/{i}"), &name, &detail, Some(controls), None));
        }
    }
    if rows.is_empty() { rows.push(card_note(ui, "admin/devices/empty", "No devices have connected yet.")); }
    else {
        let del_all = settings::action_link(ui, "admin/devices/delete-all", "Delete all devices", ui.danger(), |s, tx| {
            admin::open_confirm(s, ConfirmTarget::DeleteAllDevices, tx);
        });
        rows.push(row().w_full().px(settings::CARD_PX).py(12.0).justify_end().child(del_all));
    }
    if let Some(e) = s.admin.error("page/devices") { rows.push(admin::error_text(ui, "admin/devices/page-error", e)); }
    group(ui, "Devices", rows)
}

fn activity_tab(s: &State, ui: &Ui, data: &Value) -> El {
    let activity = admin::root(data, "activity");
    let items = activity.get("Items").and_then(Value::as_array).cloned().unwrap_or_default();
    let users = admin::root(data, "users");
    let users_arr = users.as_array().cloned().unwrap_or_default();
    let user_name = |id: &str| -> String {
        if id.is_empty() { return "System".into(); }
        users_arr.iter().find(|u| admin::jstr(u, "Id") == id).map(|u| admin::jstr(u, "Name")).unwrap_or_else(|| id.to_string())
    };
    let severity = s.admin.activity_severity.clone().unwrap_or_default();
    let severities = ["All", "Information", "Warning", "Error"];
    let active_filter = severities.iter().position(|label| {
        matches!((*label, severity.as_str()), ("All", "") | ("Information", "Information") | ("Warning", "Warning") | ("Error", "Error"))
    }).unwrap_or(0);
    let filter_row = row().key("admin/activity/filters").w_full().items_center()
        .child(admin::segmented_tabs(ui, "admin/activity/filter", "Severity", &severities, active_filter, move |s, i, tx| {
            let value = match i { 0 => "", 1 => "Information", 2 => "Warning", _ => "Error" };
            s.admin.activity_severity = if value.is_empty() { None } else { Some(value.to_string()) };
            s.admin.activity_page = 0;
            tx.animated();
        }));
    let filtered: Vec<Value> = items.into_iter().filter(|it| {
        severity.is_empty() || admin::jstr(it, "Severity").eq_ignore_ascii_case(&severity)
    }).collect();
    let per_page = 15usize;
    let total_pages = ((filtered.len() + per_page - 1) / per_page).max(1);
    let page_idx = s.admin.activity_page.min(total_pages - 1);
    let start = page_idx * per_page;
    let end = (start + per_page).min(filtered.len());
    let mut rows = Vec::new();
    for (i, it) in filtered.iter().enumerate().skip(start).take(end.saturating_sub(start)) {
        let name = admin::jstr(it, "Name");
        let overview = admin::jstr(it, "ShortOverview");
        let sev = admin::jstr(it, "Severity");
        let user = user_name(&admin::jstr(it, "UserId"));
        let detail = format!("{} · {} · {}{}", admin::short_date(&admin::jstr(it, "Date")), user, sev,
            if overview.is_empty() { String::new() } else { format!(" · {overview}") });
        rows.push(admin::info_row(ui, format!("admin/activity/{i}"), &name, &detail));
    }
    if rows.is_empty() { rows.push(card_note(ui, "admin/activity/empty", "No activity entries match.")); }
    let total = activity.get("TotalRecordCount").and_then(Value::as_u64).unwrap_or(filtered.len() as u64);
    let mut nav = row().w_full().px(settings::CARD_PX).py(12.0).gap(12.0).items_center();
    if page_idx > 0 {
        nav = nav.child(settings::action_link(ui, "admin/activity/prev", "Previous", ui.accent(), move |s, tx| {
            s.admin.activity_page = s.admin.activity_page.saturating_sub(1); tx.instant();
        }));
    }
    nav = nav.child(text(format!("Page {} of {} · latest {} of {total} entries", page_idx + 1, total_pages, filtered.len()))
        .key("admin/activity/page").font(SMALL).color(ui.t.text_secondary));
    if page_idx + 1 < total_pages {
        nav = nav.child(settings::action_link(ui, "admin/activity/next", "Next", ui.accent(), move |s, tx| {
            s.admin.activity_page = (page_idx + 1).min(total_pages - 1); tx.instant();
        }));
    }
    rows.push(nav);
    let mut all = col().w_full().gap(16.0).child(filter_row).child(group(ui, "Activity", rows));
    all = all.child(muted(ui, "admin/activity/note", "Showing the latest 50 entries from the server. Refresh by reopening this page."));
    all
}

// ── Plugins ─────────────────────────────────────────────────────────────────────────

pub fn plugins_action(_s: &State, ui: &Ui) -> Option<El> {
    if _s.admin.tab(AdminPage::Plugins) == 2 && !_s.admin.adding_repo {
        return Some(settings::action_link(ui, "admin/plugins/add-repo-open", "Add repository", ui.accent(), |s, tx| {
            s.admin.adding_repo = true;
            tx.focus_when_shown("input/repo-name", false);
            tx.animated();
        }));
    }
    None
}

pub fn plugins_page(s: &State, ui: &Ui) -> El {
    let page = AdminPage::Plugins;
    let data = snapshot_or_empty(s, page);
    let tab = s.admin.tab(page);
    let t_row = tabs(s, ui, page, &["Installed", "Catalog", "Repositories"]);
    let content = match tab {
        0 => plugins_installed_tab(s, ui, &data),
        1 => plugins_catalog_tab(s, ui, &data),
        _ => plugins_repos_tab(s, ui, &data),
    };
    col().key("admin/plugins/page").w_full().gap(28.0).child(t_row)
        .child(crate::segmented::swipe_page(ui, "admin/plugins/swipe",
            format!("admin/plugins/tab/{tab}"), s.admin.tab_dir(page), content))
}

fn packages(data: &Value) -> Vec<Value> {
    admin::root(data, "packages").as_array().cloned().unwrap_or_default()
}

fn find_package<'a>(pkgs: &'a [Value], guid: &str) -> Option<&'a Value> {
    pkgs.iter().find(|p| admin::jstr(p, "guid") == guid)
}

fn newest_version(pkg: &Value) -> Option<(String, String)> {
    let v = pkg.get("versions").and_then(Value::as_array)?.first()?;
    Some((admin::jstr(v, "version"), admin::jstr(v, "repositoryUrl")))
}

fn version_newer(a: &str, b: &str) -> bool {
    let pa: Vec<i64> = a.split(|c: char| !c.is_ascii_digit()).filter(|x| !x.is_empty()).filter_map(|x| x.parse().ok()).collect();
    let pb: Vec<i64> = b.split(|c: char| !c.is_ascii_digit()).filter(|x| !x.is_empty()).filter_map(|x| x.parse().ok()).collect();
    for i in 0..pa.len().max(pb.len()) {
        let x = pa.get(i).copied().unwrap_or(0);
        let y = pb.get(i).copied().unwrap_or(0);
        if x != y { return x > y; }
    }
    false
}

fn install_plugin(s: &mut State, tx: &mut Tx, name: &str, guid: &str, version: &str, repo: &str, err_key: &str) {
    let name_owned = name.to_string();
    let guid2 = guid.to_string();
    let version2 = version.to_string();
    let repo2 = repo.to_string();
    let path = format!("/Packages/Installed/{}?assemblyGuid={}&version={}&repositoryUrl={}",
        admin::urlencode(&name_owned), admin::urlencode(&guid2), admin::urlencode(&version2), admin::urlencode(&repo2));
    let display_name = name_owned.clone();
    admin::mutate(s, &format!("plugin-install-{guid}"), err_key, move |session| {
        admin::send(session, "POST", &path, None)?;
        Ok(Value::Null)
    }, move |s, r| {
        if r.is_ok() {
            s.admin.status = Some(format!("Installing {display_name}… The list updates when it finishes."));
            admin::ensure_page_reload(s, AdminPage::Plugins);
            admin::ensure_system(s);
        }
    });
    tx.animated();
}

fn plugins_installed_tab(s: &State, ui: &Ui, data: &Value) -> El {
    let installed = admin::root(data, "installed");
    let pkgs = packages(data);
    let mut rows = Vec::new();
    if let Some(arr) = installed.as_array() {
        for (i, p) in arr.iter().enumerate() {
            let name = admin::jstr(p, "Name");
            let version = admin::jstr(p, "Version");
            let id = admin::jstr(p, "Id");
            let status = admin::jstr(p, "Status");
            let desc = admin::jstr(p, "Description");
            let active = !status.eq_ignore_ascii_case("Disabled");
            let status_label = if status.is_empty() { "Unknown" } else { status.as_str() };
            let detail = format!("Version {version} · {status_label}{}{}", if desc.is_empty() { String::new() } else { format!(" · {desc}") }, format!(" · ID {id}"));
            let key = format!("admin/plugins/installed/{i}");
            let id2 = id.clone(); let ver2 = version.clone(); let err_key = format!("row/{key}");
            let toggle = switch::switch(ui, format!("{key}/toggle"), active, &format!("Enable {name}"), move |s, on| {
                let id = id2.clone(); let ver = ver2.clone();
                let path = if on { format!("/Plugins/{}/{}/Enable", admin::urlencode(&id), admin::urlencode(&ver)) }
                    else { format!("/Plugins/{}/{}/Disable", admin::urlencode(&id), admin::urlencode(&ver)) };
                let err = err_key.clone();
                admin::mutate(s, &format!("plugin-toggle-{id}"), &err, move |session| {
                    admin::send(session, "POST", &path, None)?;
                    Ok(Value::Null)
                }, |s, r| { if r.is_ok() { admin::ensure_page_reload(s, AdminPage::Plugins); } });
            });
            let mut controls = row().gap(12.0).items_center().child(toggle);
            if let Some(pkg) = find_package(&pkgs, &id) {
                if let Some((latest, repo)) = newest_version(pkg) {
                    if version_newer(&latest, &version) {
                        let pkg_name = admin::jstr(pkg, "name");
                        let guid = id.clone();
                        let key_err = key.clone();
                        let update = settings::action_link(ui, format!("{key}/update"), "Update", ui.accent(), move |s, tx| {
                            install_plugin(s, tx, &pkg_name, &guid, &latest, &repo, &format!("row/{key_err}"));
                        });
                        controls = controls.child(update);
                    }
                }
            }
            if admin::jbool(p, "CanUninstall") {
                let uninstall = settings::action_link(ui, format!("{key}/uninstall"), "Uninstall", ui.danger(), {
                    let id = id.clone(); let version = version.clone(); let name = name.clone();
                    move |s, tx| {
                        admin::open_confirm(s, ConfirmTarget::UninstallPlugin { id: id.clone(), version: version.clone(), name: name.clone() }, tx);
                    }
                });
                controls = controls.child(uninstall);
            }
            let err = s.admin.error(&format!("row/{key}"));
            rows.push(admin::field_row(ui, key, &name, &detail, Some(controls), err));
        }
    }
    if rows.is_empty() { rows.push(card_note(ui, "admin/plugins/empty", "No plugins are installed.")); }
    if let Some(e) = s.admin.error("page/plugins") { rows.push(admin::error_text(ui, "admin/plugins/page-error", e)); }
    let mut all = col().w_full().gap(16.0).child(group(ui, "Installed plugins", rows));
    all = all.child(muted(ui, "admin/plugins/config-note", "Plugin-provided configuration pages aren't available in Splice."));
    all
}

fn plugins_catalog_tab(s: &State, ui: &Ui, data: &Value) -> El {
    let pkgs = packages(data);
    let query = s.admin.input("plugin-search").text.trim().to_lowercase();
    let installed = admin::root(data, "installed");
    let installed_arr = installed.as_array().cloned().unwrap_or_default();
    let field_key = "input/plugin-search";
    let edit = s.admin.input("plugin-search");
    let mut search = text_input(edit, settings::CONTROL).key(field_key).label("Search plugins")
        .placeholder("Search plugins", ui.t.text_secondary).color(ui.t.text)
        .on_edit(|s: &mut State| s.admin.input_mut("plugin-search"))
        .on_input_change(|s: &mut State, tx: &mut Tx| { let _ = s; tx.instant(); })
        .single_line().w_full().h(36.0).px(10.0).align_y(rune::Align::Center).radius(8.0)
        .fill(settings::select_fill(ui)).border(1.0, settings::select_border(ui));
    search = search.key("admin/plugins/catalog-search");
    let filter_row = row().w_full().gap(8.0).items_center()
        .child(icon(&icons::SEARCH, 13.0).color(ui.t.text_secondary).a11y_hidden())
        .child(search);
    let mut list: Vec<Value> = pkgs.into_iter().filter(|p| {
        if query.is_empty() { return true; }
        let hay = format!("{} {} {} {}", admin::jstr(p, "name"), admin::jstr(p, "description"), admin::jstr(p, "overview"), admin::jstr(p, "category")).to_lowercase();
        hay.contains(&query)
    }).collect();
    list.sort_by_key(|p| admin::jstr(p, "name").to_lowercase());
    let mut rows = Vec::new();
    for (i, p) in list.iter().enumerate() {
        let name = admin::jstr(p, "name");
        let guid = admin::jstr(p, "guid");
        let category = admin::jstr(p, "category");
        let desc = admin::jstr(p, "description").trim().replace('\n', " ");
        let installed_ver = installed_arr.iter().find(|x| admin::jstr(x, "Id") == guid).map(|x| admin::jstr(x, "Version")).unwrap_or_default();
        let latest = newest_version(p);
        let detail = format!("{}{}{}{}", if category.is_empty() { String::new() } else { format!("{category} · ") },
            if desc.is_empty() { admin::jstr(p, "overview") } else { desc },
            match &latest { Some((v, _)) => format!(" · Version {v}"), None => String::new() },
            if installed_ver.is_empty() { String::new() } else { format!(" · Installed {installed_ver}") });
        let key = format!("admin/plugins/catalog/{i}");
        let err_key = format!("row/{key}");
        let control = match latest {
            Some((version, repo)) => {
                let needs_update = !installed_ver.is_empty() && version_newer(&version, &installed_ver);
                let needs_install = installed_ver.is_empty();
                if needs_install || needs_update {
                    let label = if needs_update { "Update" } else { "Install" };
                    let name2 = name.clone(); let guid2 = guid.clone();
                    Some(settings::action_link(ui, format!("{key}/install"), label, ui.accent(), {
                        let key_err = err_key.clone();
                        move |s, tx| {
                            install_plugin(s, tx, &name2, &guid2, &version, &repo, &key_err);
                        }
                    }))
                } else {
                    Some(text("Installed").font(SMALL).color(ui.t.text_secondary))
                }
            }
            None => None,
        };
        let err = s.admin.error(&err_key);
        rows.push(admin::field_row(ui, key, &name, &detail, control, err));
    }
    if rows.is_empty() { rows.push(card_note(ui, "admin/plugins/catalog/empty", "No plugins match that search.")); }
    if let Some(e) = s.admin.error("page/plugins") { rows.push(admin::error_text(ui, "admin/plugins/page-error", e)); }
    col().w_full().gap(16.0).child(filter_row).child(group(ui, "Catalog", rows))
}

fn plugins_repos_tab(s: &State, ui: &Ui, data: &Value) -> El {
    let repos = admin::root(data, "repos");
    let mut rows = Vec::new();
    if let Some(arr) = repos.as_array() {
        for (i, r) in arr.iter().enumerate() {
            let name = admin::jstr(r, "Name");
            let url = admin::jstr(r, "Url");
            let enabled = admin::jbool(r, "Enabled");
            let key = format!("admin/plugins/repo/{i}");
            let err_key = format!("row/{key}");
            let err_key_display = err_key.clone();
            let err_key_work = err_key.clone();
            let url2 = url.clone();
            let toggle = switch::switch(ui, format!("{key}/enabled"), enabled, &format!("Enable repository {name}"), move |s, on| {
                let url = url2.clone();
                let err = err_key_work.clone();
                // optimistic
                let mut p = admin::snapshot(s, AdminPage::Plugins.loader_key()).cloned().unwrap_or(json!({}));
                if let Some(arr) = p.get_mut("repos").and_then(Value::as_array_mut) {
                    for item in arr.iter_mut() {
                        if admin::jstr(item, "Url") == url { item["Enabled"] = json!(on); }
                    }
                }
                // Note: mutation below overwrites the snapshot with the fresh answer.
                admin::mutate(s, &format!("repo-toggle-{url}"), &err, move |session| {
                    let mut fresh = admin::get(session, "/Repositories")?;
                    if let Some(arr) = fresh.as_array_mut() {
                        for item in arr.iter_mut() {
                            if admin::jstr(item, "Url") == url { item["Enabled"] = json!(on); }
                        }
                    }
                    admin::send(session, "POST", "/Repositories", Some(&fresh))?;
                    Ok(fresh)
                }, |s, r| {
                    if let Ok(list) = r {
                        let mut p = admin::snapshot(s, AdminPage::Plugins.loader_key()).cloned().unwrap_or(json!({}));
                        p["repos"] = list;
                        admin::put_snapshot_pub(s, AdminPage::Plugins.loader_key(), p);
                    }
                });
            });
            let name2 = name.clone(); let url3 = url.clone();
            let remove = settings::action_link(ui, format!("{key}/remove"), "Remove", ui.danger(), move |s, tx| {
                admin::open_confirm(s, ConfirmTarget::RemoveRepository { url: url3.clone(), name: name2.clone() }, tx);
            });
            let controls = row().gap(12.0).items_center().child(toggle).child(remove);
            rows.push(admin::field_row(ui, key, &name, &format!("{url} · {}", if enabled { "Enabled" } else { "Disabled" }), Some(controls), s.admin.error(&err_key_display)));
        }
    }
    if rows.is_empty() { rows.push(card_note(ui, "admin/plugins/repos/empty", "No repositories configured.")); }
    if s.admin.adding_repo {
        let name_field = simple_input(s, ui, "repo-name", "Repository name");
        let url_field = simple_input(s, ui, "repo-url", "https://…/manifest.json");
        let add = settings::action_link(ui, "admin/plugins/repo/add", "Add repository", ui.accent(), |s, tx| {
            let name = s.admin.input("repo-name").text.trim().to_string();
            let url = s.admin.input("repo-url").text.trim().to_string();
            if name.is_empty() || !(url.starts_with("http://") || url.starts_with("https://")) {
                s.admin.errors.insert("row/repo-add".into(), "Enter a name and an http(s) manifest address.".into());
                tx.animated();
                return;
            }
            admin::mutate(s, "repo-add", "row/repo-add", move |session| {
                let fresh = admin::get(session, "/Repositories")?;
                let mut list = fresh.as_array().cloned().unwrap_or_default();
                list.push(json!({"Name": name, "Url": url, "Enabled": true}));
                admin::send(session, "POST", "/Repositories", Some(&json!(list)))?;
                Ok(json!(list))
            }, |s, r| {
                if let Ok(list) = r {
                    let mut p = admin::snapshot(s, AdminPage::Plugins.loader_key()).cloned().unwrap_or(json!({}));
                    p["repos"] = list;
                    admin::put_snapshot_pub(s, AdminPage::Plugins.loader_key(), p);
                    s.admin.adding_repo = false;
                    s.admin.clear_form("repo-name");
                    s.admin.clear_form("repo-url");
                    s.admin.errors.remove("row/repo-add");
                }
            });
            tx.animated();
        });
        let cancel = settings::action_link(ui, "admin/plugins/repo/cancel", "Cancel", ui.t.text_secondary, |s, tx| {
            s.admin.adding_repo = false; s.admin.errors.remove("row/repo-add"); tx.animated();
        });
        let controls = row().gap(12.0).items_center().child(add).child(cancel);
        rows.push(admin::field_row(ui, "admin/plugins/repo/add-name", "Name", "", Some(name_field), None));
        rows.push(admin::field_row(ui, "admin/plugins/repo/add-url", "Manifest URL", "", Some(url_field), None));
        rows.push(admin::field_row(ui, "admin/plugins/repo/add-actions", "", "", Some(controls), s.admin.error("row/repo-add")));
    }
    if let Some(e) = s.admin.error("page/plugins") { rows.push(admin::error_text(ui, "admin/plugins/repos-error", e)); }
    group(ui, "Repositories", rows)
}

// ── Scheduled Tasks ─────────────────────────────────────────────────────────────────

pub fn tasks_page(s: &State, ui: &Ui) -> El {
    if let Some(id) = s.admin.task_detail.clone() {
        return task_detail_page(s, ui, &id);
    }
    let data = snapshot_or_empty(s, AdminPage::Tasks);
    let tasks = admin::root(&data, "tasks");
    let arr = tasks.as_array().cloned().unwrap_or_default();
    let mut categories: Vec<String> = Vec::new();
    for t in &arr {
        let c = admin::jstr(t, "Category");
        let c = if c.is_empty() { "Other".to_string() } else { c };
        if !categories.iter().any(|x| x == &c) { categories.push(c); }
    }
    let mut groups = Vec::new();
    for cat in categories {
        let mut rows = Vec::new();
        for t in arr.iter().filter(|t| {
            let c = admin::jstr(t, "Category");
            (if c.is_empty() { "Other".to_string() } else { c }) == cat
        }) {
            rows.push(task_row(s, ui, t));
        }
        groups.push(group(ui, &cat, rows));
    }
    if groups.is_empty() {
        groups.push(group(ui, "Tasks", vec![card_note(ui, "admin/tasks/empty", "No scheduled tasks.")]));
    }
    if let Some(e) = s.admin.error("page/tasks") { groups.push(admin::error_text(ui, "admin/tasks/page-error", e)); }
    col().key("admin/tasks/list").w_full().gap(20.0).children(groups)
}

fn task_row(s: &State, ui: &Ui, t: &Value) -> El {
    let id = admin::jstr(t, "Id");
    let name = admin::jstr(t, "Name");
    let state = admin::jstr(t, "State");
    let desc = admin::jstr(t, "Description");
    let last = t.get("LastExecutionResult").cloned().unwrap_or(Value::Null);
    let last_status = admin::jstr(&last, "Status");
    let last_time = admin::rel_time(&admin::jstr(&last, "EndTimeUtc"));
    let detail = format!("{}{} · {} · Last run {}", if desc.is_empty() { String::new() } else { format!("{desc} · ") },
        if state.is_empty() { "Idle" } else { state.as_str() },
        if last_status.is_empty() { "never".into() } else { last_status }, last_time);
    let running = state == "Running" || state == "Cancelling";
    let row_key = format!("admin/tasks/{}", id);
    let err_key = format!("row/{}", row_key);
    let id2 = id.clone();
    let details = settings::action_link(ui, format!("{row_key}/details"), "Details", ui.accent(), move |s, tx| {
        s.admin.task_detail = Some(id2.clone());
        admin::ensure_task(s, &id2);
        tx.focus_when_shown("admin/tasks/back", false);
        tx.instant();
    });
    let mut controls = row().gap(12.0).items_center().child(details);
    if running {
        let id3 = id.clone(); let name3 = name.clone();
        let stop = settings::action_link(ui, format!("{row_key}/stop"), "Stop", ui.danger(), move |s, tx| {
            admin::open_confirm(s, ConfirmTarget::CancelTask { id: id3.clone(), name: name3.clone() }, tx);
        });
        controls = controls.child(stop);
    } else {
        let id3 = id.clone();
        let run = settings::action_link(ui, format!("{row_key}/run"), "Run now", ui.accent(), move |s, tx| {
            let id = id3.clone();
            let err = format!("row/admin/tasks/{}", id);
            admin::mutate(s, &format!("run-task-{id}"), &err, move |session| {
                admin::send(session, "POST", &format!("/ScheduledTasks/Running/{}", admin::urlencode(&id)), None)?;
                Ok(Value::Null)
            }, |s, r| { if r.is_ok() { admin::ensure_page_reload(s, AdminPage::Tasks); } });
            tx.animated();
        });
        controls = controls.child(run);
    }
    admin::field_row(ui, row_key, &name, &detail, Some(controls), s.admin.error(&err_key))
}

fn task_detail_page(s: &State, ui: &Ui, id: &str) -> El {
    let snap_name = format!("task|{id}");
    let task = admin::snapshot(s, &snap_name).cloned().or_else(|| {
        let data = snapshot_or_empty(s, AdminPage::Tasks);
        admin::root(&data, "tasks").as_array().and_then(|a| a.iter().find(|t| admin::jstr(t, "Id") == id).cloned())
    }).unwrap_or(Value::Null);
    let back = settings::action_link(ui, "admin/tasks/back", "← All tasks", ui.accent(), |s, tx| {
        s.admin.task_detail = None; tx.instant();
    });
    if !task.is_object() {
        return col().w_full().gap(12.0).child(back).child(muted(ui, "admin/tasks/missing", "That task could not be loaded."));
    }
    let name = admin::jstr(&task, "Name");
    let state = admin::jstr(&task, "State");
    let last = task.get("LastExecutionResult").cloned().unwrap_or(Value::Null);
    let mut groups = Vec::new();
    groups.push(group(ui, "Task", vec![
        admin::info_row(ui, "admin/tasks/detail/name", "Name", &name),
        admin::info_row(ui, "admin/tasks/detail/desc", "Description", &if admin::jstr(&task, "Description").is_empty() { "—".into() } else { admin::jstr(&task, "Description") }),
        admin::info_row(ui, "admin/tasks/detail/state", "State", &if state.is_empty() { "Idle".into() } else { state.clone() }),
        admin::info_row(ui, "admin/tasks/detail/category", "Category", &admin::jstr(&task, "Category")),
        admin::info_row(ui, "admin/tasks/detail/last", "Last execution", &format!("{} · started {} · ended {}",
            if admin::jstr(&last, "Status").is_empty() { "Never".into() } else { admin::jstr(&last, "Status") },
            admin::short_date(&admin::jstr(&last, "StartTimeUtc")), admin::short_date(&admin::jstr(&last, "EndTimeUtc")))),
    ]));
    let running = state == "Running" || state == "Cancelling";
    if running {
        let id2 = id.to_string(); let name2 = name.clone();
        let stop = settings::action_link(ui, "admin/tasks/detail/stop", "Stop task", ui.danger(), move |s, tx| {
            admin::open_confirm(s, ConfirmTarget::CancelTask { id: id2.clone(), name: name2.clone() }, tx);
        });
        groups.push(group(ui, "Control", vec![admin::field_row(ui, "admin/tasks/detail/control-row", "Task is running", "Stop it to cancel the current run.", Some(stop), s.admin.error("row/admin/tasks/detail-control"))]));
    } else {
        let id2 = id.to_string();
        let run = settings::action_link(ui, "admin/tasks/detail/run", "Run now", ui.accent(), move |s, tx| {
            let id = id2.clone();
            let id_done = id.clone();
            admin::mutate(s, &format!("run-task-{id}"), "row/admin/tasks/detail-control", move |session| {
                admin::send(session, "POST", &format!("/ScheduledTasks/Running/{}", admin::urlencode(&id)), None)?;
                Ok(Value::Null)
            }, move |s, r| { if r.is_ok() { admin::ensure_page_reload(s, AdminPage::Tasks); admin::ensure_task(s, &id_done); } });
            tx.animated();
        });
        groups.push(group(ui, "Control", vec![admin::field_row(ui, "admin/tasks/detail/control-row", "Run this task now", "Starts the task in the background.", Some(run), s.admin.error("row/admin/tasks/detail-control"))]));
    }
    // Triggers
    let triggers = task.get("Triggers").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut trows = Vec::new();
    for (i, tr) in triggers.iter().enumerate() {
        let detail = trigger_summary(tr);
        let id2 = id.to_string(); let name2 = name.clone();
        let remove = settings::action_link(ui, format!("admin/tasks/detail/trigger/{i}/remove"), "Remove", ui.danger(), move |s, tx| {
            admin::open_confirm(s, ConfirmTarget::RemoveTrigger { task: id2.clone(), index: i, name: name2.clone() }, tx);
        });
        trows.push(admin::field_row(ui, format!("admin/tasks/detail/trigger/{i}"), &format!("Trigger {}", i + 1), &detail, Some(remove), None));
    }
    if triggers.is_empty() { trows.push(card_note(ui, "admin/tasks/detail/triggers/empty", "This task has no triggers. You can still run it manually.")); }
    // Add trigger form
    let trigger_type = {
        let v = s.admin.input("trigger-type").text.clone();
        if v.is_empty() { "Interval".into() } else { v }
    };
    let trigger_types = ["Interval", "Daily", "Weekly", "On startup"];
    let trigger_values = ["Interval", "Daily", "Weekly", "Startup"];
    let active_trigger = trigger_values.iter().position(|v| *v == trigger_type).unwrap_or(0);
    let type_row = admin::segmented_tabs(ui, "admin/tasks/detail/trigger-type", "Trigger type", &trigger_types, active_trigger, move |s, i, tx| {
        let v = trigger_values.get(i).copied().unwrap_or("Interval");
        s.admin.set_input("trigger-type", v);
        s.admin.errors.remove("row/trigger-add");
        tx.animated();
    });
    trows.push(row().w_full().px(settings::CARD_PX).py(10.0).gap(8.0).items_center()
        .child(text("Add trigger").font(settings::ROW_TEXT).color(ui.t.text)).child(type_row));
    if trigger_type == "Interval" {
        trows.push(admin::field_row(ui, "admin/tasks/detail/trigger-interval", "Every (hours)", "How often the task runs.", Some(simple_input(s, ui, "trigger-interval", "Hours")), None));
    } else if trigger_type == "Daily" || trigger_type == "Weekly" {
        trows.push(admin::field_row(ui, "admin/tasks/detail/trigger-time", "Time (HH:MM)", "24-hour time.", Some(simple_input(s, ui, "trigger-time", "03:00")), None));
        if trigger_type == "Weekly" {
            let day = {
                let v = s.admin.input("trigger-day").text.clone();
                if v.is_empty() { "Monday".into() } else { v }
            };
            let days = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
            let enc = "triggerday".to_string();
            let items = days.iter().map(|d| popover::Item::new(admin::pick_id_pub(|| enc.clone(), d), d.to_string()).checked(day == *d)).collect();
            let control = admin::select_el(ui, "admin/tasks/detail/trigger-day", "Day", day.clone(), items);
            trows.push(admin::field_row(ui, "admin/tasks/detail/trigger-day-row", "Day of week", "", Some(control), None));
        }
    }
    trows.push(admin::field_row(ui, "admin/tasks/detail/trigger-limit", "Maximum runtime (minutes, optional)", "Leave empty for no limit.", Some(simple_input(s, ui, "trigger-limit", "Optional")), None));
    let id2 = id.to_string();
    let add = settings::action_link(ui, "admin/tasks/detail/trigger/add", "Add trigger", ui.accent(), move |s, tx| {
        let ty = { let v = s.admin.input("trigger-type").text.clone(); if v.is_empty() { "Interval".into() } else { v } };
        let mut trig = json!({});
        match ty.as_str() {
            "Interval" => {
                let hours: f64 = match s.admin.input("trigger-interval").text.trim().parse() { Ok(v) if v > 0.0 => v, _ => {
                    s.admin.errors.insert("row/trigger-add".into(), "Enter a number of hours greater than zero.".into());
                    tx.animated(); return;
                }};
                trig["Type"] = json!("IntervalTrigger");
                trig["IntervalTicks"] = json!((hours * 3600.0 * 10_000_000.0).round() as i64);
            }
            "Startup" => { trig["Type"] = json!("StartupTrigger"); }
            _ => {
                let raw = s.admin.input("trigger-time").text.trim().to_string();
                let parts: Vec<&str> = raw.split(':').collect();
                let h: i64 = parts.first().and_then(|x| x.parse().ok()).unwrap_or(-1);
                let m: i64 = parts.get(1).and_then(|x| x.parse().ok()).unwrap_or(0);
                if !(0..24).contains(&h) || !(0..60).contains(&m) {
                    s.admin.errors.insert("row/trigger-add".into(), "Enter a time like 03:00.".into());
                    tx.animated(); return;
                }
                let ticks = (h * 3600 + m * 60) * 10_000_000;
                trig["TimeOfDayTicks"] = json!(ticks);
                if ty == "Weekly" {
                    let day = { let v = s.admin.input("trigger-day").text.clone(); if v.is_empty() { "Monday".into() } else { v } };
                    trig["Type"] = json!("WeeklyTrigger");
                    trig["DayOfWeek"] = json!(day);
                } else {
                    trig["Type"] = json!("DailyTrigger");
                }
            }
        }
        let limit = s.admin.input("trigger-limit").text.trim().to_string();
        if !limit.is_empty() {
            match limit.parse::<f64>() {
                Ok(v) if v > 0.0 => { trig["MaxRuntimeTicks"] = json!((v * 60.0 * 10_000_000.0).round() as i64); }
                _ => {
                    s.admin.errors.insert("row/trigger-add".into(), "Maximum runtime must be a number of minutes.".into());
                    tx.animated(); return;
                }
            }
        }
        let id = id2.clone();
        let id_done = id2.clone();
        admin::mutate(s, &format!("trigger-add-{id}"), "row/trigger-add", move |session| {
            let fresh = admin::get(session, &format!("/ScheduledTasks/{}", admin::urlencode(&id)))?;
            let mut list = fresh.get("Triggers").and_then(Value::as_array).cloned().unwrap_or_default();
            list.push(trig);
            admin::send(session, "POST", &format!("/ScheduledTasks/{}/Triggers", admin::urlencode(&id)), Some(&json!(list)))?;
            Ok(json!({"triggers": list}))
        }, move |s, r| {
            if let Ok(v) = r {
                admin::update_task_triggers(s, &id_done, v["triggers"].clone());
                s.admin.clear_form("trigger-interval");
                s.admin.clear_form("trigger-time");
                s.admin.clear_form("trigger-limit");
                s.admin.errors.remove("row/trigger-add");
            }
        });
        tx.animated();
    });
    trows.push(admin::field_row(ui, "admin/tasks/detail/trigger-add-row", "", "", Some(row().gap(12.0).items_center().child(add)), s.admin.error("row/trigger-add")));
    groups.push(group(ui, "Triggers", trows));
    if let Some(e) = s.admin.error("page/tasks") { groups.push(admin::error_text(ui, "admin/tasks/detail-error", e)); }
    col().key(format!("admin/tasks/detail/{id}")).w_full().gap(20.0).child(back).children(groups)
}

fn trigger_summary(tr: &Value) -> String {
    let ty = admin::jstr(tr, "Type");
    let time = |ticks: i64| -> String {
        let secs = ticks / 10_000_000;
        format!("{:02}:{:02}", (secs / 3600).rem_euclid(24), (secs % 3600) / 60)
    };
    let limit = tr.get("MaxRuntimeTicks").and_then(Value::as_i64).filter(|x| *x > 0)
        .map(|v| format!(" · max runtime {}", admin::format_ticks_duration(v))).unwrap_or_default();
    match ty.as_str() {
        "IntervalTrigger" => format!("Every {}{}", admin::format_ticks_duration(admin::jnum(tr, "IntervalTicks")), limit),
        "DailyTrigger" => format!("Daily at {}{}", time(admin::jnum(tr, "TimeOfDayTicks")), limit),
        "WeeklyTrigger" => format!("Every {} at {}{}", admin::jstr(tr, "DayOfWeek"), time(admin::jnum(tr, "TimeOfDayTicks")), limit),
        "StartupTrigger" => format!("When the server starts{limit}"),
        other if other.is_empty() => format!("Unknown trigger{limit}"),
        other => format!("{other}{limit}"),
    }
}

// ── Networking ──────────────────────────────────────────────────────────────────────

pub fn networking_page(s: &State, ui: &Ui) -> El {
    let page = AdminPage::Networking;
    let net = admin::page_root(s, page, "network");
    let nt = |field: &'static str| server_cfg(page, "network", "/System/Configuration/network", "/System/Configuration/network", field);
    let mut groups = Vec::new();
    groups.push(group(ui, "Server address", vec![
        cfg_text(s, ui, "Base URL", "Path prefix the server is served under, such as /jellyfin. Leave empty for the root.", "net-base-url", nt("BaseUrl"), false, false),
        cfg_num(s, ui, "Local HTTP port", "Port the server listens on locally.", "net-internal-http", nt("InternalHttpPort")),
        cfg_num(s, ui, "Local HTTPS port", "Local TLS port.", "net-internal-https", nt("InternalHttpsPort")),
        cfg_num(s, ui, "Public HTTP port", "Port advertised to clients.", "net-public-http", nt("PublicHttpPort")),
        cfg_num(s, ui, "Public HTTPS port", "TLS port advertised to clients.", "net-public-https", nt("PublicHttpsPort")),
    ]));
    let cert_path = admin::jstr(net, "CertificatePath");
    groups.push(group(ui, "HTTPS", vec![
        cfg_toggle(s, ui, "admin/net/https", "Enable HTTPS", "Serve the server over TLS.", nt("EnableHttps"), admin::jbool(net, "EnableHttps")),
        cfg_toggle(s, ui, "admin/net/require-https", "Require HTTPS", "Redirect HTTP requests to HTTPS.", nt("RequireHttps"), admin::jbool(net, "RequireHttps")),
        admin::info_row(ui, "admin/net/cert-path", "Certificate path", &format!("{} · read-only in Splice", if cert_path.is_empty() { "Not set" } else { cert_path.as_str() })),
        cfg_text(s, ui, "Certificate password", "Password for the certificate file.", "net-cert-password", nt("CertificatePassword"), false, true),
    ]));
    let mut bind_rows = Vec::new();
    bind_rows.extend(cfg_list_editor(s, ui, "admin/net/bind-addresses", "Bind to local network addresses", "Addresses the server listens on. Empty binds to all.", &admin::jstrs(net, "LocalNetworkAddresses"), "net-bind-addresses", "Add address", nt("LocalNetworkAddresses")));
    bind_rows.extend(cfg_list_editor(s, ui, "admin/net/lan-subnets", "LAN networks", "CIDR subnets treated as local.", &admin::jstrs(net, "LocalNetworkSubnets"), "net-lan-subnets", "Add subnet", nt("LocalNetworkSubnets")));
    bind_rows.extend(cfg_list_editor(s, ui, "admin/net/proxies", "Known proxies", "Reverse proxy addresses trusted to forward client headers.", &admin::jstrs(net, "KnownProxies"), "net-known-proxies", "Add proxy", nt("KnownProxies")));
    groups.push(group(ui, "Local network", bind_rows));

    let blacklist = admin::jbool(net, "IsRemoteIPFilterBlacklist");
    let mut remote_rows = vec![
        cfg_toggle(s, ui, "admin/net/remote-access", "Enable remote access", "Allow connections from outside the local network.", nt("EnableRemoteAccess"), admin::jbool(net, "EnableRemoteAccess")),
        admin::cfg_select_row(s, ui, "admin/net/ip-filter-mode", "Remote IP filter mode", "Whether listed addresses are blocked or allowed.", nt("IsRemoteIPFilterBlacklist"),
            vec![("true".into(), "Block listed addresses (blacklist)".into()), ("false".into(), "Allow only listed addresses (whitelist)".into())],
            if blacklist { "true" } else { "false" }),
    ];
    remote_rows.extend(cfg_list_editor(s, ui, "admin/net/ip-filter", "Remote IP filter", "Addresses or subnets matched by the filter.", &admin::jstrs(net, "RemoteIPFilter"), "net-remote-filter", "Add address", nt("RemoteIPFilter")));
    groups.push(group(ui, "Remote access", remote_rows));

    groups.push(group(ui, "Discovery", vec![
        cfg_toggle(s, ui, "admin/net/upnp", "Enable automatic port mapping", "Ask the router to forward the server's ports with UPnP.", nt("EnableUPnP"), admin::jbool(net, "EnableUPnP")),
        cfg_toggle(s, ui, "admin/net/auto-discovery", "Enable service discovery", "Announce the server on the local network.", nt("AutoDiscovery"), admin::jbool(net, "AutoDiscovery")),
        cfg_toggle(s, ui, "admin/net/ipv4", "Enable IPv4", "", nt("EnableIPv4"), admin::jbool(net, "EnableIPv4")),
        cfg_toggle(s, ui, "admin/net/ipv6", "Enable IPv6", "", nt("EnableIPv6"), admin::jbool(net, "EnableIPv6")),
    ]));
    let mut pub_rows = vec![
        cfg_toggle(s, ui, "admin/net/published-by-request", "Published server URI by request", "Use the address the client requested rather than a fixed public URI.", nt("EnablePublishedServerUriByRequest"), admin::jbool(net, "EnablePublishedServerUriByRequest")),
    ];
    pub_rows.extend(cfg_list_editor(s, ui, "admin/net/published-subnets", "Published server URI by subnet", "Entries of the form subnet|uri (for example 192.168.1.0/24|https://…).", &admin::jstrs(net, "PublishedServerUriBySubnet"), "net-published-uri", "subnet|uri", nt("PublishedServerUriBySubnet")));
    groups.push(group(ui, "Published server URIs", pub_rows));
    groups.push(card_note(ui, "admin/net/restart-note", "Most networking changes need a server restart before clients see them."));
    col().key("admin/networking/body").w_full().gap(20.0).children(groups)
}

// ── API Keys ────────────────────────────────────────────────────────────────────────

pub fn keys_action(s: &State, ui: &Ui) -> Option<El> {
    if !s.admin.adding_key {
        return Some(settings::action_link(ui, "admin/keys/create-open", "Create key", ui.accent(), |s, tx| {
            s.admin.adding_key = true;
            s.admin.seed_input("key-app", "");
            tx.focus_when_shown("input/key-app", false);
            tx.animated();
        }));
    }
    None
}

pub fn keys_page(s: &State, ui: &Ui) -> El {
    let page = AdminPage::ApiKeys;
    let data = snapshot_or_empty(s, page);
    let keys = admin::root(&data, "keys");
    let mut groups = Vec::new();
    if let Some((app, tok)) = s.admin.revealed.clone() {
        let key_text = text(tok.clone()).key("admin/keys/revealed-token").font(TextStyle::new(12.0, 400.0).mono())
            .color(ui.t.text).wrap().selectable(true).selection_color(ui.t.text.alpha(0.22));
        let dismiss = settings::action_link(ui, "admin/keys/revealed-dismiss", "Dismiss", ui.t.text_secondary, |s, tx| {
            s.admin.revealed = None; tx.animated();
        });
        groups.push(group(ui, "New key — copy it now", vec![
            admin::info_row(ui, "admin/keys/revealed-app", "App", &app),
            row().key("admin/keys/revealed-row").w_full().px(settings::CARD_PX).py(12.0).gap(12.0).items_center()
                .child(key_text.grow(1.0).shrink().min_w(0.0)).child(dismiss),
            card_note(ui, "admin/keys/revealed-note", "This key is only shown once. Store it somewhere safe before closing."),
        ]));
    }
    if s.admin.adding_key {
        let app_field = simple_input(s, ui, "key-app", "App name");
        let create = settings::action_link(ui, "admin/keys/create", "Create key", ui.accent(), |s, tx| {
            let app = s.admin.input("key-app").text.trim().to_string();
            if app.is_empty() {
                s.admin.errors.insert("row/new-key".into(), "Enter a name for the app.".into());
                tx.animated(); return;
            }
            admin::mutate(s, "new-key", "row/new-key", move |session| {
                let before = admin::get(session, "/Auth/Keys")?;
                let old_tokens: Vec<String> = before.get("Items").and_then(Value::as_array).cloned().unwrap_or_default()
                    .into_iter().map(|k| admin::jstr(&k, "AccessToken")).collect();
                admin::send(session, "POST", &format!("/Auth/Keys?app={}", admin::urlencode(&app)), None)?;
                let after = admin::get(session, "/Auth/Keys")?;
                let mut token = String::new();
                if let Some(arr) = after.get("Items").and_then(Value::as_array) {
                    for k in arr {
                        let t = admin::jstr(k, "AccessToken");
                        let name = admin::jstr(k, "AppName");
                        if name == app && !old_tokens.iter().any(|o| o == &t) { token = t; }
                    }
                }
                Ok(json!({"keys": after, "token": token, "app": app}))
            }, |s, r| {
                if let Ok(v) = r {
                    let mut p = admin::snapshot(s, AdminPage::ApiKeys.loader_key()).cloned().unwrap_or(json!({}));
                    p["keys"] = v["keys"].clone();
                    admin::put_snapshot_pub(s, AdminPage::ApiKeys.loader_key(), p);
                    let app = admin::jstr(&v, "app");
                    let token = admin::jstr(&v, "token");
                    if !token.is_empty() { s.admin.revealed = Some((app, token)); }
                    s.admin.adding_key = false;
                    s.admin.clear_form("key-app");
                    s.admin.errors.remove("row/new-key");
                }
            });
            tx.animated();
        });
        let cancel = settings::action_link(ui, "admin/keys/create-cancel", "Cancel", ui.t.text_secondary, |s, tx| {
            s.admin.adding_key = false; s.admin.errors.remove("row/new-key"); tx.animated();
        });
        let controls = row().gap(12.0).items_center().child(create).child(cancel);
        groups.push(group(ui, "Create API key", vec![
            admin::field_row(ui, "admin/keys/create-app", "App name", "A label for the app that will use this key.", Some(app_field), None),
            admin::field_row(ui, "admin/keys/create-actions", "", "", Some(controls), s.admin.error("row/new-key")),
        ]));
    }
    let mut rows = Vec::new();
    if let Some(arr) = keys.get("Items").and_then(Value::as_array) {
        for (i, k) in arr.iter().enumerate() {
            let token = admin::jstr(k, "AccessToken");
            let app = admin::jstr(k, "AppName");
            let created = admin::short_date(&admin::jstr(k, "DateCreated"));
            let last = admin::rel_time(&admin::jstr(k, "DateLastActivity"));
            let device = admin::jstr(k, "DeviceName");
            let active = admin::jbool(k, "IsActive");
            let detail = format!("Created {created}{} · {}{}", if device.is_empty() { String::new() } else { format!(" · {device}") },
                if last == "—" { "No activity".to_string() } else { format!("Last active {last}") },
                if active { String::new() } else { " · Unused".to_string() });
            let token2 = token.clone(); let app2 = app.clone();
            let revoke = settings::action_link(ui, format!("admin/keys/row/{i}/revoke"), "Revoke", ui.danger(), move |s, tx| {
                admin::open_confirm(s, ConfirmTarget::RevokeApiKey { key: token2.clone(), app: app2.clone() }, tx);
            });
            rows.push(admin::field_row(ui, format!("admin/keys/row/{i}"), if app.is_empty() { "Unnamed key" } else { app.as_str() }, &detail, Some(revoke), None));
        }
    }
    if rows.is_empty() { rows.push(card_note(ui, "admin/keys/empty", "No API keys yet.")); }
    if let Some(e) = s.admin.error("page/keys") { rows.push(admin::error_text(ui, "admin/keys/page-error", e)); }
    groups.push(group(ui, "API keys", rows));
    col().key("admin/keys/body").w_full().gap(20.0).children(groups)
}

// ── Backups ─────────────────────────────────────────────────────────────────────────

pub fn backups_page(s: &State, ui: &Ui) -> El {
    let page = AdminPage::Backups;
    let data = snapshot_or_empty(s, page);
    let backups = admin::root(&data, "backups");
    let mut groups = Vec::new();
    let mut create_rows = Vec::new();
    for (i, (key, label, detail)) in [
        ("Database", "Database", "Library database, users, playback state and settings."),
        ("Metadata", "Metadata", "Downloaded metadata and images."),
        ("Subtitles", "Subtitles", "Downloaded subtitles."),
        ("Trickplay", "Trickplay", "Generated scrub previews."),
    ].into_iter().enumerate() {
        let on = *s.admin.backup_opts.get(key).unwrap_or(&false);
        let k = key.to_string();
        create_rows.push(row().key(format!("admin/backups/opt/{key}")).role("checkbox").label(label.to_owned()).checked(on).focusable(true)
            .focus_inset(ui).focus_ring_radius(8.0)
            .w_full().px(settings::CARD_PX).py(8.0).gap(10.0).items_center().cursor(rune::Cursor::Pointer)
            .hover_fill(ui.t.control_off)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let cur = *s.admin.backup_opts.get(&k).unwrap_or(&false);
                s.admin.backup_opts.insert(k.clone(), !cur);
                tx.animated();
            })
            .child(check_box(ui, on))
            .child(col().gap(2.0).grow(1.0).shrink().min_w(0.0)
                .child(text(label).font(settings::ROW_TEXT).color(ui.t.text))
                .child(text(detail).font(SMALL).color(ui.t.text_secondary).wrap())));
        let _ = i;
    }
    let create = settings::action_link(ui, "admin/backups/create", if s.admin.creating_backup { "Creating…" } else { "Create backup" }, ui.accent(), |s, tx| {
        if s.admin.creating_backup || s.admin.busy.contains("backup-create") { return; }
        let on = |k: &str| *s.admin.backup_opts.get(k).unwrap_or(&false);
        let opts = json!({"Database": on("Database"), "Metadata": on("Metadata"), "Subtitles": on("Subtitles"), "Trickplay": on("Trickplay")});
        if !(on("Database") || on("Metadata") || on("Subtitles") || on("Trickplay")) {
            s.admin.errors.insert("row/backup-create".into(), "Choose at least one thing to include.".into());
            tx.animated(); return;
        }
        s.admin.creating_backup = true;
        admin::mutate(s, "backup-create", "row/backup-create", move |session| {
            admin::send(session, "POST", "/Backup/Create", Some(&opts))
        }, |s, r| {
            s.admin.creating_backup = false;
            if r.is_ok() {
                s.admin.status = Some("Backup created.".into());
                admin::ensure_page_reload(s, AdminPage::Backups);
            }
        });
        tx.animated();
    });
    create_rows.push(row().w_full().px(settings::CARD_PX).py(12.0).justify_end().child(create));
    if let Some(e) = s.admin.error("row/backup-create") { create_rows.push(admin::error_text(ui, "admin/backups/create-error", e)); }
    groups.push(group(ui, "Create backup", create_rows));

    let mut rows = Vec::new();
    let mut list: Vec<Value> = backups.as_array().cloned().unwrap_or_default();
    list.sort_by(|a, b| admin::jstr(b, "DateCreated").cmp(&admin::jstr(a, "DateCreated")));
    for (i, b) in list.iter().enumerate() {
        let path = admin::jstr(b, "Path");
        let date = admin::short_date(&admin::jstr(b, "DateCreated"));
        let opts = b.get("Options").cloned().unwrap_or(Value::Null);
        let mut contents = Vec::new();
        for (key, label) in [("Database", "Database"), ("Metadata", "Metadata"), ("Subtitles", "Subtitles"), ("Trickplay", "Trickplay")] {
            if admin::jbool(&opts, key) { contents.push(label); }
        }
        let detail = format!("{} · Server {} · {}", path, admin::jstr(b, "ServerVersion"), if contents.is_empty() { "No contents listed".into() } else { contents.join(", ") });
        let path_info = path.clone();
        let info = settings::action_link(ui, format!("admin/backups/{i}/info"), "Info", ui.accent(), move |s, tx| {
            s.admin.backup_info = Some(path_info.clone());
            tx.focus_when_shown("admin-backup-info/close", false);
            tx.animated();
        });
        let archive = path.clone(); let date2 = date.clone();
        let restore = settings::action_link(ui, format!("admin/backups/{i}/restore"), "Restore", ui.danger(), move |s, tx| {
            admin::open_confirm(s, ConfirmTarget::RestoreBackup { archive: archive.clone(), date: date2.clone() }, tx);
        });
        let controls = row().gap(12.0).items_center().child(info).child(restore);
        rows.push(admin::field_row(ui, format!("admin/backups/{i}"), &date, &detail, Some(controls), None));
    }
    if rows.is_empty() { rows.push(card_note(ui, "admin/backups/empty", "No backups yet.")); }
    if let Some(e) = s.admin.error("page/backups") { rows.push(admin::error_text(ui, "admin/backups/page-error", e)); }
    groups.push(group(ui, "Backups", rows));
    col().key("admin/backups/body").w_full().gap(20.0).children(groups)
}

// ── Logs ────────────────────────────────────────────────────────────────────────────

pub fn logs_page(s: &State, ui: &Ui) -> El {
    let page = AdminPage::Logs;
    if let Some(name) = s.admin.log_open.clone() {
        return log_viewer(s, ui, page, &name);
    }
    let data = snapshot_or_empty(s, page);
    let logs = admin::root(&data, "logs");
    let mut groups = Vec::new();
    let arr = logs.as_array().cloned().unwrap_or_default();
    let per_page = 30usize;
    let total_pages = ((arr.len() + per_page - 1) / per_page).max(1);
    let page_idx = s.admin.logs_list_page.min(total_pages - 1);
    let start = page_idx * per_page;
    let end = (start + per_page).min(arr.len());
    let mut rows = Vec::new();
    for (i, l) in arr.iter().enumerate().skip(start).take(end.saturating_sub(start)) {
        let name = admin::jstr(l, "Name");
        let size = admin::jnum(l, "Size");
        let modified = admin::short_date(&admin::jstr(l, "DateModified"));
        let detail = format!("{} · Modified {modified}", admin::format_bytes(size));
        let view = settings::action_link(ui, format!("admin/logs/{i}/open"), "View", ui.accent(), {
            let name = name.clone();
            move |s, tx| {
                admin::open_log(s, &name);
                tx.focus_when_shown("admin/log/back", false);
                tx.instant();
            }
        });
        rows.push(admin::field_row(ui, format!("admin/logs/{i}"), &name, &detail, Some(view), None));
    }
    if rows.is_empty() { rows.push(card_note(ui, "admin/logs/empty", "No log files.")); }
    if total_pages > 1 {
        let mut nav = row().w_full().px(settings::CARD_PX).py(12.0).gap(12.0).items_center();
        if page_idx > 0 {
            nav = nav.child(settings::action_link(ui, "admin/logs/prev", "Previous", ui.accent(), move |s, tx| {
                s.admin.logs_list_page = s.admin.logs_list_page.saturating_sub(1); tx.instant();
            }));
        }
        nav = nav.child(text(format!("Page {} of {}", page_idx + 1, total_pages)).key("admin/logs/page").font(SMALL).color(ui.t.text_secondary));
        if page_idx + 1 < total_pages {
            nav = nav.child(settings::action_link(ui, "admin/logs/next", "Next", ui.accent(), move |s, tx| {
                s.admin.logs_list_page = (page_idx + 1).min(total_pages - 1); tx.instant();
            }));
        }
        rows.push(nav);
    }
    if let Some(e) = s.admin.error("page/logs") { rows.push(admin::error_text(ui, "admin/logs/page-error", e)); }
    groups.push(group(ui, "Log files", rows));

    let cfg = admin::page_root(s, page, "config");
    let lt = |field: &'static str| server_cfg(page, "config", "/System/Configuration", "/System/Configuration", field);
    groups.push(group(ui, "Slow responses", vec![
        cfg_toggle(s, ui, "admin/logs/slow-warning", "Enable slow response warning", "Write a warning to the log when requests take too long.", lt("EnableSlowResponseWarning"), admin::jbool(cfg, "EnableSlowResponseWarning")),
        cfg_num(s, ui, "Slow response threshold", "Milliseconds before a request is logged as slow.", "logs-threshold", lt("SlowResponseThresholdMs")),
    ]));
    groups.push(group(ui, "Retention", vec![
        cfg_num(s, ui, "Log file retention", "Days to keep log files.", "logs-log-retention", lt("LogFileRetentionDays")),
        cfg_num(s, ui, "Activity log retention", "Days to keep activity entries.", "logs-activity-retention", lt("ActivityLogRetentionDays")),
    ]));
    col().key("admin/logs/list").w_full().gap(20.0).children(groups)
}

fn log_viewer(s: &State, ui: &Ui, page: AdminPage, name: &str) -> El {
    const LINES_PER_PAGE: usize = 100;
    let _ = page;
    let mut header = row().w_full().gap(12.0).items_center();
    let back = settings::action_link(ui, "admin/log/back", "← All logs", ui.accent(), |s, tx| {
        s.admin.log_open = None;
        s.admin.log_page = 0;
        tx.instant();
    });
    let reload = settings::action_link(ui, "admin/log/reload", "Refresh", ui.accent(), {
        let name = name.to_string();
        move |s, tx| { admin::reload_log(s, &name); tx.instant(); }
    });
    header = header.child(back).child(reload);
    let mut groups = Vec::new();
    match s.admin.log_data.get(name) {
        None => {
            let mut lines = col().key("admin/log/loading").w_full().px(settings::CARD_PX).py(14.0).gap(9.0);
            for i in 0..7usize {
                let w = [0.86, 0.64, 0.92, 0.48, 0.78, 0.58, 0.7][i];
                lines = lines.child(el().key(format!("admin/log/loading/line/{i}")).w_full().h(10.0)
                    .child(el().w_frac(w).h(10.0).radius(5.0).fill(ui.t.control_track)));
            }
            groups.push(group(ui, "Contents", vec![row().w_full().child(lines)]));
        }
        Some(view) if view.error.is_some() => {
            groups.push(group(ui, "Contents", vec![
                row().w_full().px(settings::CARD_PX).py(16.0)
                    .child(text(view.error.clone().unwrap_or_default()).key("admin/log/error").role("alert").font(SMALL).color(ui.danger()).wrap()),
            ]));
        }
        Some(view) => {
            let total = view.lines.len();
            let pages = ((total + LINES_PER_PAGE - 1) / LINES_PER_PAGE).max(1);
            let current = if s.admin.log_page == usize::MAX { pages - 1 } else { s.admin.log_page.min(pages - 1) };
            let start = current * LINES_PER_PAGE;
            let end = (start + LINES_PER_PAGE).min(total);
            let mut nav = row().w_full().gap(12.0).items_center().px(settings::CARD_PX).py(10.0);
            if current > 0 {
                let prev = settings::action_link(ui, "admin/log/prev", "Previous", ui.accent(), move |s, tx| {
                    let raw = s.admin.log_page;
                    let target_page = if raw == usize::MAX { current.saturating_sub(1) } else { raw.saturating_sub(1) };
                    s.admin.log_page = target_page;
                    tx.instant();
                });
                nav = nav.child(prev);
            }
            nav = nav.child(text(format!("Lines {}–{} of {} · Page {} of {}", if total == 0 { 0 } else { start + 1 }, end, total, current + 1, pages))
                .key("admin/log/page-info").font(SMALL).color(ui.t.text_secondary));
            if current + 1 < pages {
                let next = settings::action_link(ui, "admin/log/next", "Next", ui.accent(), move |s, tx| {
                    s.admin.log_page = current + 1;
                    tx.instant();
                });
                nav = nav.child(next);
            }
            let mono = TextStyle::new(11.0, 400.0).lh(16.5).mono();
            let sel = ui.t.text.alpha(0.22);
            let mut lines = col().key(format!("admin/log/lines/{name}")).w_full().gap(0.0);
            if total == 0 {
                lines = lines.child(text("This log file is empty.").key("admin/log/empty").font(SMALL).color(ui.t.text_secondary));
            }
            for idx in start..end {
                lines = lines.child(text(view.lines[idx].clone()).key(format!("admin/log/line/{idx}"))
                    .font(mono).color(ui.t.text_secondary).wrap().selectable(true).selection_color(sel));
            }
            groups.push(group(ui, "Contents", vec![
                nav,
                row().w_full().px(settings::CARD_PX).pb(14.0).child(lines.grow(1.0).shrink().min_w(0.0)),
            ]));
        }
    }
    col().key(format!("admin/logs/viewer/{name}")).w_full().gap(16.0).child(header).children(groups)
}

// ── Live TV & DVR ───────────────────────────────────────────────────────────────────

pub fn livetv_page(s: &State, ui: &Ui) -> El {
    let page = AdminPage::LiveTv;
    let data = snapshot_or_empty(s, page);
    let info = admin::root(&data, "info");
    let cfg = admin::root(&data, "config");
    let lt = |field: &'static str| server_cfg(page, "config", "/System/Configuration/livetv", "/System/Configuration/livetv", field);
    let mut groups = Vec::new();

    // Services
    let mut service_rows = Vec::new();
    service_rows.push(admin::info_row(ui, "admin/livetv/enabled", "Live TV", if admin::jbool(info, "IsEnabled") { "Enabled" } else { "Disabled" }));
    if let Some(arr) = info.get("Services").and_then(Value::as_array) {
        for (i, svc) in arr.iter().enumerate() {
            let tuners = svc.get("Tuners").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
            let status = admin::jstr(svc, "Status");
            let detail = format!("{} · {tuners} tuner{}", if admin::jstr(svc, "Version").is_empty() { status } else { format!("{status} · v{}", admin::jstr(svc, "Version")) }, if tuners == 1 { "" } else { "s" });
            service_rows.push(admin::info_row(ui, format!("admin/livetv/service/{i}"), &admin::jstr(svc, "Name"), &detail));
        }
    }
    let refresh = settings::action_link(ui, "admin/livetv/refresh-guide", "Refresh guide data", ui.accent(), |s, tx| {
        admin::mutate(s, "livetv-guide-refresh", "row/livetv-guide", |session| {
            let tasks = admin::get(session, "/ScheduledTasks")?;
            let arr = tasks.as_array().cloned().unwrap_or_default();
            let task = arr.iter().find(|t| {
                let key = admin::jstr(t, "Key");
                let name = admin::jstr(t, "Name");
                key.eq_ignore_ascii_case("RefreshGuide") || name.eq_ignore_ascii_case("Refresh Guide")
            }).ok_or_else(|| AdminError::status(404))?;
            let id = admin::jstr(task, "Id");
            admin::send(session, "POST", &format!("/ScheduledTasks/Running/{}", admin::urlencode(&id)), None)?;
            Ok(Value::Null)
        }, |s, r| {
            if r.is_ok() { s.admin.status = Some("Guide refresh started.".into()); }
        });
        tx.animated();
    });
    service_rows.push(row().w_full().px(settings::CARD_PX).py(12.0).justify_end().child(refresh));
    if let Some(e) = s.admin.error("row/livetv-guide") { service_rows.push(admin::error_text(ui, "admin/livetv/guide-error", e)); }
    groups.push(group(ui, "Live TV services", service_rows));

    // Tuners
    let mut tuner_rows = Vec::new();
    if let Some(arr) = cfg.get("TunerHosts").and_then(Value::as_array) {
        for (i, t) in arr.iter().enumerate() {
            let id = admin::jstr(t, "Id");
            let name = { let f = admin::jstr(t, "FriendlyName"); if f.is_empty() { admin::jstr(t, "Type") } else { f } };
            let detail = format!("{} · {} · {}", admin::jstr(t, "Type"), admin::jstr(t, "Url"), admin::jstr(t, "DeviceId"));
            let del = settings::action_link(ui, format!("admin/livetv/tuner/{i}/delete"), "Remove", ui.danger(), {
                let id = id.clone(); let name = name.clone();
                move |s, tx| { admin::open_confirm(s, ConfirmTarget::DeleteTuner { id: id.clone(), name: name.clone() }, tx); }
            });
            tuner_rows.push(admin::field_row(ui, format!("admin/livetv/tuner/{i}"), &name, detail.trim_end_matches(" · "), Some(del), None));
        }
    }
    if tuner_rows.is_empty() { tuner_rows.push(card_note(ui, "admin/livetv/tuners/empty", "No tuner devices configured.")); }
    if s.admin.adding_tuner {
        let types = admin::root(&data, "tuner_types");
        let type_opts: Vec<String> = types.as_array().cloned().unwrap_or_default().into_iter().map(|t| {
            let id = admin::jstr(&t, "Id"); if id.is_empty() { admin::jstr(&t, "Name") } else { id }
        }).collect();
        let current_type = {
            let v = s.admin.input("livetv-tuner-type").text.clone();
            if v.is_empty() { type_opts.first().cloned().unwrap_or_default() } else { v }
        };
        let enc = "livetv-tuner-type".to_string();
        let items = type_opts.iter().map(|t| popover::Item::new(admin::pick_id_pub(|| enc.clone(), t), t.clone()).checked(*t == current_type)).collect();
        let type_select = admin::select_el(ui, "admin/livetv/tuner/type", "Tuner type", if current_type.is_empty() { "Choose a type".into() } else { current_type.clone() }, items);
        let url_field = simple_input(s, ui, "livetv-tuner-url", "http://tuner-host:port");
        let name_field = simple_input(s, ui, "livetv-tuner-name", "Friendly name");
        let count_field = simple_input(s, ui, "livetv-tuner-count", "Tuner count");
        let add = settings::action_link(ui, "admin/livetv/tuner/add", "Add tuner", ui.accent(), move |s, tx| {
            let ty = { let v = s.admin.input("livetv-tuner-type").text.clone(); if v.is_empty() { type_opts.first().cloned().unwrap_or_default() } else { v } };
            let url = s.admin.input("livetv-tuner-url").text.trim().to_string();
            let name = s.admin.input("livetv-tuner-name").text.trim().to_string();
            let count: i64 = s.admin.input("livetv-tuner-count").text.trim().parse().unwrap_or(1);
            if ty.is_empty() || url.is_empty() {
                s.admin.errors.insert("row/livetv-tuner-add".into(), "Choose a type and enter the tuner address.".into());
                tx.animated(); return;
            }
            let body = json!({"Type": ty, "Url": url, "FriendlyName": if name.is_empty() { format!("{ty} tuner") } else { name }, "TunerCount": count.max(1), "DeviceId": ""});
            admin::mutate(s, "livetv-tuner-add", "row/livetv-tuner-add", move |session| {
                admin::send(session, "POST", "/LiveTv/TunerHosts", Some(&body))?;
                Ok(Value::Null)
            }, |s, r| {
                if r.is_ok() {
                    s.admin.adding_tuner = false;
                    s.admin.clear_form("livetv-tuner-url");
                    s.admin.clear_form("livetv-tuner-name");
                    s.admin.clear_form("livetv-tuner-count");
                    s.admin.errors.remove("row/livetv-tuner-add");
                    admin::ensure_page_reload(s, AdminPage::LiveTv);
                }
            });
            tx.animated();
        });
        let cancel = settings::action_link(ui, "admin/livetv/tuner/cancel", "Cancel", ui.t.text_secondary, |s, tx| {
            s.admin.adding_tuner = false; s.admin.errors.remove("row/livetv-tuner-add"); tx.animated();
        });
        tuner_rows.push(admin::field_row(ui, "admin/livetv/tuner/type-row", "Type", "", Some(type_select), None));
        tuner_rows.push(admin::field_row(ui, "admin/livetv/tuner/url-row", "Address", "URL of the tuner host.", Some(url_field), None));
        tuner_rows.push(admin::field_row(ui, "admin/livetv/tuner/name-row", "Friendly name", "", Some(name_field), None));
        tuner_rows.push(admin::field_row(ui, "admin/livetv/tuner/count-row", "Tuner count", "", Some(count_field), None));
        tuner_rows.push(admin::field_row(ui, "admin/livetv/tuner/actions", "", "", Some(row().gap(12.0).items_center().child(add).child(cancel)), s.admin.error("row/livetv-tuner-add")));
    } else {
        let add_open = settings::action_link(ui, "admin/livetv/tuner/add-open", "Add tuner", ui.accent(), |s, tx| {
            s.admin.adding_tuner = true; s.admin.adding_provider = false;
            tx.animated();
        });
        tuner_rows.push(row().w_full().px(settings::CARD_PX).py(12.0).justify_end().child(add_open));
    }
    if let Some(e) = s.admin.error("page/livetv") { tuner_rows.push(admin::error_text(ui, "admin/livetv/page-error", e)); }
    groups.push(group(ui, "Tuner devices", tuner_rows));

    // Guide providers
    let mut prov_rows = Vec::new();
    if let Some(arr) = cfg.get("ListingProviders").and_then(Value::as_array) {
        for (i, p) in arr.iter().enumerate() {
            let id = admin::jstr(p, "Id");
            let name = { let n = admin::jstr(p, "Type"); if n.is_empty() { "Guide provider".into() } else { n } };
            let detail = format!("{}{}{}{}", if admin::jstr(p, "Path").is_empty() { String::new() } else { format!("{} · ", admin::jstr(p, "Path")) },
                if admin::jstr(p, "Username").is_empty() { String::new() } else { format!("{} · ", admin::jstr(p, "Username")) },
                if admin::jstr(p, "ZipCode").is_empty() { String::new() } else { format!("ZIP {} · ", admin::jstr(p, "ZipCode")) },
                admin::jstr(p, "Country"));
            let del = settings::action_link(ui, format!("admin/livetv/provider/{i}/delete"), "Remove", ui.danger(), {
                let id = id.clone(); let name = name.clone();
                move |s, tx| { admin::open_confirm(s, ConfirmTarget::DeleteListingProvider { id: id.clone(), name: name.clone() }, tx); }
            });
            prov_rows.push(admin::field_row(ui, format!("admin/livetv/provider/{i}"), &name, detail.trim_end_matches(" · "), Some(del), None));
        }
    }
    if prov_rows.is_empty() { prov_rows.push(card_note(ui, "admin/livetv/providers/empty", "No guide providers configured.")); }
    if s.admin.adding_provider {
        let default_type = {
            let def = admin::root(&data, "listing_default");
            let t = admin::jstr(&def, "Type");
            if t.is_empty() { "xmltv".to_string() } else { t }
        };
        let current_type = {
            let v = s.admin.input("livetv-provider-type").text.clone();
            if v.is_empty() { default_type.clone() } else { v }
        };
        let enc = "livetv-provider-type".to_string();
        let items = [("schedulesdirect.org", "Schedules Direct"), ("xmltv", "XMLTV"), ("emby", "Emby Guide Data")].iter()
            .map(|(v, l)| popover::Item::new(admin::pick_id_pub(|| enc.clone(), v), l.to_string()).checked(current_type == *v)).collect();
        let type_label = match current_type.as_str() { "schedulesdirect.org" => "Schedules Direct", "xmltv" => "XMLTV", "emby" => "Emby Guide Data", other => other };
        let type_select = admin::select_el(ui, "admin/livetv/provider/type", "Provider type", type_label.to_string(), items);
        let path_field = simple_input(s, ui, "livetv-provider-path", "Guide URL or file path");
        let user_field = simple_input(s, ui, "livetv-provider-user", "Username (if needed)");
        let pass_field = simple_input(s, ui, "livetv-provider-pass", "Password (if needed)").secure();
        let zip_field = simple_input(s, ui, "livetv-provider-zip", "ZIP code (if needed)");
        let add = settings::action_link(ui, "admin/livetv/provider/add", "Add provider", ui.accent(), move |s, tx| {
            let ty = { let v = s.admin.input("livetv-provider-type").text.clone(); if v.is_empty() { default_type.clone() } else { v } };
            let path = s.admin.input("livetv-provider-path").text.trim().to_string();
            let user = s.admin.input("livetv-provider-user").text.trim().to_string();
            let pass = s.admin.input("livetv-provider-pass").text.clone();
            let zip = s.admin.input("livetv-provider-zip").text.trim().to_string();
            if path.is_empty() && user.is_empty() && zip.is_empty() {
                s.admin.errors.insert("row/livetv-provider-add".into(), "Enter the provider details.".into());
                tx.animated(); return;
            }
            let body = json!({"Type": ty, "Path": path, "Username": user, "Password": pass, "ZipCode": zip, "Country": "US"});
            let path_url = format!("/LiveTv/ListingProviders?pw={}", admin::urlencode(&pass));
            admin::mutate(s, "livetv-provider-add", "row/livetv-provider-add", move |session| {
                admin::send(session, "POST", &path_url, Some(&body))?;
                Ok(Value::Null)
            }, |s, r| {
                if r.is_ok() {
                    s.admin.adding_provider = false;
                    for k in ["livetv-provider-path", "livetv-provider-user", "livetv-provider-pass", "livetv-provider-zip"] { s.admin.clear_form(k); }
                    s.admin.errors.remove("row/livetv-provider-add");
                    admin::ensure_page_reload(s, AdminPage::LiveTv);
                }
            });
            tx.animated();
        });
        let cancel = settings::action_link(ui, "admin/livetv/provider/cancel", "Cancel", ui.t.text_secondary, |s, tx| {
            s.admin.adding_provider = false; s.admin.errors.remove("row/livetv-provider-add"); tx.animated();
        });
        prov_rows.push(admin::field_row(ui, "admin/livetv/provider/type-row", "Provider type", "", Some(type_select), None));
        prov_rows.push(admin::field_row(ui, "admin/livetv/provider/path-row", "Guide path or URL", "XMLTV URL or file path, or the provider's listings id.", Some(path_field), None));
        prov_rows.push(admin::field_row(ui, "admin/livetv/provider/user-row", "Username", "", Some(user_field), None));
        prov_rows.push(admin::field_row(ui, "admin/livetv/provider/pass-row", "Password", "", Some(pass_field), None));
        prov_rows.push(admin::field_row(ui, "admin/livetv/provider/zip-row", "ZIP code", "", Some(zip_field), None));
        prov_rows.push(admin::field_row(ui, "admin/livetv/provider/actions", "", "", Some(row().gap(12.0).items_center().child(add).child(cancel)), s.admin.error("row/livetv-provider-add")));
    } else {
        let add_open = settings::action_link(ui, "admin/livetv/provider/add-open", "Add provider", ui.accent(), |s, tx| {
            s.admin.adding_provider = true; s.admin.adding_tuner = false;
            if s.admin.input("livetv-provider-type").text.is_empty() {
                let def = s.admin.input("livetv-provider-type").text.clone();
                let _ = def;
            }
            tx.animated();
        });
        prov_rows.push(row().w_full().px(settings::CARD_PX).py(12.0).justify_end().child(add_open));
    }
    groups.push(group(ui, "Guide providers", prov_rows));

    // DVR options
    let rec_path = admin::jstr(cfg, "RecordingPath");
    let movie_path = admin::jstr(cfg, "MovieRecordingPath");
    let series_path = admin::jstr(cfg, "SeriesRecordingPath");
    let post_path = admin::jstr(cfg, "RecordingPostProcessor");
    let mut dvr_rows = vec![
        admin::info_row(ui, "admin/livetv/rec-path", "Recording path", &format!("{} · read-only in Splice", if rec_path.is_empty() { "Default" } else { rec_path.as_str() })),
        admin::info_row(ui, "admin/livetv/movie-path", "Movie recording path", &format!("{} · read-only in Splice", if movie_path.is_empty() { "Default" } else { movie_path.as_str() })),
        admin::info_row(ui, "admin/livetv/series-path", "Series recording path", &format!("{} · read-only in Splice", if series_path.is_empty() { "Default" } else { series_path.as_str() })),
        cfg_num(s, ui, "Guide days", "Days of guide data to keep.", "livetv-guide-days", lt("GuideDays")),
        cfg_num(s, ui, "Start padding (seconds)", "Seconds to start recording before a program.", "livetv-pre-padding", lt("PrePaddingSeconds")),
        cfg_num(s, ui, "Stop padding (seconds)", "Seconds to keep recording after a program.", "livetv-post-padding", lt("PostPaddingSeconds")),
    ];
    dvr_rows.push(admin::info_row(ui, "admin/livetv/post-path", "Post-processing application", &format!("{} · read-only in Splice", if post_path.is_empty() { "None" } else { post_path.as_str() })));
    dvr_rows.push(cfg_text(s, ui, "Post-processing arguments", "Arguments passed to the post-processing application. {path} is the recording.", "livetv-post-args", lt("RecordingPostProcessorArguments"), false, false));
    for (title, detail, field) in [
        ("Save recording NFO", "Write an NFO file beside recordings.", "SaveRecordingNFO"),
        ("Save recording images", "Save images with recordings.", "SaveRecordingImages"),
        ("Enable recording subfolders", "Keep recordings in per-series subfolders.", "EnableRecordingSubfolders"),
        ("Original audio with encoded recordings", "Keep the original audio track when transcoding recordings.", "EnableOriginalAudioWithEncodedRecordings"),
    ] {
        dvr_rows.push(cfg_toggle(s, ui, &format!("admin/livetv/{field}"), title, detail, lt(field), admin::jbool(cfg, field)));
    }
    dvr_rows.push(card_note(ui, "admin/livetv/path-note", "Server filesystem paths are shown read-only in this version."));
    groups.push(group(ui, "DVR and recordings", dvr_rows));
    col().key("admin/livetv/body").w_full().gap(20.0).children(groups)
}
