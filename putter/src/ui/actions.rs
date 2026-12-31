//! What menus, buttons and keys do, by name.
use std::rc::Rc;

use gpui_kit::*;
use rustconn_core::activity_monitor::MonitorMode;
use uuid::Uuid;

use super::dialogs as dlg;
use super::{Area, Look, MainView, alert, post, refresh};
use crate::i18n::{i18n, i18n_f};
use crate::state::{with_state, with_state_mut};
use crate::terminal::{LOCAL_SHELL_PROTOCOL, SshRecordingParams, TabKind};
use crate::toast::{self, ToastType};
use crate::window::{self, MainWindow, group_broadcast, operations, sorting};

const W: crate::gtk4::Widget = crate::gtk4::Widget;

fn info(t: &str) {
    toast::show(&i18n(t), ToastType::Info, None);
}
fn warn(t: &str) {
    toast::show(&i18n(t), ToastType::Warning, None);
}

/// Changes the settings and stores them; tells the user when that fails.
pub fn change_settings(w: &MainWindow, f: impl FnOnce(&mut rustconn_core::config::AppSettings)) {
    let r = with_state_mut(&w.state, |s| {
        let mut n = s.settings().clone();
        f(&mut n);
        s.update_settings(n)
    });
    if let Err(e) = r {
        crate::alert::show_error(
            &W,
            &i18n("Could not save preference"),
            &i18n_f("Could not save preference: {}", &[&e]),
        );
    }
    refresh();
}

impl MainWindow {
    /// Starts a session in a tab of its own.
    pub fn start(self: &Rc<Self>, conn: Uuid) {
        if self.state.borrow().get_connection(conn).is_none() {
            return;
        }
        super::close_overlay_sidebar();
        Self::launch_connection(
            &self.state,
            &self.sidebar,
            &self.terminal_notebook,
            &self.split_view,
            &self.monitoring,
            conn,
            Some(&self.activity_coordinator),
        );
    }
    pub fn set_monitor_mode(&self, session: Uuid, mode: MonitorMode) {
        self.activity_coordinator.set_mode(session, mode);
        toast::show(
            &i18n_f("Activity Monitor: {}", &[&i18n(mode.display_name())]),
            ToastType::Info,
            None,
        );
    }
    fn selected(&self) -> Option<Uuid> {
        self.sidebar.get_selected_item()?.id().parse().ok()
    }
    fn selected_connection(&self) -> Option<Uuid> {
        let i = self.sidebar.get_selected_item()?;
        if i.is_group() { None } else { i.id().parse().ok() }
    }
    fn selected_group(&self) -> Option<Uuid> {
        let i = self.sidebar.get_selected_item()?;
        if i.is_group() { i.id().parse().ok() } else { None }
    }
    /// The connection of the shown tab, or the selected one.
    fn current_connection(&self) -> Option<Uuid> {
        let nb = &self.terminal_notebook;
        nb.get_active_session_id()
            .and_then(|s| nb.get_session_info(s))
            .map(|i| i.connection_id)
            .filter(|c| self.state.borrow().get_connection(*c).is_some())
            .or_else(|| self.selected_connection())
    }
    fn session_of(&self, conn: Uuid) -> Option<Uuid> {
        self.terminal_notebook.all_sessions().into_iter().find(|s| s.connection_id == conn).map(|s| s.id)
    }
    pub fn open_shell(self: &Rc<Self>) {
        Self::open_local_shell_with_split(
            &self.terminal_notebook,
            &self.split_view,
            Some(&self.state),
            None,
            None,
        );
    }
    pub fn reload(&self) {
        Self::reload_sidebar_preserving_state(&self.state, &self.sidebar);
    }

    // ---- broadcast ---------------------------------------------------------------

