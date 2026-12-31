//! The list of connections at the left, with its search field, smart folders
//! and the buttons below.
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

use gpui_kit::component::input::{Input, InputEvent};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rustconn_core::search::saved::{add_saved_search, remove_saved_search, rename_saved_search};
use rustconn_core::secret::lock_state::BackendLockState;
use uuid::Uuid;

use super::menus::{Item, menu_button};
use super::style::{R_CONTROL, fade, has_icon, hex, icon, pal, protocol_icon, tip};
use super::{Area, Look, MainView, run_action};
use crate::i18n::{i18n, i18n_f};
use crate::sidebar::trash::{TrashKind, parse_trash_item_id, restore_target};
use crate::sidebar::{PINNED_GROUP_ID, Row, RowKind, TRASH_GROUP_ID};
use crate::state::with_state;

const SPLIT_COLORS: [u32; 6] = [0x3584e4, 0x26a269, 0xe66100, 0xc061cb, 0x2190a4, 0xed333b];

thread_local! {
    static THEME_ICONS: RefCell<HashMap<String, Option<PathBuf>>> = RefCell::default();
}

/// The file of a desktop icon, for icons that a connection names.
fn theme_icon(name: &str) -> Option<PathBuf> {
    if name.contains('/') || name.is_empty() {
        return None;
    }
    if let Some(hit) = THEME_ICONS.with_borrow(|c| c.get(name).cloned()) {
        return hit;
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        roots.push(home.join(".local/share/icons"));
    }
    roots.push("/usr/share/icons".into());
    let mut found = None;
    'all: for root in roots {
        let mut themes: Vec<PathBuf> =
            std::fs::read_dir(&root).into_iter().flatten().flatten().map(|e| e.path()).collect();
        // The base theme is asked last, so the user's theme wins.
        themes.sort_by_key(|t| t.ends_with("hicolor"));
        for theme in themes {
            for size in ["scalable", "symbolic", "64x64", "48x48", "32x32", "24x24", "16x16"] {
                for kind in ["apps", "places", "devices", "status", "actions", "mimetypes", "categories"] {
                    for ext in ["svg", "png"] {
                        for dir in [theme.join(size).join(kind), theme.join(kind).join(size)] {
                            let f = dir.join(format!("{name}.{ext}"));
                            if f.is_file() {
                                found = Some(f);
                                break 'all;
                            }
                        }
                    }
                }
            }
        }
    }
    THEME_ICONS.with_borrow_mut(|c| c.insert(name.to_string(), found.clone()));
    found
}

/// An icon that is an emoji, a named icon or a file of the icon theme.
pub fn item_icon(name: &str, size: f32, color: Hsla) -> AnyElement {
    let name = name.trim();
    if rustconn_core::dialog_utils::is_glyph_icon(name) {
        return div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(size + 2.))
            .text_size(px(size * 0.9))
            .line_height(px(size + 2.))
            .child(name.to_string())
            .into_any_element();
    }
    if has_icon(name) {
        return icon(name, size, color).into_any_element();
    }
    match theme_icon(name) {
        Some(f) if name.ends_with("-symbolic") => svg()
            .external_path(f.display().to_string())
            .size(px(size))
            .flex_none()
            .text_color(color)
            .into_any_element(),
        Some(f) => img(f).size(px(size)).flex_none().into_any_element(),
        None => icon("terminal", size, color).into_any_element(),
    }
}
/// The icon a connection has, or the one of its protocol.
pub fn connection_icon(custom: &str, protocol: &str, size: f32, color: Hsla) -> AnyElement {
    let c = custom.trim();
    if c.is_empty()
        || !(rustconn_core::dialog_utils::is_glyph_icon(c) || has_icon(c) || theme_icon(c).is_some())
    {
        return icon(protocol_icon(protocol), size, color).into_any_element();
    }
    item_icon(c, size, color)
}

/// A dragged row.
#[derive(Clone)]
pub struct DragRow {
    group: bool,
    id: String,
    name: String,
}
impl Render for DragRow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = pal();
        div()
            .px(px(10.))
            .py(px(5.))
            .rounded(R_CONTROL)
            .bg(p.popover)
            .border_1()
            .border_color(p.line)
            .text_color(p.fg)
            .text_size(px(14.))
            .child(self.name.clone())
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Drop {
    Before,
    After,
    Into,
}

/// The entries of a Copy submenu.
pub fn copy_items(v: &MainView, conn: Uuid) -> Option<Item> {
    let w = v.win.as_ref()?;
    let entries = with_state(&w.state, |s| {
        s.get_connection(conn).map(crate::window::copy_field_actions::copy_menu_entries)
    })?;
    let mut items = Vec::new();
    let mut before = false;
    for e in entries {
        if e.is_property && !before && !items.is_empty() {
            items.push(Item::sep());
        }
        before = e.is_property;
        let a = format!("copy-connection-field::{}", e.target);
        items.push(Item::call(e.label, move || run_action(&a)));
    }
    (!items.is_empty()).then(|| Item::sub("Copy", items))
}

fn filter_text(filters: &std::collections::HashSet<&'static str>) -> String {
    let mut f: Vec<&str> = filters.iter().copied().collect();
    match f.as_slice() {
        [] => String::new(),
        ["SSH"] => "protocols:ssh,mosh".into(),
        [one] => format!("protocol:{}", one.to_lowercase()),
        _ => {
            if f.contains(&"SSH") {
                f.push("MOSH");
            }
            f.sort_unstable();
            format!("protocols:{}", f.join(","))
        }
    }
}

/// The size of the names in the tree.
fn text_size(s: rustconn_core::config::settings::SidebarFontSize) -> f32 {
    use rustconn_core::config::settings::SidebarFontSize as S;
    match s {
        S::Small => 12.,
        S::Medium => 14.,
        S::Large => 16.,
    }
}
fn save_searches(v: &MainView, list: Vec<rustconn_core::search::saved::SavedSearch>) {
    if let Some(w) = &v.win
        && let Ok(mut s) = w.state.try_borrow_mut()
    {
        s.settings_mut().ui.saved_searches = list;
        if let Err(e) = s.save_settings() {
            crate::toast::show_error_toast_on_active_window(&e);
        }
    }
}