    fn toggle_split_broadcast(self: &Rc<Self>) {
        let nb = &self.terminal_notebook;
        let Some(tab) = nb.selected_tab().filter(|t| t.is_split()) else { return };
        let key = tab.key;
        if self.split_broadcast.borrow_mut().remove(&key) {
            info("Split Broadcast disabled — keystrokes go to the focused pane only");
            return;
        }
        let sessions = tab.sessions();
        let production = group_broadcast::production_session_count(nb, &sessions);
        let w = self.clone();
        let on = move || {
            w.split_broadcast.borrow_mut().insert(key);
            info("Split Broadcast enabled — keystrokes mirrored to all split panes");
        };
        if rustconn_core::models::broadcast_needs_production_confirmation(production) {
            confirm_broadcast(sessions.len(), production, on);
        } else {
            on();
        }
    }
    fn toggle_tab_broadcast(&self, session: Uuid) {
        let nb = &self.terminal_notebook;
        if nb.get_terminal(session).is_none() {
            warn("Tab Broadcast works with terminal sessions only");
            return;
        }
        self.group_broadcast.toggle(session);
        self.mark_broadcast_tabs();
        if self.group_broadcast.member_count() < 2 && self.group_broadcast.is_active() {
            self.group_broadcast.set_active(false);
        }
        if self.group_broadcast.contains(session) && self.group_broadcast.member_count() == 1 {
            let t = super::with_accel("Add one more tab to start Tab Broadcast", "toggle-group-broadcast");
            toast::show(&t, ToastType::Info, None);
        }
        refresh();
    }
    fn mark_broadcast_tabs(&self) {
        use crate::terminal::{BROADCAST_TITLE_MARKER, all_title_markers, with_title_marker};
        let on = self.group_broadcast.is_active();
        for s in self.terminal_notebook.all_sessions() {
            if let Some(p) = self.terminal_notebook.page(s.id) {
                let member = on && self.group_broadcast.contains(s.id);
                p.set_title(&with_title_marker(
                    &p.title(),
                    BROADCAST_TITLE_MARKER,
                    member,
                    &all_title_markers(),
                ));
            }
        }
    }
    fn set_group_broadcast(&self, on: bool) {
        self.group_broadcast.set_active(on);
        self.mark_broadcast_tabs();
        let n = self.group_broadcast.member_count().to_string();
        if on {
            toast::show(
                &i18n_f("Tab Broadcast enabled — keystrokes mirrored to {} sessions", &[&n]),
                ToastType::Info,
                None,
            );
        } else {
            info("Tab Broadcast disabled");
        }
        refresh();
    }
    fn toggle_group_broadcast(self: &Rc<Self>) {
        if self.group_broadcast.is_active() {
            self.set_group_broadcast(false);
            return;
        }
        let members = self.group_broadcast.members();
        if members.len() < 2 {
            info("Add at least two tabs to Tab Broadcast first");
            return;
        }
        let production = group_broadcast::production_session_count(&self.terminal_notebook, &members);
        let w = self.clone();
        let many = members.len() > 5;
        if many || rustconn_core::models::broadcast_needs_production_confirmation(production) {
            confirm_broadcast(members.len(), production, move || w.set_group_broadcast(true));
        } else {
            self.set_group_broadcast(true);
        }
    }

    // ---- hosts ---------------------------------------------------------------------

    /// Waits until a host answers, then connects.
    fn wait_and_connect(self: &Rc<Self>, conn: Uuid, secs: u64, after_wake: bool) {
        use rustconn_core::host_check::{HostCheckConfig, HostCheckError, poll_until_online};
        let Some((host, port)) =
            with_state(&self.state, |s| s.get_connection(conn).map(|c| (c.host.clone(), c.port)))
        else {
            return;
        };
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.terminal_notebook.register_poll_cancel(conn, cancel.clone());
        let config = HostCheckConfig::new(&host, port)
            .with_timeout_secs(3)
            .with_poll_interval_secs(5)
            .with_max_poll_duration_secs(secs);
        let w = self.clone();
        crate::utils::spawn_blocking_with_callback(
            move || {
                let rt = tokio::runtime::Runtime::new().map_err(HostCheckError::Io)?;
                rt.block_on(poll_until_online(&config, &cancel, |_, _| {}))
            },
            move |r| {
                w.terminal_notebook.cancel_poll(conn);
                let show = |t: &str, k| toast::show(&i18n_f(t, &[&host]), k, None);
                match r {
                    Ok(true) => {
                        show(
                            if after_wake { "{} is online — connecting…" } else { "{} is online" },
                            ToastType::Success,
                        );
                        w.start(conn);
                    }
                    Ok(false) if after_wake => show("{} did not come online after WoL", ToastType::Warning),
                    Ok(false) => show("{} did not come online within timeout", ToastType::Warning),
                    Err(e) if !after_wake => toast::show(
                        &i18n_f("Host check failed: {}", &[&e.to_string()]),
                        ToastType::Error,
                        None,
                    ),
                    Err(_) => {}
                }
            },
        );
    }
    fn wake(self: &Rc<Self>, conn: Uuid) {
        let config = with_state(&self.state, |s| {
            s.get_connection(conn).map(|c| c.get_wol_config().cloned())
        });
        let Some(config) = config else { return };
        let Some(config) = config else {
            warn("No Wake-on-LAN configured. Edit the connection to set a MAC address.");
            return;
        };
        let mac = config.mac_address.to_string();
        let w = self.clone();
        crate::utils::spawn_blocking_with_callback(
            move || rustconn_core::wol::send_wol_with_retry(&config, 3, 500),
            move |r| match r {
                Ok(()) => {
                    toast::show(
                        &i18n_f("Wake-on-LAN sent to {} — waiting for host to come online…", &[&mac]),
                        ToastType::Success,
                        None,
                    );
                    w.wait_and_connect(conn, 300, true);
                }
                Err(e) => {
                    tracing::error!(?e, "no wake packet was sent");
                    toast::show(
                        &i18n("Failed to send Wake-on-LAN packet. Check network permissions."),
                        ToastType::Error,
                        None,
                    );
                }
            },
        );
    }

    // ---- recordings ------------------------------------------------------------------