impl MainView {
    pub fn set_query(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let t = text.to_string();
        self.search.update(cx, |s, cx| s.set_value(t, window, cx));
        if let Some(w) = &self.win {
            *w.sidebar.query.borrow_mut() = text.to_string();
        }
        cx.notify();
    }
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(w) = &self.win {
            w.sidebar.visible.set(true);
            w.sidebar.search_open.set(true);
        }
        let f = self.search.read(cx).focus_handle(cx);
        f.focus(window, cx);
        self.area = Area::Search;
        cx.notify();
    }
    pub(super) fn on_search(&mut self, e: &InputEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(w) = self.win.clone() else { return };
        let text = self.search.read(cx).value().to_string();
        match e {
            InputEvent::Focus => self.area = Area::Search,
            InputEvent::Change => {
                if text == "?" {
                    self.set_query_later(String::new());
                    super::dialogs::search_help();
                } else {
                    *w.sidebar.query.borrow_mut() = text;
                    self.history_at = None;
                }
            }
            InputEvent::PressEnter { .. } => {
                if text.is_empty() {
                    return;
                }
                if let Ok(mut s) = w.state.try_borrow_mut() {
                    s.settings_mut().ui.add_search_history(&text);
                    let _ = s.save_settings();
                }
                let rows = with_state(&w.state, |s| w.sidebar.rows(s));
                let row = rows.iter().find(|r| w.sidebar.is_selected(&r.id)).or(rows.first());
                if let Some(id) = row.and_then(Row::uuid) {
                    w.sidebar.select(&id.to_string());
                    w.activate_connection(id, false);
                }
            }
            _ => {}
        }
        cx.notify();
    }
    fn set_query_later(&self, text: String) {
        super::post(move |v, window, cx| v.set_query(&text, window, cx));
    }
    /// Keys in the search field. True when the key is used up.
    pub(super) fn search_key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(w) = self.win.clone() else { return false };
        if k.modifiers.modified() {
            return false;
        }
        let history = with_state(&w.state, |s| s.settings().ui.search_history.clone());
        match k.key.as_str() {
            "escape" => {
                self.set_query("", window, cx);
                w.sidebar.filters.borrow_mut().clear();
                w.sidebar.search_open.set(false);
                self.focus_tree(window, cx);
                true
            }
            "up" if !history.is_empty() => {
                let at = self.history_at.map_or(0, |h| (h + 1).min(history.len() - 1));
                self.set_query(&history[at].clone(), window, cx);
                self.history_at = Some(at);
                true
            }
            "down" => {
                match self.history_at {
                    Some(0) => {
                        self.set_query("", window, cx);
                        self.history_at = None;
                    }
                    Some(n) => {
                        self.set_query(&history[n - 1].clone(), window, cx);
                        self.history_at = Some(n - 1);
                    }
                    None if self.search.read(cx).value().is_empty() && !history.is_empty() => {
                        let at = point(px(16.), px(130.));
                        let items = history
                            .iter()
                            .map(|q| {
                                let q = q.clone();
                                Item::call(q.clone(), move || {
                                    let q = q.clone();
                                    super::post(move |v, window, cx| v.set_query(&q, window, cx));
                                })
                            })
                            .collect();
                        self.open_menu(items, at, cx);
                    }
                    None => self.focus_tree(window, cx),
                }
                true
            }
            _ => false,
        }
    }
    pub fn focus_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.area = Area::Sidebar;
        self.focus.focus(window, cx);
        if let Some(w) = &self.win
            && w.sidebar.selected.borrow().is_empty()
        {
            let rows = with_state(&w.state, |s| w.sidebar.rows(s));
            if let Some(r) = rows.first() {
                w.sidebar.select(&r.id);
            }
        }
        cx.notify();
    }

    fn filter_items(&self) -> Vec<Item> {
        let Some(w) = &self.win else { return vec![] };
        let on = w.sidebar.filters.borrow().clone();
        let mut items: Vec<Item> = [
            "SSH", "RDP", "VNC", "SPICE", "Telnet", "WinRM", "Serial", "ZeroTrust", "Kubernetes", "Web",
        ]
        .into_iter()
        .map(|key| {
            Item::call(i18n(key), move || {
                super::post(move |v, window, cx| {
                    let Some(w) = v.win.clone() else { return };
                    {
                        let mut f = w.sidebar.filters.borrow_mut();
                        if !f.remove(key) {
                            f.insert(key);
                        }
                    }
                    let text = filter_text(&w.sidebar.filters.borrow());
                    v.set_query(&text, window, cx);
                    // The list stays open, so several can be chosen.
                    let (items, at) = (v.filter_items(), v.filter_at);
                    v.open_menu(items, at, cx);
                });
            })
            .check(on.contains(key))
        })
        .collect();
        items.push(Item::sep());
        items.push(Item::head(i18n("Saved searches")));
        let saved = with_state(&w.state, |s| s.settings().ui.saved_searches.clone());
        if saved.is_empty() {
            items.push(Item::call(i18n("No saved searches yet"), || {}).enabled(false));
        }
        for s in saved.clone() {
            let (q, id, name) = (s.query.clone(), s.id, s.name.clone());
            let (n2, n3, all) = (name.clone(), name.clone(), saved.clone());
            let all2 = saved.clone();
            items.push(
                Item::sub(
                    &name,
                    vec![
                        Item::call(i18n("Search"), move || {
                            let q = q.clone();
                            super::post(move |v, window, cx| {
                                v.set_query(&q, window, cx);
                                v.focus_search(window, cx);
                            });
                        })
                        .icon("search"),
                        Item::call(i18n("Rename"), move || {
                            let all = all.clone();
                            super::dialogs::ask_text(
                                &i18n("Rename Saved Search"),
                                "",
                                &i18n("Rename"),
                                &n2,
                                move |t| rename_saved_search(&mut all.clone(), id, t).map_err(|e| e.to_string()),
                                move |t| {
                                    super::post(move |v, _, _| {
                                        let mut l = v.saved_searches();
                                        if rename_saved_search(&mut l, id, &t).is_ok() {
                                            save_searches(v, l);
                                        }
                                    });
                                },
                            );
                        })
                        .icon("pencil"),
                        Item::call(i18n("Delete"), move || {
                            let all = all2.clone();
                            super::alert(
                                &i18n("Delete saved search?"),
                                &i18n_f("“{}” will be removed. Your connections are not affected.", &[&n3]),
                                vec![
                                    ("cancel", i18n("Cancel"), Look::Default),
                                    ("delete", i18n("Delete"), Look::Destructive),
                                ],
                                move |r| {
                                    if r == "delete" {
                                        let mut l = all;
                                        if remove_saved_search(&mut l, id) {
                                            super::post(move |v, _, _| save_searches(v, l));
                                        }
                                    }
                                },
                            );
                        })
                        .icon("trash-2"),
                    ],
                )
                .icon("bookmark"),
            );
        }
        let query = w.sidebar.query.borrow().trim().to_string();
        let on = !query.is_empty();
        items.push(
            Item::call(i18n("Save Current Search…"), move || {
                let (l, q, q2) = (saved.clone(), query.clone(), query.clone());
                super::dialogs::ask_text(
                    &i18n("Save Search"),
                    "",
                    &i18n("Save"),
                    "",
                    move |t| add_saved_search(&mut l.clone(), t, &q).map(|_| ()).map_err(|e| e.to_string()),
                    move |t| {
                        super::post(move |v, _, _| {
                            let mut l = v.saved_searches();
                            if add_saved_search(&mut l, &t, &q2).is_ok() {
                                save_searches(v, l);
                            }
                        });
                    },
                );
            })
            .enabled(on),
        );
        items
    }
    fn saved_searches(&self) -> Vec<rustconn_core::search::saved::SavedSearch> {
        self.win
            .as_ref()
            .map(|w| with_state(&w.state, |s| s.settings().ui.saved_searches.clone()))
            .unwrap_or_default()
    }

    // ---- context menus -----------------------------------------------------------

    fn row_menu(&self, row: &Row) -> Vec<Item> {
        let act = Item::action;
        let with = |label: &str, name: &str, target: &str| Item::action(label, &format!("{name}::{target}"));
        match row.kind {
            RowKind::Favorites => return vec![],
            RowKind::Trash => return vec![act("Empty Trash", "empty-trash")],
            RowKind::Trashed => {
                let Some((kind, id)) = parse_trash_item_id(&row.id) else { return vec![] };
                let t = restore_target(kind, id);
                return vec![
                    with("Restore", "undo-delete", &t),
                    Item::sep(),
                    with("Delete Permanently…", "purge-trash-item", &t),
                ];
            }
            RowKind::Group => {
                let import = row.sync_mode == "import";
                let mut v = vec![
                    act("Connect All", "connect-all-in-group"),
                    act("Run Local Script…", "run-local-script"),
                    Item::sep(),
                ];
                if !import {
                    v.extend([
                        act("New Connection in Group", "new-connection-in-group"),
                        act("New Subgroup", "new-subgroup"),
                        Item::sep(),
                    ]);
                }
                v.push(act("Rename…", "rename-item").accel("F2"));
                if !import {
                    v.push(act("Move to Group…", "move-to-group").accel("<Control>m"));
                    if !row.dynamic {
                        v.push(act("Duplicate", "duplicate-group"));
                    }
                }
                v.push(act("Edit", "edit-connection").accel("<Control>e"));
                if row.sync_mode == "master" || import {
                    v.extend([Item::sep(), act("Sync Now", "sync-now")]);
                } else if row.root {
                    v.extend([Item::sep(), act("Enable Cloud Sync…", "edit-connection")]);
                }
                if row.dynamic {
                    v.extend([Item::sep(), act("Refresh Dynamic Folder", "refresh-dynamic-folder")]);
                }
                if !import {
                    v.extend([Item::sep(), act("Delete", "delete-connection").accel("Delete")]);
                }
                return v;
            }
            RowKind::Connection => {}
        }
        let Some(w) = &self.win else { return vec![] };
        let (id, proto) = (row.id.as_str(), row.protocol.as_str());
        let uuid = row.uuid().unwrap_or_default();
        let nb = &w.terminal_notebook;
        let sessions: Vec<Uuid> =
            nb.live_sessions().iter().filter(|s| s.connection_id == uuid).map(|s| s.id).collect();
        let ssh = proto == "ssh" || proto == "sftp";
        let connected = row.status == "connected";
        let multi = connected && sessions.len() > 1;
        let external = row.indicators.external_session;
        let recording = connected && sessions.iter().any(|s| nb.is_recording(*s));
        let mut v = Vec::new();
        if external {
            v.push(act("Disconnect", "external-disconnect"));
        }
        v.push(act(if connected { "Show Session" } else { "Connect" }, "connect").accel("Return"));
        v.push(act(if row.pinned { "Remove from Favorites" } else { "Add to Favorites" }, "toggle-pin"));
        if connected && !multi && !external {
            v.push(act("Disconnect", "split-close-connection"));
        }
        v.push(Item::sep());
        v.push(act("Edit", "edit-connection").accel("<Control>e"));
        v.push(act("Rename…", "rename-item").accel("F2"));
        v.push(Item::sub(
            "Duplicate",
            vec![
                act("Duplicate", "duplicate-connection").accel("<Control>d"),
                act("Duplicate as Range…", "duplicate-as-range"),
                act("Duplicate via Wizard…", "duplicate-via-wizard"),
            ],
        ));
        v.push(act("Move to Group…", "move-to-group").accel("<Control>m"));
        v.push(Item::sep());
        v.extend(copy_items(self, uuid));
        if ssh {
            v.push(act("Open SFTP", "open-sftp"));
        }
        let mut tools = vec![
            act("Execute Snippet…", "run-snippet-for-connection"),
            act("Session Log…", "show-connection-log"),
        ];
        if proto == "ssh" || proto == "winrm" {
            tools.push(act("Run Local Script…", "run-local-script"));
        }
        if ssh {
            tools.push(with("Edit Remote File…", "edit-connection-file", id));
        }
        v.push(Item::sub("Tools", tools));
        let mut trouble = vec![
            with("Diagnose Connection…", "diagnose-connection", id),
            act("Check if Online", "check-host-online"),
        ];
        if row.wol {
            trouble.push(act("Wake-on-LAN", "wake-on-lan"));
        }
        if !connected && !external {
            trouble.push(with("Refresh Credentials and Reconnect", "refresh-credentials-reconnect", id));
        }
        v.push(Item::sub("Troubleshoot", trouble));
        if proto == "ssh" {
            v.push(act("Set Up Key Authentication…", "set-up-key-auth"));
        }
        if row.browser_tunnel {
            v.push(act("Open Browser via Tunnel", "open-browser-via-tunnel"));
        }
        let mut session = Vec::new();
        if connected || external {
            session.push(act("Open New Session", "open-new-session"));
        }
        if connected && !multi {
            if let Some(tab) = sessions.first().and_then(|s| nb.tab_of(*s)).filter(|t| t.is_split()) {
                let first = tab.sessions().first() == sessions.first();
                session.push(act(if first { "Remove Split" } else { "Move to Own Tab" }, "split-pop-connection"));
            }
            session.push(act("Move to New Window", "connection-detach"));
            if !external {
                session.push(with("Share Session (read-only)", "share-connection-session", id));
                session.push(with("Record Script…", "record-connection-script", id));
            }
        }
        if connected {
            session.push(if recording {
                act("Stop Recording", "stop-recording")
            } else {
                act("Start Recording", "start-recording")
            });
        }
        if connected && !multi && !external {
            session.push(Item::sep());
            session.push(act("Disconnect", "split-close-connection"));
        }
        if !session.is_empty() {
            v.push(Item::sub("Session", session));
        }
        if external {
            v.extend([Item::sep(), act("Stop Tracking", "external-stop-tracking")]);
        }
        v.extend([Item::sep(), act("Delete", "delete-connection").accel("Delete")]);
        v
    }
    fn open_row_menu(&mut self, row: &Row, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(w) = self.win.clone() else { return };
        let many = w.sidebar.multi.get() && w.sidebar.selected.borrow().len() > 1;
        let items = if many && w.sidebar.is_selected(&row.id) {
            vec![
                Item::action("Run Local Script…", "run-local-script"),
                Item::action("Move to Group", "move-selected-to-group"),
                Item::action("Batch Edit", "batch-edit-selected"),
                Item::sep(),
                Item::action("Delete Selected", "delete-selected"),
            ]
        } else {
            w.sidebar.select(&row.id);
            self.row_menu(row)
        };
        if !items.is_empty() {
            self.open_menu(items, at, cx);
        }
    }

    // ---- keys ------------------------------------------------------------------------

    /// Keys while the list has the focus. True when the key is used up.
    /// The sidebar width that shows every visible name in full.
    pub fn sidebar_content_width(&self, window: &Window) -> Option<f32> {
        let w = self.win.as_ref()?;
        let (rows, size) = with_state(&w.state, |s| (w.sidebar.rows(s), s.settings().ui.sidebar_font_size));
        let size = px(text_size(size));
        let style = window.text_style();
        rows.iter()
            .map(|r| {
                let run = style.to_run(r.name.len());
                let text = window.text_system().shape_line(r.name.clone().into(), size, &[run], None);
                let marks = [r.pinned, !r.is_group() && !r.description.trim().is_empty()];
                let marks = marks.iter().filter(|m| **m).count() as f32 * 19.;
                // Indent, arrow, icon, status mark, their gaps and the padding.
                f32::from(text.width) + r.depth as f32 * 18. + 100. + marks
            })
            .reduce(f32::max)
            .map(f32::ceil)
    }
    pub(super) fn tree_key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(w) = self.win.clone() else { return false };
        let sb = &w.sidebar;
        let rows = with_state(&w.state, |s| sb.rows(s));
        let last = sb.selected.borrow().last().cloned();
        let at = last.and_then(|l| rows.iter().position(|r| r.id == l));
        let several = sb.multi.get() && sb.selected.borrow().len() > 1;
        let m = &k.modifiers;
        let mut go = |to: usize, cx: &mut Context<Self>| {
            if let Some(r) = rows.get(to) {
                if sb.multi.get() && m.shift {
                    if !sb.is_selected(&r.id) {
                        sb.toggle_selected(&r.id);
                    }
                } else {
                    sb.select(&r.id);
                }
                self.tree_scroll.scroll_to_item(to, ScrollStrategy::Center);
                cx.notify();
            }
        };
        if m.control && !m.alt && !m.shift {
            match k.key.as_str() {
                "e" | "d" | "m" if several => {}
                "e" => run_action("edit-connection"),
                "d" => run_action("duplicate-connection"),
                "m" => run_action("move-to-group"),
                "c" => run_action("copy-connection"),
                "v" => run_action("paste-connection"),
                "a" if sb.multi.get() => run_action("select-all"),
                _ => return false,
            }
            return true;
        }
        if m.control || m.alt || m.platform {
            return false;
        }
        match k.key.as_str() {
            "down" => go(at.map_or(0, |a| a + 1), cx),
            "up" => go(at.map_or(0, |a| a.saturating_sub(1)), cx),
            "home" => go(0, cx),
            "end" => go(rows.len().saturating_sub(1), cx),
            "pagedown" => go((at.unwrap_or(0) + 12).min(rows.len().saturating_sub(1)), cx),
            "pageup" => go(at.unwrap_or(0).saturating_sub(12), cx),
            "right" => {
                if let Some(r) = at.and_then(|a| rows.get(a))
                    && r.is_group()
                {
                    if sb.is_open(r) {
                        go(at.unwrap_or(0) + 1, cx);
                    } else {
                        sb.set_open(r, true);
                    }
                }
            }
            "left" => {
                if let Some(a) = at {
                    let r = &rows[a];
                    if r.is_group() && sb.is_open(r) && !sb.is_searching() {
                        sb.set_open(r, false);
                    } else if let Some(up) = rows[..a].iter().rposition(|x| x.depth < r.depth) {
                        go(up, cx);
                    }
                }
            }
            "enter" => {
                if let Some(r) = at.and_then(|a| rows.get(a)) {
                    self.activate_row(r, m.shift, cx);
                }
            }
            "space" if sb.multi.get() => {}
            "delete" => run_action(if several { "delete-selected" } else { "delete-connection" }),
            "f2" if several => {}
            "f2" => run_action("rename-item"),
            "escape" if sb.multi.get() => run_action("group-operations"),
            "escape" => {
                self.area = Area::Session;
                cx.notify();
            }
            "menu" | "f10" if k.key == "menu" || m.shift => {
                if let Some(r) = at.and_then(|a| rows.get(a)) {
                    let p = point(px(80.), window.mouse_position().y.max(px(120.)));
                    self.open_row_menu(&r.clone(), p, cx);
                }
            }
            _ => return false,
        }
        true
    }
    fn activate_row(&mut self, r: &Row, force_new: bool, cx: &mut Context<Self>) {
        let Some(w) = self.win.clone() else { return };
        if r.is_group() {
            w.sidebar.set_open(r, !w.sidebar.is_open(r));
        } else if r.kind == RowKind::Connection
            && let Some(id) = r.uuid()
        {
            self.area = Area::Session;
            w.activate_connection(id, force_new);
        }
        cx.notify();
    }

    // ---- drawing ------------------------------------------------------------------------

    pub(super) fn render_sidebar(&mut self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = pal();
        let Some(w) = self.win.clone() else { return div().into_any_element() };
        let sb = w.sidebar.clone();
        let (filters_on, smart_on, compact, margin, text) = with_state(&w.state, |s| {
            let ui = &s.settings().ui;
            (
                ui.show_protocol_filters,
                ui.show_smart_folders,
                ui.compact_ui,
                ui.sidebar_row_margin.min(12) as f32,
                text_size(ui.sidebar_font_size),
            )
        });
        let row_h = 16. + 2. * margin + (text - 14.) - if compact { 4. } else { 0. };
        let rows = with_state(&w.state, |s| sb.rows(s));
        let searching = sb.is_searching();
        let n = rows.len();
        let empty = n == 0;
        // Tabs with several panes mark their connections with a color.
        let marks: HashMap<Uuid, u32> = {
            let nb = &w.terminal_notebook;
            let tabs = nb.tabs.borrow();
            tabs.iter()
                .filter(|t| t.is_split())
                .enumerate()
                .flat_map(|(i, t)| {
                    t.sessions()
                        .into_iter()
                        .filter_map(|s| nb.get_session_info(s))
                        .map(move |x| (x.connection_id, SPLIT_COLORS[i % 6]))
                })
                .collect()
        };
        let rows = std::rc::Rc::new(rows);
        let list_rows = rows.clone();
        let query = sb.query.borrow().clone();
        let list = uniform_list(
            "tree",
            n,
            cx.processor(move |v: &mut Self, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|i| list_rows.get(i).map(|r| v.tree_row(i, r, row_h, text, &marks, &query, cx)))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.tree_scroll)
        .flex_1()
        .min_h_0()
        .w_full();
        let menu_items = |_: &mut Self| {
            vec![
                Item::action("New Connection", "new-connection"),
                Item::action("New Connection (Advanced)…", "new-connection-advanced"),
                Item::action("New Group", "new-group"),
                Item::sep(),
                Item::action("Manage Clusters", "manage-clusters"),
                Item::action("Manage Workspaces", "manage-workspaces"),
                Item::action("Manage Snippets", "manage-snippets"),
                Item::sep(),
                Item::action("Quick Connect", "quick-connect"),
                Item::action("Import…", "import"),
                Item::action("Export…", "export"),
                Item::sep(),
                Item::action("Sort by Name", "sort-connections"),
                Item::action("Sort by Recent Use", "sort-recent"),
            ]
        };
        let header = self
            .drag_area("sidebar-header", cx)
            .flex()
            .flex_none()
            .items_center()
            .h(px(47.))
            .px(px(6.))
            .bg(p.header)
            .border_b_1()
            .border_color(p.line)
            .child(
                super::flat_button("side-search", "search")
                    .when(sb.search_open.get(), |d| d.bg(p.button))
                    .tooltip(tip(super::with_accel("Search", "search")))
                    .on_click(cx.listener(|v, _, window, cx| {
                        let Some(w) = v.win.clone() else { return };
                        if w.sidebar.search_open.get() {
                            v.set_query("", window, cx);
                            w.sidebar.search_open.set(false);
                            w.sidebar.filters.borrow_mut().clear();
                            v.focus_tree(window, cx);
                        } else {
                            v.focus_search(window, cx);
                        }
                    })),
            )
            .child(div().flex_1().text_center().font_weight(FontWeight::BOLD).child(i18n("Connections")))
            .child(menu_button("side-menu", "ellipsis-vertical", i18n("Connection Menu"), cx, menu_items));
        let search = sb.search_open.get().then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .px(px(8.))
                .py(px(6.))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .h(px(34.))
                        .px(px(9.))
                        .rounded(R_CONTROL)
                        .bg(p.button)
                        .child(icon("search", 16., p.dim))
                        .child(Input::new(&self.search).appearance(false).cleanable(true).w_full().px(px(0.))),
                )
                .when(filters_on, |d| {
                    let on = !sb.filters.borrow().is_empty();
                    let text = if on { "Filter by protocol (filters active)" } else { "Filter by protocol" };
                    d.child(
                        super::flat_button("side-filter", "funnel")
                            .when(on, |d| d.bg(fade(p.accent, 0.3)))
                            .tooltip(tip(i18n(text)))
                            .on_click(cx.listener(|v, e: &ClickEvent, _, cx| {
                                v.filter_at = e.position() + point(px(-12.), px(14.));
                                let (items, at) = (v.filter_items(), v.filter_at);
                                v.open_menu(items, at, cx);
                            })),
                    )
                })
        });
        let selection = sb.multi.get().then(|| {
            let count = sb.selected.borrow().len();
            let b = |id: &'static str, name: &str, hint: &str, action: &'static str, on: bool| {
                super::flat_button(id, name)
                    .tooltip(tip(i18n(hint)))
                    .when(!on, |d| d.opacity(0.4))
                    .when(on, |d| d.on_click(move |_, _, _| run_action(action)))
            };
            div()
                .flex()
                .flex_none()
                .flex_col()
                .px(px(8.))
                .pb(px(4.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.dim)
                        .child(i18n_f("Selected: {}", &[&count.to_string()])),
                )
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(b("ms-group", "folder-plus", "New Group", "new-group", true))
                        .child(b("ms-move", "folder-input", "Move to Group", "move-selected-to-group", count > 0))
                        .child(b("ms-edit", "pencil", "Batch Edit", "batch-edit-selected", count > 0))
                        .child(b("ms-all", "list-checks", "Select All", "select-all", true))
                        .child(b("ms-none", "eraser", "Clear Selection", "clear-selection", count > 0))
                        .child(b("ms-del", "trash-2", "Delete Selected", "delete-selected", count > 0)),
                )
        });
        let body = if empty {
            let (name, title, text) = if searching {
                ("search", "No results", "")
            } else {
                ("server", "No Connections Yet", "Add a connection or import existing ones.")
            };
            div()
                .id("tree-empty")
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .p(px(20.))
                .child(icon(name, 56., p.dim))
                .child(
                    div().text_size(px(17.)).text_center().font_weight(FontWeight::EXTRA_BOLD).child(i18n(title)),
                )
                .when(!text.is_empty(), |d| {
                    d.child(div().text_center().text_color(p.dim).child(i18n(text)))
                })
                .into_any_element()
        } else {
            list.into_any_element()
        };
        let area = div()
            .id("tree-area")
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px(px(6.))
            .child(body)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, window, cx| v.focus_tree(window, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|v, e: &MouseDownEvent, _, cx| {
                    v.open_menu(
                        vec![
                            Item::action("Quick Connect", "quick-connect"),
                            Item::action("New Connection", "new-connection"),
                            Item::action("New Group", "new-group"),
                            Item::action("New Smart Folder", "new-smart-folder"),
                            Item::sep(),
                            Item::action("Import…", "import"),
                            Item::action("Export…", "export"),
                        ],
                        e.position,
                        cx,
                    );
                }),
            )
            .on_drag_move::<DragRow>(cx.listener(|v, e: &DragMoveEvent<DragRow>, _, cx| {
                if !e.bounds.contains(&e.event.position) && v.drop_at.take().is_some() {
                    cx.notify();
                }
            }));
        let smart = smart_on.then(|| self.smart_folders(cx));
        let (secret_icon, secret_color, secret_text) = self.secret_button();
        let bottom = |id: &'static str, name: &str, hint: String, action: &'static str, on: bool, color: Hsla| {
            super::flat_button_colored(id, name, color)
                .when(on, |d| d.bg(p.button))
                .tooltip(tip(hint))
                .on_click(move |_, _, _| run_action(action))
        };
        let toolbar = div()
            .flex()
            .flex_none()
            .justify_around()
            .py(px(5.))
            .px(px(6.))
            .border_t_1()
            .border_color(p.line)
            .child(bottom("sb-hist", "history", i18n("Connection History"), "show-history", false, p.fg))
            .child(bottom("sb-sel", "check", i18n("Select Connections"), "group-operations", sb.multi.get(), p.fg))
            .child(bottom("sb-az", "arrow-down-narrow-wide", i18n("Sort Alphabetically"), "sort-connections", false, p.fg))
            .child(bottom("sb-rec", "arrow-down-wide-narrow", i18n("Sort by recent usage"), "sort-recent", false, p.fg))
            .child(bottom("sb-key", secret_icon, secret_text, "open-keepass", false, secret_color))
            .child(bottom("sb-smart", "file", i18n("Toggle smart folders"), "toggle-smart-folders", smart_on, p.fg));
        let _ = window;
        div()
            .flex()
            .flex_col()
            .flex_none()
            .h_full()
            .w(px(width))
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.line)
            .child(header)
            .children(search)
            .children(selection)
            .child(area)
            .children(smart)
            .child(toolbar)
            .into_any_element()
    }

    fn secret_button(&self) -> (&'static str, Hsla, String) {
        use BackendLockState as S;
        let p = pal();
        let state = self.win.as_ref().and_then(|w| w.sidebar.secret_state.borrow().clone());
        let Some((state, b)) = state else { return ("key-round", p.dim, i18n("Open password vault")) };
        let b = [b.as_str()];
        let (text, color, name) = match state {
            S::Unlocked => (i18n_f("{}: unlocked. Click to open the password manager", &b), p.ok, "key-round"),
            S::Ready => (i18n_f("{}: ready. Click to open the password manager", &b), p.ok, "key-round"),
            S::Locked => (i18n_f("{} is locked. Click to unlock", &b), p.warn, "lock"),
            S::Unlocking => (i18n_f("Unlocking {}…", &b), p.warn, "loader"),
            S::NeedsSetup => (i18n_f("{} needs setup. Click to open Settings", &b), p.warn, "triangle-alert"),
            S::Unavailable => (i18n_f("{} is unavailable. Click to open Settings", &b), p.error, "circle-x"),
            S::Checking => (i18n_f("Checking {}…", &b), p.dim, "loader"),
            S::Disabled => (i18n("Password vault is turned off. Click to open Settings"), p.dim, "ban"),
        };
        (name, color, text)
    }

    fn tree_row(
        &mut self,
        i: usize,
        r: &Row,
        h: f32,
        text: f32,
        marks: &HashMap<Uuid, u32>,
        query: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = pal();
        let Some(w) = self.win.clone() else { return div().into_any_element() };
        let sb = &w.sidebar;
        let selected = sb.is_selected(&r.id);
        let group = r.is_group();
        let mut label = StyledText::new(r.name.clone());
        let q = query.trim().to_lowercase();
        if !q.is_empty() && !q.contains(':') && !q.starts_with(['#', '@']) {
            let low = r.name.to_lowercase();
            if low.len() == r.name.len()
                && let Some(at) = low.find(&q)
            {
                label = label.with_highlights(vec![(
                    at..at + q.len(),
                    HighlightStyle { font_weight: Some(FontWeight::EXTRA_BOLD), ..Default::default() },
                )]);
            }
        }
        let glyph = match r.kind {
            RowKind::Connection => connection_icon(&r.icon, &r.protocol, 16., p.fg),
            _ if r.icon.trim().is_empty() => icon("folder", 16., p.fg).into_any_element(),
            _ => item_icon(&r.icon, 16., p.fg),
        };
        let status = match r.status.as_str() {
            "connected" => Some(("check", p.ok)),
            "connecting" => Some(("arrow-up-down", p.warn)),
            "failed" => Some(("circle-x", p.error)),
            _ => None,
        };
        let env = rustconn_core::models::Environment::from_label(&r.environment);
        let badge = crate::environment_ui::short_badge(&env);
        let mut hint = r.name.clone();
        if r.children > 0 {
            hint.push_str(&format!(" ({})", r.children));
        }
        if !r.host.is_empty() && r.host != r.name {
            hint.push_str(&format!("\n{}", r.host));
        }
        for extra in [
            crate::environment_ui::description_line(&env).unwrap_or_default(),
            r.description.chars().take(300).collect(),
        ] {
            if !extra.trim().is_empty() {
                hint.push_str(&format!("\n{}", extra.trim()));
            }
        }
        let sync = match (r.sync_mode, r.sync_error.is_empty()) {
            ("none", _) => None,
            (_, false) => {
                hint.push_str(&format!("\n{}", i18n_f("Sync error: {}", &[&r.sync_error])));
                Some(("triangle-alert", p.error))
            }
            (m, true) => {
                let t = if m == "master" { "Master — synced to cloud" } else { "Import — synced from cloud" };
                hint.push_str(&format!("\n{}", i18n(t)));
                Some(("refresh-cw", p.dim))
            }
        };
        let mark = r.uuid().and_then(|u| marks.get(&u).copied()).filter(|_| !group);
        let drop = self.drop_at.as_ref().filter(|d| d.0 == i).map(|d| d.1);
        let can_drag = matches!(r.kind, RowKind::Group | RowKind::Connection) && !r.in_favorites;
        let (r1, r2, r3, r4) = (r.clone(), r.clone(), r.clone(), r.clone());
        div()
            .id(("row", i))
            .relative()
            .flex()
            .items_center()
            .w_full()
            .h(px(h))
            .text_size(px(text))
            .pl(px(6. + r.depth as f32 * 18.))
            .pr(px(8.))
            .gap(px(7.))
            .rounded(R_CONTROL)
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .when(selected, |d| {
                let own = self.area == Area::Sidebar;
                d.bg(if own { p.tint(0.32) } else { p.button }).border_color(if own { p.accent } else { p.outline })
            })
            .when(!selected, |d| d.hover(|s| s.bg(p.hover)))
            .when(drop == Some(Drop::Into), |d| d.bg(fade(p.accent, 0.3)))
            .child(
                div()
                    .id(("chev", i))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(18.))
                    .when(group && !sb.is_searching(), |d| {
                        d.child(icon(if r.expanded { "chevron-down" } else { "chevron-right" }, 14., p.fg))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(w) = &v.win {
                                    w.sidebar.set_open(&r1, !w.sidebar.is_open(&r1));
                                }
                            }))
                    }),
            )
            .child(glyph)
            .when_some(status, |d, (n, c)| d.child(icon(n, 12., c)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(r.kind == RowKind::Trashed, |d| d.text_color(p.dim))
                    .child(label),
            )
            .when_some(badge, |d, b| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .rounded(R_CONTROL)
                        .bg(fade(p.error, 0.2))
                        .text_color(p.error)
                        .text_size(px(11.))
                        .font_weight(FontWeight::BOLD)
                        .child(b),
                )
            })
            .when(r.pinned && !r.in_favorites, |d| d.child(icon("star", 12., p.warn)))
            .when(!group && !r.description.trim().is_empty(), |d| d.child(icon("file", 12., p.dim)))
            .when(r.indicators.recording, |d| d.child(icon("circle-dot", 11., p.error)))
            .when(r.indicators.external_session, |d| d.child(icon("app-window", 12., p.dim)))
            .when_some(sync, |d, (n, c)| d.child(icon(n, 13., c)))
            .when_some(mark, |d, c| d.child(div().flex_none().size(px(9.)).rounded(px(2.)).bg(hex(c))))
            .when(sb.multi.get() && !matches!(r.kind, RowKind::Favorites | RowKind::Trash), |d| {
                d.child(super::style::check_view(selected))
            })
            .when(matches!(drop, Some(Drop::Before | Drop::After)), |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(10. + r.depth as f32 * 18.))
                        .right_0()
                        .h(px(2.))
                        .bg(p.accent)
                        .when(drop == Some(Drop::Before), |d| d.top_0())
                        .when(drop == Some(Drop::After), |d| d.bottom_0()),
                )
            })
            .tooltip(tip(hint))
            .on_click(cx.listener(move |v, e: &ClickEvent, window, cx| {
                cx.stop_propagation();
                let Some(w) = v.win.clone() else { return };
                v.area = Area::Sidebar;
                v.focus.focus(window, cx);
                let m = e.modifiers();
                if w.sidebar.multi.get() && e.click_count() < 2 {
                    if m.shift {
                        v.select_range(i, cx);
                    } else {
                        w.sidebar.toggle_selected(&r2.id);
                    }
                } else if e.click_count() == 2 {
                    v.activate_row(&r2, m.shift || m.control, cx);
                } else {
                    w.sidebar.select(&r2.id);
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, e: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    v.area = Area::Sidebar;
                    v.focus.focus(window, cx);
                    v.open_row_menu(&r3, e.position, cx);
                }),
            )
            .when(can_drag, |d| {
                d.on_drag(DragRow { group, id: r.id.clone(), name: r.name.clone() }, |r, _, _, cx| {
                    cx.new(|_| r.clone())
                })
            })
            .on_drag_move::<DragRow>(cx.listener(move |v, e: &DragMoveEvent<DragRow>, _, cx| {
                if !e.bounds.contains(&e.event.position) {
                    return;
                }
                let part = (e.event.position.y - e.bounds.origin.y) / e.bounds.size.height;
                let place = if r4.kind == RowKind::Group {
                    if part < 0.33 {
                        Drop::Before
                    } else if part > 0.67 {
                        Drop::After
                    } else {
                        Drop::Into
                    }
                } else if part < 0.5 {
                    Drop::Before
                } else {
                    Drop::After
                };
                let ok = matches!(r4.kind, RowKind::Group | RowKind::Connection) && e.drag(cx).id != r4.id;
                let new = ok.then_some((i, place));
                if v.drop_at != new {
                    v.drop_at = new;
                    cx.notify();
                }
            }))
            .on_drop::<DragRow>(cx.listener({
                let (id, group) = (r.id.clone(), group);
                move |v, d: &DragRow, _, cx| {
                    if let Some((_, place)) = v.drop_at.take() {
                        let place = match place {
                            Drop::Before => "before",
                            Drop::After => "after",
                            Drop::Into => "into",
                        };
                        let kind = if d.group { "group" } else { "conn" };
                        run_action(&format!("drag-drop-item::{kind}:{}:{id}:{group}:{place}", d.id));
                    }
                    cx.notify();
                }
            }))
            .into_any_element()
    }
    fn select_range(&mut self, to: usize, cx: &mut Context<Self>) {
        let Some(w) = self.win.clone() else { return };
        let rows = with_state(&w.state, |s| w.sidebar.rows(s));
        let last = w.sidebar.selected.borrow().last().cloned();
        let from = last.and_then(|l| rows.iter().position(|r| r.id == l)).unwrap_or(to);
        for r in &rows[from.min(to)..=from.max(to).min(rows.len() - 1)] {
            if !w.sidebar.is_selected(&r.id) {
                w.sidebar.toggle_selected(&r.id);
            }
        }
        cx.notify();
    }

    fn smart_folders(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = pal();
        let Some(w) = self.win.clone() else { return div().into_any_element() };
        let manager = rustconn_core::smart_folder::SmartFolderManager::new();
        let folders: Vec<(usize, String, String, Vec<(Uuid, String, String, String, String, bool)>)> =
            with_state(&w.state, |s| {
                let all = s.list_connections_owned();
                s.settings()
                    .smart_folders
                    .iter()
                    .enumerate()
                    .map(|(i, f)| {
                        let hits = manager
                            .evaluate(f, &all)
                            .into_iter()
                            .map(|c| {
                                (
                                    c.id,
                                    c.name.clone(),
                                    c.host.clone(),
                                    c.icon.clone().unwrap_or_default(),
                                    crate::window::types::get_protocol_string(&c.protocol_config),
                                    c.has_wol_config(),
                                )
                            })
                            .collect();
                        (i, f.name.clone(), f.icon.clone().unwrap_or_default(), hits)
                    })
                    .collect()
            });
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, name, glyph, hits) in &folders {
            let (i, open) = (*i, self.smart_open.contains(i));
            rows.push(
                div()
                    .id(("smart", i))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .h(px(30.))
                    .px(px(6.))
                    .rounded(R_CONTROL)
                    .hover(|s| s.bg(p.hover))
                    .child(icon(if open { "chevron-down" } else { "chevron-right" }, 14., p.dim))
                    .child(if glyph.trim().is_empty() {
                        icon("folder", 16., p.fg).into_any_element()
                    } else {
                        item_icon(glyph, 16., p.fg)
                    })
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .child(div().text_color(p.dim).child(hits.len().to_string()))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if !v.smart_open.remove(&i) {
                            v.smart_open.insert(i);
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            v.open_menu(
                                vec![
                                    Item::action("Edit", &format!("edit-smart-folder::{i}")),
                                    Item::sep(),
                                    Item::action("Delete", &format!("delete-smart-folder::{i}")),
                                ],
                                e.position,
                                cx,
                            );
                        }),
                    )
                    .into_any_element(),
            );
            if !open {
                continue;
            }
            for (k, (id, name, host, glyph, proto, wol)) in hits.iter().enumerate() {
                let (id, wol) = (*id, *wol);
                rows.push(
                    div()
                        .id(("smart-conn", i * 100_000 + k))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .h(px(28.))
                        .pl(px(34.))
                        .pr(px(6.))
                        .rounded(R_CONTROL)
                        .hover(|s| s.bg(p.hover))
                        .child(connection_icon(glyph, proto, 16., p.fg))
                        .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                        .child(div().max_w(px(110.)).truncate().text_color(p.dim).child(host.clone()))
                        .on_click(cx.listener(move |_, e: &ClickEvent, _, _| {
                            if e.click_count() == 2 {
                                run_action(&format!("connect-to::{id}"));
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                let a = |l: &str, n: &str| Item::action(l, &format!("{n}::{id}"));
                                let mut items = vec![
                                    a("Connect", "connect-to"),
                                    Item::sep(),
                                    a("Edit", "edit-connection-by-id"),
                                    Item::sep(),
                                ];
                                items.extend(copy_items(v, id));
                                items.push(Item::sep());
                                if wol {
                                    items.push(a("Wake-on-LAN", "wake-on-lan-by-id"));
                                }
                                items.extend([
                                    a("Check if Online", "check-host-online-by-id"),
                                    Item::sep(),
                                    a("Delete", "delete-connection-by-id"),
                                ]);
                                v.open_menu(items, e.position, cx);
                            }),
                        )
                        .into_any_element(),
                );
            }
        }
        if folders.is_empty() {
            rows.push(
                div()
                    .py(px(12.))
                    .text_center()
                    .text_color(p.dim)
                    .child(i18n("No smart folders"))
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_col()
            .flex_none()
            .h(relative(0.4))
            .px(px(10.))
            .pt(px(6.))
            .border_t_1()
            .border_color(p.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon("search", 16., p.dim))
                    .child(div().flex_1().font_weight(FontWeight::BOLD).child(i18n("Smart Folders")))
                    .child(
                        super::flat_button("smart-add", "plus")
                            .tooltip(tip(i18n("New Smart Folder")))
                            .on_click(|_, _, _| run_action("new-smart-folder")),
                    ),
            )
            .child(div().id("smart-list").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().children(rows))
            .into_any_element()
    }
}