    fn start_recording_of(&self, conn: Uuid) {
        let Some(session) = self.session_of(conn) else { return };
        let (name, params) = {
            let s = self.state.borrow();
            let c = s.get_connection(conn);
            let name = c.map(|c| c.name.clone()).unwrap_or_default();
            let params = c.and_then(|c| {
                use rustconn_core::connection::ssh_inheritance as inherit;
                let groups = s.list_groups_owned();
                matches!(c.protocol.as_str(), "ssh" | "sftp" | "telnet" | "mosh" | "serial").then(|| {
                    SshRecordingParams {
                        host: c.host.clone(),
                        port: c.port,
                        username: c.username.clone(),
                        identity_file: inherit::resolve_ssh_key_path(c, &groups)
                            .and_then(|p| rustconn_core::resolve_key_path(&p))
                            .map(|p| p.to_string_lossy().to_string()),
                        agent_socket: inherit::resolve_ssh_agent_socket(c, &groups),
                    }
                })
            });
            (name, params)
        };
        if !self.terminal_notebook.start_recording(session, &name, params) {
            toast::show(
                &i18n_f(
                    "Could not start recording for '{}' — the recordings folder is missing or not writable",
                    &[&name],
                ),
                ToastType::Error,
                None,
            );
        }
    }
    fn record_script(&self, session: Option<Uuid>) {
        let nb = &self.terminal_notebook;
        if nb.is_script_recording() {
            warn("A script recording is already running — stop it first");
            return;
        }
        let Some(id) = session.or_else(|| nb.get_active_session_id()) else {
            warn("Select a terminal before recording a script");
            return;
        };
        let name = nb.get_session_info(id).map_or_else(|| i18n("session"), |s| s.name);
        if nb.start_script_recording(id, &name) {
            info("Recording — what you type is saved, including passwords. Stop it from the terminal menu");
        } else {
            toast::show(&i18n("Could not start recording"), ToastType::Error, None);
        }
    }
    fn finish_script(&self) {
        use crate::terminal::script_recorder::ScriptSaveError as E;
        match self.terminal_notebook.stop_script_recording() {
            Ok(r) => {
                let (path, steps) = (r.path.display().to_string(), r.step_count.to_string());
                let t = if r.step_count == 0 {
                    i18n_f("Recording saved with no steps to {}", &[&path])
                } else {
                    i18n_f("Saved {} steps to {}", &[&steps, &path])
                };
                toast::show_success(&t);
            }
            Err(E::NoRecording) => info("No script recording is running"),
            Err(e) => crate::alert::show_error(
                &W,
                &i18n("Could Not Save Script"),
                &i18n_f("The recording was lost and the file was not written. {}", &[&e.to_string()]),
            ),
        }
    }

    // ---- trash and groups --------------------------------------------------------------

    fn undo(&self, target: &str) {
        let Some((kind, id)) = target.split_once(':') else { return };
        let Ok(id) = Uuid::parse_str(id) else { return };
        let r = with_state_mut(&self.state, |s| match kind {
            "connection" => s.restore_connection(id),
            _ => s.restore_group(id),
        });
        self.reload();
        match r {
            Ok(()) => toast::show_success(&i18n("Item restored")),
            Err(e) => crate::alert::show_error(
                &W,
                &i18n("Item Not Restored"),
                &i18n_f("The item could not be restored: {}. It may have been restored already, or removed when the Trash was emptied.", &[&e.to_string()]),
            ),
        }
    }
    fn undo_many(&self, target: &str) {
        use crate::sidebar::trash::{TrashKind, parse_many_targets};
        let items = parse_many_targets(target);
        let n = with_state_mut(&self.state, |s| {
            items
                .iter()
                .filter(|(k, id)| {
                    match k {
                        TrashKind::Group => s.restore_group(*id),
                        TrashKind::Connection => s.restore_connection(*id),
                    }
                    .is_ok()
                })
                .count()
        });
        self.reload();
        if n == items.len() {
            toast::show_success(&i18n_f("Restored {} item(s)", &[&n.to_string()]));
        } else {
            toast::show(
                &i18n_f("Restored {} of {} item(s)", &[&n.to_string(), &items.len().to_string()]),
                ToastType::Error,
                None,
            );
        }
    }
    fn empty_trash(self: &Rc<Self>) {
        let w = self.clone();
        crate::alert::show_confirm(
            &W,
            &i18n("Empty trash?"),
            &i18n("Deleted items will be removed permanently. This cannot be undone."),
            &i18n("Empty Trash"),
            true,
            move |ok| {
                if !ok {
                    return;
                }
                let busy = window::acquire_busy_guard();
                let r = with_state_mut(&w.state, |s| s.empty_trash(move || drop(busy)));
                w.reload();
                match r {
                    Ok(()) => toast::show_success(&i18n("Trash emptied")),
                    Err(e) => toast::show(
                        &i18n_f("Failed to empty trash: {}", &[&e.to_string()]),
                        ToastType::Error,
                        None,
                    ),
                }
            },
        );
    }
    fn purge(self: &Rc<Self>, target: &str) {
        use crate::sidebar::trash::{TrashKind, parse_item_target};
        let Some((kind, id)) = parse_item_target(target) else { return };
        let name = with_state(&self.state, |s| {
            s.trash_entries().into_iter().find(|e| e.kind == kind && e.id == id).map(|e| e.name)
        });
        let Some(name) = name else { return };
        let body = match kind {
            TrashKind::Connection => i18n_f("“{}” will be removed together with its saved password, if any. This cannot be undone.", &[&name]),
            TrashKind::Group => i18n_f("The group “{}” will be removed together with its saved password, if any. Its connections stay in the trash. This cannot be undone.", &[&name]),
        };
        let w = self.clone();
        crate::alert::show_confirm(&W, &i18n("Delete permanently?"), &body, &i18n("Delete"), true, move |ok| {
            if !ok {
                return;
            }
            let busy = window::acquire_busy_guard();
            let r = with_state_mut(&w.state, |s| s.purge_trash_item(kind, id, move || drop(busy)));
            w.reload();
            match r {
                Ok(true) => toast::show_success(&i18n("Deleted permanently")),
                Ok(false) => {}
                Err(e) => toast::show(
                    &i18n_f("Failed to delete permanently: {}", &[&e.to_string()]),
                    ToastType::Error,
                    None,
                ),
            }
        });
    }
    fn connect_all(self: &Rc<Self>, group: Uuid) {
        let ids: Vec<Uuid> = with_state(&self.state, |s| {
            let inside = rustconn_core::dynamic_folder::descendant_group_ids(group, &s.list_groups_owned());
            s.list_connections()
                .into_iter()
                .filter(|c| c.group_id.is_some_and(|g| g == group || inside.contains(&g)))
                .map(|c| c.id)
                .collect()
        });
        for id in ids {
            self.start(id);
        }
    }
    fn sync_now(&self, group: Uuid) {
        let root = with_state(&self.state, |s| {
            let mut now = group;
            for _ in 0..64 {
                match s.get_group(now).and_then(|g| g.parent_id) {
                    Some(p) => now = p,
                    None => break,
                }
            }
            now
        });
        match with_state_mut(&self.state, |s| s.sync_now_group(root)) {
            Ok(r) => {
                toast::show_success(&i18n_f(
                    "Synced '{}': +{} connections, ~{} updated, -{} removed",
                    &[
                        &r.group_name,
                        &r.connections_added.to_string(),
                        &r.connections_updated.to_string(),
                        &r.connections_removed.to_string(),
                    ],
                ));
                self.sync_banner.set_revealed(false);
                self.reload();
            }
            Err(e) => self.sync_banner.show(
                i18n_f("Sync failed: {}", &[&e.to_string()]),
                i18n("Dismiss"),
                None,
            ),
        }
    }
    fn delete_smart_folder(self: &Rc<Self>, i: usize) {
        let folder = with_state(&self.state, |s| {
            s.settings().smart_folders.get(i).map(|f| (f.id, f.name.clone()))
        });
        let Some((id, name)) = folder else { return };
        let w = self.clone();
        crate::alert::show_confirm(
            &W,
            &i18n_f("Delete {}?", &[&name]),
            &i18n_f("“{}” will be removed. Your connections are not affected.", &[&name]),
            &i18n("Delete"),
            true,
            move |ok| {
                if ok {
                    change_settings(&w, |s| s.smart_folders.retain(|f| f.id != id));
                    toast::show(&i18n_f("Smart folder '{}' deleted", &[&name]), ToastType::Info, None);
                }
            },
        );
    }

    /// Opens the password manager, unlocks the store or shows its settings.
    fn open_vault(self: &Rc<Self>) {
        use rustconn_core::secret::lock_state::BackendLockState as S;
        let (lock, backend, url) = with_state(&self.state, |s| {
            let x = &s.settings().secrets;
            (
                crate::secret_lock::state_of(x, s.portable_store_unlocked(), true),
                x.preferred_backend,
                x.passbolt_server_url.clone(),
            )
        });
        match lock {
            S::Locked => crate::secret_lock::present_unlock(&W, &self.state, None),
            S::NeedsSetup | S::Unavailable | S::Disabled => dlg::settings::open(Some("secrets")),
            S::Unlocking | S::Checking => {}
            S::Unlocked | S::Ready => dlg::open_password_manager(self, backend, url.as_deref()),
        }
    }
}

fn confirm_broadcast(count: usize, production: usize, f: impl FnOnce() + 'static) {
    let mut body = i18n_f(
        "Keystrokes will be sent to {} sessions at once, including tabs that are not visible. A mistyped command runs on all of them.",
        &[&count.to_string()],
    );
    if production > 0 {
        body.push_str("\n\n");
        body.push_str(&i18n_f("{} of them are production sessions.", &[&production.to_string()]));
    }
    alert(
        &i18n("Broadcast to all these tabs?"),
        &body,
        vec![
            ("cancel", i18n("Cancel"), Look::Default),
            ("enable", i18n("Enable Broadcast"), Look::Destructive),
        ],
        move |r| {
            if r == "enable" {
                f();
            }
        },
    );
}

impl MainView {
    pub(super) fn fire_macro(&self, k: &Keystroke) -> bool {
        self.win.as_ref().is_some_and(|w| w.fire_macro(k))
    }
    pub fn set_passthrough(&mut self, on: bool, window: &Window, cx: &mut Context<Self>) {
        super::PASS.set(on);
        let _ = window;
        info(if on {
            "Keyboard passthrough enabled — shortcuts disabled"
        } else {
            "Keyboard passthrough disabled — shortcuts restored"
        });
        let Some(w) = self.win.clone() else { return };
        if on && with_state(&w.state, |s| s.settings().keybindings.needs_passthrough_notice()) {
            change_settings(&w, |s| s.keybindings.passthrough_notice_shown = true);
            toast::show(
                &i18n("Quit and Fullscreen shortcuts now go to the session"),
                ToastType::Info,
                Some((
                    i18n("Keep in RustConn"),
                    Rc::new(move || change_settings(&w, |s| s.keybindings.set_keeps_quit_and_fullscreen(true))),
                )),
            );
        }
        cx.notify();
    }
    /// Runs a window action. A target follows its name after `::`.
    pub fn run_action(&mut self, full: &str, window: &mut Window, cx: &mut Context<Self>) {
        let full = full.strip_prefix("win.").or_else(|| full.strip_prefix("app.")).unwrap_or(full);
        let (name, target) = full.split_once("::").map_or((full, ""), |(a, b)| (a, b));
        if crate::app_lock::is_locked() && !matches!(name, "quit" | "close-window" | "toggle-fullscreen") {
            return;
        }
        if name == "quit" {
            crate::app::request_quit();
            return;
        }
        let Some(w) = self.win.clone() else {
            if name == "close-window" {
                super::quit();
            }
            return;
        };
        let nb = w.terminal_notebook.clone();
        let id = Uuid::parse_str(target).ok();
        // Actions on the selected connection also exist with a target.
        let conn = id.or_else(|| w.selected_connection());
        match name {
            // ---- window
            "close-window" => {
                self.close_request(window);
            }
            "toggle-fullscreen" => {
                window.toggle_fullscreen();
                self.peek = false;
                if !window.is_fullscreen() {
                    let key = crate::accel::label_for("toggle-passthrough").filter(|_| super::PASS.get());
                    let t = match key {
                        Some(k) => i18n_f("Move the pointer to the top edge to leave fullscreen, or press {} to turn keyboard passthrough off", &[&k]),
                        None => i18n("Move the pointer to the top edge to leave fullscreen"),
                    };
                    toast::show(&t, ToastType::Info, None);
                }
            }
            "toggle-compact" => change_settings(&w, |s| s.ui.compact_ui = !s.ui.compact_ui),
            "choose-theme" => dlg::themes::interface(),
            "toggle-sidebar" => w.sidebar.visible.set(!w.sidebar.visible.get()),
            "toggle-passthrough" => self.set_passthrough(!super::PASS.get(), window, cx),
            "focus-sidebar" => {
                w.sidebar.visible.set(true);
                self.focus_tree(window, cx);
            }
            "focus-terminal" => self.focus_session(window, cx),
            "search" => {
                w.sidebar.visible.set(true);
                self.focus_search(window, cx);
            }
            "lock" => crate::app_lock::lock(),
            "help" => super::open_url("https://github.com/totoshko88/RustConn/blob/main/docs/USER_GUIDE.md"),
            "shortcuts" => dlg::shortcuts::open(),
            "about" => dlg::about::open(),
            "settings" => dlg::settings::open(None),
            "settings-secrets" => dlg::settings::open(Some("secrets")),
            "flatpak-components" => dlg::components::open(),
            "open-crash-log" => {
                if let Some(p) = &*w.crash_log.borrow() {
                    super::open_url(&format!("file://{}", p.display()));
                }
                w.crash_banner.set_revealed(false);
            }
            "hide-banner" => match target {
                "config" => w.config_banner.set_revealed(false),
                "sync" => w.sync_banner.set_revealed(false),
                "secret" => w.secret_banner.set_revealed(false),
                "crash" => w.crash_banner.set_revealed(false),
                _ => w.touch_banner.set_revealed(false),
            },
            "open-keepass" => w.open_vault(),
            "unlock-default-backend" => crate::secret_lock::present_unlock(&W, &w.state, None),
            "show-welcome-on-startup" => {
                let on = !with_state(&w.state, |s| s.settings().ui.show_welcome_on_startup);
                change_settings(&w, |s| s.ui.show_welcome_on_startup = on);
                nb.show_welcome.set(on);
            }
            "show-welcome" => nb.open_welcome(),

            // ---- tabs and panes
            "next-tab" => nb.cycle(1),
            "prev-tab" => nb.cycle(-1),
            "tab-overview" => {
                self.overview_open = !self.overview_open;
                self.overview_filter.clear();
            }
            "switch-tab-palette" => dlg::palette::open("%"),
            "command-palette" => dlg::palette::open(""),
            "command-palette-commands" => dlg::palette::open(">"),
            "close-tab" => match nb.selected.get() {
                Some(k) => self.ask_close_tab(k),
                None => {
                    self.close_request(window);
                }
            },
            "close-tab-by-id" => {
                if let Some(id) = id {
                    nb.close_tab(id);
                }
            }
            "split-vertical" => split(&w, true),
            "split-horizontal" => split(&w, false),
            "split-with-tabs" => {
                if let Some(k) = nb.selected.get() {
                    dlg::split_with(k);
                }
            }
            "split-with" => {
                if let Ok(k) = target.parse() {
                    dlg::split_with(k);
                }
            }
            "unsplit" => {
                if let Some(t) = nb.selected_tab() {
                    nb.unsplit(&t);
                    w.split_broadcast.borrow_mut().remove(&t.key);
                }
            }
            "focus-next-pane" => {
                if let Some(t) = nb.selected_tab()
                    && let TabKind::Panes(n) = &t.kind
                {
                    let all = n.borrow().leaves();
                    let at = all.iter().position(|l| l.0 == t.focused.get()).unwrap_or(0);
                    nb.focus_pane(&t, all[(at + 1) % all.len()].0);
                }
            }
            "close-pane" => {
                if let Some(t) = nb.selected_tab().filter(|t| t.is_split()) {
                    super::center::close_pane(&nb, &t, t.focused.get());
                }
            }
            "pop-pane-to-tab" => {
                if let Some(t) = nb.selected_tab().filter(|t| t.is_split()) {
                    nb.close_pane(&t, t.focused.get());
                }
            }
            "zoom-pane" => {
                if let Some(t) = nb.selected_tab() {
                    t.zoomed.set(!t.zoomed.get());
                }
            }
            "reconnect-pane" => {
                if let Some(s) = nb.get_active_session_id() {
                    if nb.is_session_disconnected(s) {
                        nb.reconnect_now(s);
                    } else {
                        info("This session is still connected");
                    }
                }
            }
            "toggle-detach" | "detach-pane-to-window" => {
                if let Some(s) = nb.get_active_session_id() {
                    super::detached::open(s);
                }
            }
            "detach-session" => {
                if let Some(s) = id {
                    super::detached::open(s);
                }
            }
            "connection-detach" => {
                if let Some(s) = conn.and_then(|c| w.session_of(c)) {
                    super::detached::open(s);
                }
            }
            "split-pop-connection" => {
                if let Some(s) = conn.and_then(|c| w.session_of(c))
                    && let Some(t) = nb.tab_of(s)
                    && let TabKind::Panes(n) = &t.kind
                {
                    let p = n.borrow().pane_of(s);
                    if let Some(p) = p {
                        nb.close_pane(&t, p);
                    }
                }
            }
            "split-close-connection" => {
                if let Some(s) = conn.and_then(|c| w.session_of(c)) {
                    nb.close_tab(s);
                }
            }
            "connection-details" => dlg::details::open(),
            "rename-tab" => {
                if let Some(s) = id {
                    dlg::rename_tab(s);
                }
            }
            "set-tab-group" => {
                if let Some(s) = id {
                    dlg::tab_group(s);
                }
            }
            "toggle-tab-broadcast" => {
                if let Some(s) = id.or_else(|| nb.get_active_session_id()) {
                    w.toggle_tab_broadcast(s);
                }
            }
            "toggle-group-broadcast" => w.toggle_group_broadcast(),
            "toggle-broadcast" => w.toggle_split_broadcast(),

            // ---- terminals
            "copy" => {
                if let Some(t) = nb.get_active_terminal() {
                    super::term::copy(&t);
                } else if let Some(r) = self.active_remote() {
                    r.copy_remote_clipboard();
                }
            }
            "paste" => {
                if let Some(t) = nb.get_active_terminal() {
                    crate::terminal::safe_paste::paste_into_terminal(&t);
                } else if let Some(r) = self.active_remote() {
                    r.paste_local_clipboard();
                }
            }
            "terminal-search" => dlg::find::open(),
            "prompt-prev" | "prompt-next" => {
                if let Some(t) = nb.get_active_terminal()
                    && !t.jump_prompt(name == "prompt-next")
                {
                    info("No prompt marks found. They need shell integration (OSC 133).");
                }
            }
            "save-output" => {
                if let Some(t) = id.and_then(|s| nb.get_terminal(s)) {
                    let title = id.and_then(|s| nb.get_session_info(s)).map(|i| i.name).unwrap_or_default();
                    let safe: String =
                        title.chars().map(|c| if c.is_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect();
                    super::choose_new_path(&format!("{safe}.txt"), move |p| match std::fs::write(&p, t.all_text()) {
                        Ok(()) => toast::show_success(&i18n_f("Saved to {}", &[&p.display().to_string()])),
                        Err(e) => toast::show(
                            &i18n_f("Could not save the output: {}", &[&e.to_string()]),
                            ToastType::Error,
                            None,
                        ),
                    });
                }
            }
            "pick-terminal-theme" | "pick-terminal-theme-for" => {
                match id.or_else(|| nb.get_active_session_id()).filter(|s| nb.get_terminal(*s).is_some()) {
                    Some(s) => dlg::terminal_theme(s),
                    None => info("Select a terminal first"),
                }
            }
            "local-shell" => {
                self.area = Area::Session;
                w.open_shell();
            }
            "start-recording" => {
                if let Some(c) = conn {
                    w.start_recording_of(c);
                }
            }
            "stop-recording" => {
                if let Some(s) = conn.and_then(|c| w.session_of(c)) {
                    nb.stop_recording(s);
                }
            }
            "record-script" => {
                if nb.is_script_recording() { w.finish_script() } else { w.record_script(None) }
            }
            "record-script-for" => w.record_script(id),
            "stop-record-script" => w.finish_script(),
            "record-connection-script" => match conn.and_then(|c| w.session_of(c)) {
                Some(s) => w.record_script(Some(s)),
                None => warn("That connection has no open session"),
            },
            "share-session-for" => {
                if let Some(s) = id {
                    super::share::start(s);
                }
            }
            "share-session" => {
                if let Some(s) = nb.get_active_session_id() {
                    super::share::start(s);
                }
            }
            "share-connection-session" => match conn.and_then(|c| w.session_of(c)) {
                Some(s) => super::share::start(s),
                None => warn("That connection has no open session"),
            },
            "stop-sharing" => super::share::stop(),
            "join-shared-session" => super::share::join(),
            "start-tftp" => super::tftp::start(),
            "stop-tftp" => super::tftp::stop(),
            "edit-remote-file" | "edit-remote-file-for" => {
                if let Some(s) = id.or_else(|| nb.get_active_session_id()) {
                    dlg::remote_edit::open_session(s);
                }
            }
            "edit-connection-file" => {
                if let Some(c) = conn {
                    dlg::remote_edit::open_connection(c);
                }
            }
            "external-disconnect" => {
                if let (Some(c), Some(r)) = (conn, window::external_session_registry()) {
                    let all = r.active_session_ids(c);
                    let failed = all.into_iter().filter(|s| !r.disconnect(*s)).count();
                    if failed > 0 {
                        info("This viewer runs independently and cannot be closed from RustConn");
                    }
                }
            }
            "external-stop-tracking" => {
                if let (Some(c), Some(r)) = (conn, window::external_session_registry()) {
                    for s in r.active_session_ids(c) {
                        r.stop_tracking(s);
                    }
                }
            }

            // ---- connections
            "connect" => {
                if let Some(c) = conn {
                    self.area = Area::Session;
                    w.activate_connection(c, false);
                }
            }
            "connect-to" | "retry-connect" | "open-new-session" | "open-new-session-by-id" => {
                if let Some(c) = conn {
                    self.area = Area::Session;
                    if name == "retry-connect" {
                        nb.close_failure_tab(c);
                    }
                    w.start(c);
                }
            }
            "refresh-credentials-reconnect" => {
                if let Some(c) = conn {
                    crate::state::forget_cached_credentials(&w.state, c);
                    w.start(c);
                }
            }
            "connect-all-in-group" => {
                if let Some(g) = w.selected_group() {
                    w.connect_all(g);
                }
            }
            "quick-connect" => dlg::quick_connect::open(None),
            "new-connection" => dlg::wizard::open(None),
            "new-connection-advanced" => dlg::editor::open(dlg::editor::Args::default()),
            "new-connection-from-vault" => dlg::vault_entry::open(w.selected_group()),
            "new-connection-in-group" => {
                dlg::editor::open(dlg::editor::Args { group: w.selected_group(), ..Default::default() });
            }
            "new-group" => dlg::group::open(None, None),
            "new-subgroup" => dlg::group::open(None, w.selected_group()),
            "edit-connection" | "edit-connection-by-id" => match (conn, w.selected_group()) {
                (Some(c), _) => dlg::editor::edit(c),
                (None, Some(g)) => dlg::group::open(Some(g), None),
                _ => {}
            },
            "delete-connection" => operations::delete_selected_connection(&W, &w.state, &w.sidebar),
            "delete-connection-by-id" => {
                if let Some(c) = id {
                    operations::delete_connection_by_id(&W, &w.state, &w.sidebar, c);
                }
            }
            "duplicate-connection" => operations::duplicate_selected_connection(&W, &w.state, &w.sidebar),
            "duplicate-group" => operations::duplicate_selected_group(&W, &w.state, &w.sidebar),
            "duplicate-as-range" => {
                if let Some(c) = conn {
                    dlg::duplicate_range(c);
                }
            }
            "duplicate-via-wizard" | "duplicate-via-wizard-by-id" => dlg::wizard::open(conn),
            "toggle-pin" => operations::toggle_pin_selected(&w.state, &w.sidebar),
            "copy-connection" => operations::copy_selected_connection(&W, &w.state, &w.sidebar),
            "paste-connection" => operations::paste_connection(&W, &w.state, &w.sidebar),
            "rename-item" => {
                if let Some(i) = w.selected() {
                    dlg::rename_item(i);
                }
            }
            "move-to-group" => {
                if let Some(i) = w.selected() {
                    dlg::move_items(vec![i]);
                }
            }
            "copy-connection-field" => {
                if let Some((c, key)) = target.split_once('|')
                    && let Ok(c) = Uuid::parse_str(c)
                {
                    if let Some(f) = rustconn_core::connection::CopyField::from_key(key) {
                        window::copy_field_actions::copy_connection_field(&W, &w.state, &w.toast_overlay, c, &f);
                    }
                }
            }
            "copy-connection-address" => {
                if let Some(c) = w.current_connection() {
                    window::copy_field_actions::copy_connection_field(&W, &w.state, &w.toast_overlay, c, &rustconn_core::connection::CopyField::Address);
                }
            }
            "diagnose-connection" => {
                if let Some(c) = conn {
                    dlg::diagnostics::open(c);
                }
            }
            "check-host-online" | "check-host-online-by-id" => {
                if let Some(c) = conn {
                    let host = with_state(&w.state, |s| s.get_connection(c).map(|c| c.host.clone())).unwrap_or_default();
                    toast::show(&i18n_f("Checking if {} is online…", &[&host]), ToastType::Info, None);
                    w.wait_and_connect(c, 120, false);
                }
            }
            "wake-on-lan" | "wake-on-lan-by-id" => {
                if let Some(c) = conn {
                    w.wake(c);
                }
            }
            "set-up-key-auth" | "set-up-key-auth-by-id" => {
                if let Some(c) = conn {
                    dlg::key_setup::open(c);
                }
            }
            "open-sftp" | "open-sftp-by-id" => {
                if let Some(c) = conn {
                    MainWindow::open_sftp_for_connection(&w.state, &w.terminal_notebook, &w.split_view, &w.toast_overlay, c);
                }
            }
            "open-browser-via-tunnel" => {
                if let Some(c) = conn {
                    MainWindow::open_browser_via_tunnel(&w.state, &w.terminal_notebook, &w.sidebar, c);
                }
            }
            "run-local-script" => dlg::remote_script::open(),
            "show-connection-log" => dlg::logs::open(conn),

            // ---- sidebar
            "group-operations" => w.sidebar.set_multi(!w.sidebar.multi.get()),
            "select-all" => {
                if w.sidebar.multi.get() {
                    let rows = with_state(&w.state, |s| w.sidebar.rows(s));
                    *w.sidebar.selected.borrow_mut() =
                        rows.iter().filter(|r| r.uuid().is_some()).map(|r| r.id.clone()).collect();
                }
            }
            "clear-selection" => w.sidebar.selected.borrow_mut().clear(),
            "delete-selected" => operations::delete_selected_connections(&W, &w.state, &w.sidebar),
            "move-selected-to-group" => {
                let ids = w.sidebar.get_selected_ids();
                if ids.is_empty() {
                    crate::alert::show_alert(&W, &i18n("No Selection"), &i18n("Select one or more items to move."));
                } else {
                    dlg::move_items(ids);
                }
            }
            "batch-edit-selected" => dlg::batch::open(w.sidebar.get_selected_ids()),
            "sort-connections" => sorting::sort_connections(&w.state, &w.sidebar),
            "sort-recent" => sorting::sort_recent(&w.state, &w.sidebar),
            "drag-drop-item" => sorting::handle_drag_drop(&w.state, &w.sidebar, target),
            "undo-delete" => w.undo(target),
            "undo-delete-many" => w.undo_many(target),
            "empty-trash" => w.empty_trash(),
            "purge-trash-item" => w.purge(target),
            "sync-now" => {
                if let Some(g) = w.selected_group() {
                    w.sync_now(g);
                }
            }
            "refresh-dynamic-folder" => {
                if let Some(g) = w.selected_group() {
                    MainWindow::refresh_dynamic_folder(&w.state, &w.sidebar, &w.toast_overlay, g, None);
                }
            }
            "new-smart-folder" => dlg::smart_folder::open(None),
            "edit-smart-folder" => dlg::smart_folder::open(target.parse().ok()),
            "delete-smart-folder" => {
                if let Ok(i) = target.parse() {
                    w.delete_smart_folder(i);
                }
            }
            "toggle-smart-folders" => change_settings(&w, |s| s.ui.show_smart_folders = !s.ui.show_smart_folders),

            // ---- tools
            "manage-snippets" => dlg::snippets::manage(),
            "execute-snippet" => dlg::snippets::pick(),
            "run-snippet" => {
                if let Some((sid, session)) = target.split_once('|')
                    && let (Ok(sid), Ok(session)) = (Uuid::parse_str(sid), Uuid::parse_str(session))
                {
                    dlg::snippets::run(sid, session, false);
                }
            }
            "run-snippet-direct" => {
                if let (Some(s), Some(t)) = (id, nb.get_active_session_id()) {
                    dlg::snippets::run(s, t, false);
                }
            }
            "run-snippet-for-connection" => {
                if let Some(c) = conn {
                    if let Some(s) = w.session_of(c) {
                        nb.switch_to_tab(s);
                        dlg::snippets::pick();
                    } else {
                        w.start(c);
                        crate::glib::timeout_add_local_once(
                            std::time::Duration::from_millis(500),
                            dlg::snippets::pick,
                        );
                    }
                }
            }
            "manage-clusters" => dlg::clusters::manage(),
            "manage-workspaces" => dlg::workspaces::manage(),
            "manage-templates" => dlg::templates::manage(),
            "manage-variables" => dlg::variables::manage(),
            "manage-scripts" => dlg::scripts::manage(),
            "password-generator" => dlg::password::open(),
            "wake-on-lan-dialog" => dlg::wol::open(),
            "network-scan" => dlg::netscan::open(),
            "ssh-tunnels" => dlg::tunnels::open(),
            "show-sessions" => dlg::sessions::open(),
            "show-history" => dlg::history::open(),
            "show-statistics" => dlg::statistics::open(),
            "manage-recordings" => dlg::recordings::manage(),
            "show-logs" => dlg::logs::open(None),
            "import" => dlg::import::open(),
            "export" => dlg::export::open(),
            other => tracing::warn!(action = other, "unknown action"),
        }
        let _ = LOCAL_SHELL_PROTOCOL;
        cx.notify();
        post(|_, _, _| {});
    }
}

fn split(w: &Rc<MainWindow>, columns: bool) {
    let nb = &w.terminal_notebook;
    let Some(s) = nb.get_active_session_id() else {
        // An empty pane can be divided too.
        if nb.selected_tab().is_some_and(|t| t.is_split()) {
            nb.split_focused(columns);
        }
        return;
    };
    let external = nb.external_process(s).is_some()
        || super::center::remote_of(w, s).is_some_and(|r| match r {
            super::remote::Remote::Rdp(x) => x.is_connected() && !x.is_embedded(),
            super::remote::Remote::Vnc(x) => x.is_external(),
        });
    if external {
        warn("Split view is not available for external-viewer sessions. Switch this connection to embedded mode to use split.");
        return;
    }
    nb.split_focused(columns);
}
