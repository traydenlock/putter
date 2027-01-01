//! The main window's logic: starting sessions, credentials, and what every
//! menu entry does. Drawing lives in `crate::ui`.
pub(crate) mod command_env;
pub(crate) mod copy_field_actions;
mod credentials;
pub(crate) mod group_broadcast;
#[cfg(all(test, unix))]
mod flatpak_stub;
mod key_unlock;
mod local_shell;
mod mc_launch;
mod network_monitor;
mod prompt_autofill;
pub(crate) mod protocols;
pub(crate) mod protocols_ssh;
pub mod quick;
mod rdp_vnc;
mod resume_monitor;
mod session_lifecycle;
pub mod session_restore;
pub(crate) mod session_start;
pub(crate) mod startup;
pub mod tree_order;
pub mod types;
mod web_sftp;
pub mod dynamic_refresh;
pub mod macro_dispatch;
pub mod operations;
pub mod snippets;
pub mod sorting;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use uuid::Uuid;

use crate::activity_coordinator::ActivityCoordinator;
use crate::adw;
use crate::adw::Banner;
use crate::glib;
use crate::gtk4::prelude::*;
use crate::i18n::i18n;
use crate::monitoring::MonitoringCoordinator;
use crate::sidebar::ConnectionSidebar;
use crate::split_view::SplitViewBridge;
use crate::state::{SharedAppState, try_with_state_mut, with_state};
use crate::terminal::{ChildExitHook, LOCAL_SHELL_PROTOCOL, TerminalNotebook, local_shell_label};
use crate::toast::ToastOverlay;
pub use types::*;

pub type SharedToastOverlay = Rc<ToastOverlay>;
pub type SharedTunnelManager = Rc<RefCell<rustconn_core::tunnel_manager::TunnelManager>>;

thread_local! {
    static BUSY_STACK: RefCell<Option<rustconn_core::BusyStack>> = const { RefCell::new(None) };
    static EXTERNAL_SESSIONS: RefCell<Option<Rc<crate::external_session::ExternalSessionRegistry>>> =
        const { RefCell::new(None) };
    static MAIN: RefCell<Option<Rc<MainWindow>>> = const { RefCell::new(None) };
}

/// The window's logic once the settings are loaded.
pub fn main_window() -> Option<Rc<MainWindow>> {
    MAIN.with(|m| m.borrow().clone())
}

/// Acquires a busy guard from the thread-local [`rustconn_core::BusyStack`].
///
/// Returns `None` if the stack has not been initialised yet (before
/// `MainWindow::new` runs). The returned [`rustconn_core::BusyGuard`] keeps the
/// header-bar spinner visible until dropped.
pub fn acquire_busy_guard() -> Option<rustconn_core::BusyGuard> {
    BUSY_STACK.with(|cell| cell.borrow().as_ref().map(rustconn_core::BusyStack::busy))
}

/// Returns the thread-local external viewer session registry.
///
/// Returns `None` before `MainWindow::new` has published it. Callers on the
/// launch path use it to register a spawned external viewer so its child
/// process is watched by the shared poll timer (issue #209).
pub fn external_session_registry() -> Option<Rc<crate::external_session::ExternalSessionRegistry>> {
    EXTERNAL_SESSIONS.with(|cell| cell.borrow().as_ref().map(Rc::clone))
}

/// Returns how many sessions a shutdown would end (pure).
///
/// `TerminalNotebook::session_count` only counts sessions that have a tab, so
/// the two tabless kinds are added here: sessions in a detached window (issue
/// #236) and sessions delegated to an external viewer (issue #209). Shared by
/// the main window's close handler and the `app.quit` action so both ask the
/// same question before showing the confirmation dialog.
#[must_use]
pub const fn open_session_count(tabbed: usize, detached: usize, external: usize) -> usize {
    tabbed + detached + external
}

/// Builds the body of the "jump host unavailable" question (issue #345).
///
/// Three short paragraphs, each a whole translatable sentence: what is wrong
/// with which connection's Jump Host setting, where an inherited setting comes
/// from, and what connecting now actually does — derived from
/// [`rustconn_core::connection::jump_chain::bastion_fallback`], so it never
/// says "directly" while a ProxyJump or the live part of the chain still applies.
pub(crate) fn skipped_bastion_body(
    state: &crate::state::AppState,
    conn: &rustconn_core::Connection,
    skipped: &crate::state::SkippedBastion,
) -> String {
    use crate::i18n::{i18n, i18n_f};
    use rustconn_core::connection::jump_chain::{
        BastionFallback, BastionRefOrigin, DanglingReason,
    };

    let dangling = &skipped.dangling;
    let source_name = state
        .get_connection(dangling.source_id)
        .map_or_else(|| conn.name.clone(), |c| c.name.clone());

    let mut paragraphs = vec![match dangling.reason {
        DanglingReason::Missing => i18n_f(
            "The jump host set for “{}” no longer exists.",
            &[&source_name],
        ),
        DanglingReason::SelfReference => i18n_f(
            "“{}” is set to use itself as its jump host.",
            &[&source_name],
        ),
    }];
    match dangling.origin {
        BastionRefOrigin::Connection => {}
        BastionRefOrigin::Group(group_id) => {
            let group_name = state
                .get_group(group_id)
                .map(|g| g.name.clone())
                .unwrap_or_default();
            paragraphs.push(i18n_f(
                "The setting is inherited from the group “{}”.",
                &[&group_name],
            ));
        }
        BastionRefOrigin::Network => {
            paragraphs.push(i18n("The setting is the Global Jump Host in Settings."));
        }
    }
    paragraphs.push(match skipped.fallback {
        BastionFallback::Direct => i18n_f(
            "Connecting to “{}” now reaches the server directly, without a jump host.",
            &[&conn.name],
        ),
        BastionFallback::RemainingRoute => i18n_f(
            "Connecting to “{}” now skips that jump host and uses only the rest of its configured route.",
            &[&conn.name],
        ),
    });
    paragraphs.join("\n\n")
}

/// Where a request to open a connection goes when it may already be running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenRoute {
    /// Focus this live embedded session.
    Focus(Uuid),
    /// The connection runs only in an external viewer window.
    AlreadyExternal,
    /// Nothing runs: start a new session.
    Launch,
}

/// Picks the route for opening a connection that may already be running.
///
/// A live embedded session wins over an external viewer, which can only be
/// reported, not raised. `external_running` is asked only when no embedded
/// session is live.
fn open_route(newest_live: Option<Uuid>, external_running: impl FnOnce() -> bool) -> OpenRoute {
    match newest_live {
        Some(session_id) => OpenRoute::Focus(session_id),
        None if external_running() => OpenRoute::AlreadyExternal,
        None => OpenRoute::Launch,
    }
}

/// Bridges hardware-key touch notifications from the worker thread that runs
/// `keepassxc-cli` to the main-thread banner (issue #350).
///
/// GTK widgets are `!Send`, so this cannot touch the banner directly. It sends
/// a `true` when a touch-waiting run starts and a `false` when it ends over an
/// `mpsc` channel; a `glib::timeout_add_local` drain on the main thread nets
/// the deltas into an in-flight count and reveals the banner while it is above
/// zero. `async_channel::Sender<bool>` is `Send + Sync`, which the
/// [`TouchObserver`](rustconn_core::secret::TouchObserver) bound requires, and
/// sending wakes the receiving future on the main loop.
struct BannerTouchObserver {
    tx: async_channel::Sender<bool>,
}

impl rustconn_core::secret::TouchObserver for BannerTouchObserver {
    fn touch_started(&self) {
        let _ = self.tx.try_send(true);
    }

    fn touch_finished(&self) {
        let _ = self.tx.try_send(false);
    }
}

pub fn shutdown_sessions_for_exit(notebook: &SharedNotebook) {
    crate::app::mark_shutting_down();
    if let Some(registry) = external_session_registry() {
        registry.shutdown();
    }
    rustconn_core::ssh_tunnel::stop_all_tunnels();
    notebook.shutdown_sessions();
}

fn reconnects_in_place(protocol: &str) -> bool {
    matches!(protocol, "ssh" | "telnet" | "winrm" | "serial" | "kubernetes" | "mosh")
        || protocol.starts_with("zerotrust")
}

pub mod fullscreen_header {
    /// Hides a sidebar that lies over the sessions in a narrow window.
    pub fn close_sidebar_for_session(_: crate::gtk4::Widget) {
        crate::ui::close_overlay_sidebar();
    }
}

pub struct MainWindow {
    pub window: crate::gtk4::ApplicationWindow,
    pub state: SharedAppState,
    pub sidebar: SharedSidebar,
    pub terminal_notebook: SharedNotebook,
    pub split_view: SharedSplitView,
    pub session_split_bridges: SessionSplitBridges,
    pub toast_overlay: SharedToastOverlay,
    pub monitoring: SharedMonitoring,
    pub activity_coordinator: SharedActivityCoordinator,
    pub tunnel_manager: SharedTunnelManager,
    pub quick_connect_history: SharedQuickConnectHistory,
    pub group_broadcast: group_broadcast::GroupBroadcast,
    /// Panes of these tabs mirror what is typed into one of them.
    pub split_broadcast: RefCell<HashSet<u64>>,
    /// Sessions that a split broadcast leaves out.
    pub split_broadcast_excluded: RefCell<HashSet<Uuid>>,
    pub busy: Rc<Cell<bool>>,
    pub config_banner: Banner,
    pub sync_banner: Rc<Banner>,
    pub secret_banner: Rc<Banner>,
    pub crash_banner: Banner,
    pub crash_log: RefCell<Option<std::path::PathBuf>>,
    pub touch_banner: Rc<Banner>,
}

impl MainWindow {
    pub fn install(state: SharedAppState) -> Rc<Self> {
        let sidebar = Rc::new(ConnectionSidebar::default());
        let notebook = TerminalNotebook::new();
        let monitoring = Rc::new(MonitoringCoordinator::new());
        let activity = Rc::new(ActivityCoordinator::new());
        let split_view: SharedSplitView = Rc::new(SplitViewBridge::default());
        let bridges: SessionSplitBridges = Rc::default();
        let toast_overlay = Rc::new(ToastOverlay);
        with_state(&state, |s| {
            let t = &s.settings().terminal;
            notebook.keep_history_on_reconnect.set(t.keep_history_on_reconnect);
            notebook.max_scrollback_on_reconnect.set(t.max_scrollback_on_reconnect);
            crate::terminal::apply_global_flags(t);
            notebook.show_welcome.set(s.settings().ui.show_welcome_on_startup);
            *sidebar.expanded.borrow_mut() = s.expanded_groups().clone();
        });

        let busy = Rc::new(Cell::new(false));
        let (tx, rx) = async_channel::unbounded::<bool>();
        let stack = rustconn_core::BusyStack::new(move |b| {
            let _ = tx.try_send(b);
        });
        BUSY_STACK.with(|c| *c.borrow_mut() = Some(stack));
        let b = busy.clone();
        glib::spawn_future_local(async move {
            while let Ok(on) = rx.recv().await {
                b.set(on);
                crate::ui::refresh();
            }
        });

        crate::script_runner::publish_script_runtime(crate::script_runner::ScriptRuntime::new(
            bridges.clone(),
            split_view.clone(),
            crate::gtk4::Widget.downgrade(),
            sidebar.clone(),
            monitoring.clone(),
        ));

        let external = {
            let (registered, ended, state) = (sidebar.clone(), sidebar.clone(), state.clone());
            crate::external_session::ExternalSessionRegistry::new(
                crate::external_session::ExternalSessionCallbacks {
                    on_registered: Box::new(move |session, conn| {
                        registered.increment_session_count(&conn.to_string(), session);
                        registered.set_external_session(&conn.to_string(), true);
                    }),
                    on_ended: Box::new(move |session, conn, history| {
                        ended.decrement_session_count(&conn.to_string(), session, false);
                        if let Some(entry) = history
                            && let Ok(mut s) = state.try_borrow_mut()
                        {
                            s.record_connection_end(entry);
                        }
                        let still = external_session_registry()
                            .is_some_and(|r| r.has_active_session(conn));
                        ended.set_external_session(&conn.to_string(), still);
                    }),
                },
            )
        };
        EXTERNAL_SESSIONS.with(|c| *c.borrow_mut() = Some(external));

        let touch_banner = Rc::new(Banner::default());
        let (tx, rx) = async_channel::unbounded::<bool>();
        rustconn_core::secret::set_touch_observer(Some(std::sync::Arc::new(BannerTouchObserver { tx })));
        *touch_banner.title.borrow_mut() = i18n("Touch your hardware key to unlock the password database");
        let banner = touch_banner.clone();
        glib::spawn_future_local(async move {
            let mut count = 0_i32;
            while let Ok(started) = rx.recv().await {
                count = (count + if started { 1 } else { -1 }).max(0);
                banner.set_revealed(count > 0);
            }
        });

        let w = Rc::new(Self {
            window: crate::gtk4::Widget,
            quick_connect_history: load_quick_connect_history(&state),
            state,
            sidebar,
            terminal_notebook: notebook,
            split_view,
            session_split_bridges: bridges,
            toast_overlay,
            monitoring,
            activity_coordinator: activity,
            tunnel_manager: Rc::new(RefCell::new(rustconn_core::tunnel_manager::TunnelManager::new())),
            group_broadcast: group_broadcast::GroupBroadcast::new(),
            split_broadcast: RefCell::default(),
            split_broadcast_excluded: RefCell::default(),
            busy,
            config_banner: Banner::default(),
            sync_banner: Rc::default(),
            secret_banner: Rc::default(),
            crash_banner: Banner::default(),
            crash_log: RefCell::default(),
            touch_banner,
        });
        if let Some(report) = rustconn_core::crash_report::take_pending_crash() {
            *w.crash_log.borrow_mut() = Some(report.path.clone());
            w.crash_banner.show(
                i18n("RustConn closed unexpectedly the last time it ran. A crash log was saved locally."),
                i18n("Open Log"),
                Some("win.open-crash-log"),
            );
        }
        MAIN.with(|m| *m.borrow_mut() = Some(w.clone()));
        w.wire_sessions();
        w.wire_reconnect();
        w.terminal_notebook.ensure_welcome();
        w.show_config_file_notice();
        crate::vault_ops::schedule_spa_key_move(&w.state);
        network_monitor::setup_network_monitor(&w.state, &w.terminal_notebook, &w.toast_overlay);
        resume_monitor::setup_resume_monitor(&w.state, &w.terminal_notebook, &w.toast_overlay);
        w
    }

    fn wire_sessions(self: &Rc<Self>) {
        let nb = &self.terminal_notebook;
        let weak = Rc::downgrade(self);
        let me = weak.clone();
        nb.set_on_page_closed(move |session, conn| {
            let Some(w) = me.upgrade() else { return };
            w.monitoring.stop_monitoring(session);
            w.activity_coordinator.stop(session);
            crate::script_runner::cancel_script_for_session(session);
            w.group_broadcast.forget(session);
            w.sidebar.decrement_session_count(&conn.to_string(), session, false);
            let enabled = with_state(&w.state, |s| s.settings().ui.auto_hide_sidebar_on_connect);
            let external = external_session_registry().map_or(0, |r| r.active_count());
            let left = w.terminal_notebook.session_count() + external;
            if let Some(a) = rustconn_core::config::sidebar_action_on_session_closed(enabled, left) {
                w.apply_sidebar_auto_action(a);
            }
            crate::ui::refresh();
        });
        let me = weak.clone();
        nb.set_on_session_created(move |session, conn| {
            let Some(w) = me.upgrade() else { return };
            Self::setup_activity_monitoring(
                &w.state,
                &w.terminal_notebook,
                &w.activity_coordinator,
                session,
                conn,
            );
            crate::script_runner::maybe_run_auto_scripts(
                w.state.clone(),
                w.terminal_notebook.clone(),
                w.sidebar.clone(),
                w.monitoring.clone(),
                conn,
                session,
            );
            group_broadcast::wire_group_broadcast_for_session(
                &w.group_broadcast,
                &w.terminal_notebook,
                session,
            );
            w.wire_split_broadcast(session);
            let enabled = with_state(&w.state, |s| s.settings().ui.auto_hide_sidebar_on_connect);
            if let Some(a) = rustconn_core::config::sidebar_action_on_session_shown(enabled) {
                w.apply_sidebar_auto_action(a);
            }
        });
        let me = weak.clone();
        nb.set_on_spawn_failed(move |conn| {
            if let Some(w) = me.upgrade() {
                w.sidebar.update_connection_status(&conn.to_string(), "failed");
            }
        });
        let me = weak.clone();
        nb.set_on_cloud_login(move |session, conn, login| {
            if let Some(w) = me.upgrade() {
                Self::start_cloud_login(&w.terminal_notebook, session, conn, login);
            }
        });
        let me = weak.clone();
        nb.set_on_recording_changed(move |conn, on| {
            let Some(w) = me.upgrade() else { return };
            let nb = &w.terminal_notebook;
            let still = on
                || nb.get_all_sessions().iter().any(|s| s.connection_id == conn && nb.is_recording(s.id));
            w.sidebar.update_connection_recording(&conn.to_string(), still);
        });
        nb.set_connection_icon_provider(move |conn| {
            weak.upgrade()
                .and_then(|w| w.state.try_borrow().ok()?.get_connection(conn)?.icon.clone())
                .filter(|i| !i.trim().is_empty())
                .unwrap_or_default()
        });
    }

    /// Mirrors what is typed into one pane to the other panes of the tab.
    fn wire_split_broadcast(self: &Rc<Self>, session: Uuid) {
        let weak = Rc::downgrade(self);
        let nb = Rc::downgrade(&self.terminal_notebook);
        self.terminal_notebook.connect_commit(session, move |text| {
            if crate::terminal::script_recorder::in_automated_send() {
                return;
            }
            let (Some(w), Some(nb)) = (weak.upgrade(), nb.upgrade()) else { return };
            let Some(tab) = nb.tab_of(session) else { return };
            let left_out = w.split_broadcast_excluded.borrow().clone();
            if !w.split_broadcast.borrow().contains(&tab.key) || left_out.contains(&session) {
                return;
            }
            w.group_broadcast.with_busy_guard(|| {
                for other in tab.sessions().into_iter().filter(|s| *s != session && !left_out.contains(s)) {
                    nb.send_text_to_session(other, text);
                }
            });
        });
    }

    pub fn apply_sidebar_auto_action(&self, a: rustconn_core::config::SidebarAutoAction) {
        self.sidebar.visible.set(matches!(a, rustconn_core::config::SidebarAutoAction::Show));
        crate::ui::refresh();
    }

    /// Starts a session again in its tab. Passwords come from the vault first.
    pub fn reconnect(self: &Rc<Self>, session: Uuid, conn: Uuid, forget_passwords: bool) {
        let nb = &self.terminal_notebook;
        let in_place =
            nb.get_session_info(session).is_some_and(|i| reconnects_in_place(&i.protocol));
        if forget_passwords || !in_place {
            self.reconnect_now(session, conn, forget_passwords);
            return;
        }
        let ids: Vec<Uuid> = self
            .state
            .try_borrow()
            .map(|s| std::iter::once(conn).chain(s.jump_password_ids(conn)).collect())
            .unwrap_or_default();
        let w = self.clone();
        crate::state::warm_connection_passwords(&self.state, &ids, move || {
            if w.terminal_notebook.get_session_info(session).is_some() {
                w.reconnect_now(session, conn, false);
            }
        });
    }

    fn reconnect_now(self: &Rc<Self>, session: Uuid, conn: Uuid, refresh: bool) {
        let nb = &self.terminal_notebook;
        if refresh {
            crate::state::forget_cached_credentials(&self.state, conn);
        }
        let Some(protocol) = nb.get_session_info(session).map(|i| i.protocol) else { return };
        if protocol == LOCAL_SHELL_PROTOCOL {
            if nb.prepare_for_reconnect(session) {
                let t = with_state(&self.state, |s| s.settings().terminal.clone());
                Self::start_local_shell_process(nb, session, &t);
            }
            return;
        }
        if reconnects_in_place(&protocol) && !refresh {
            let ok = if protocol == "ssh" {
                protocols::reconnect_ssh_in_place(
                    &self.state,
                    nb,
                    &self.sidebar,
                    &self.monitoring,
                    session,
                    conn,
                )
            } else {
                protocols::reconnect_generic_vte_in_place(&self.state, nb, &self.sidebar, session, conn)
            };
            if ok {
                Self::reactivate_activity_monitoring(
                    &self.state,
                    &self.activity_coordinator,
                    conn,
                    session,
                );
                return;
            }
        }
        // The new session takes the place of the old one.
        let place = nb.place_of(session);
        nb.close_tab(session);
        let nb2 = Rc::downgrade(nb);
        let observer = SessionStartObserver::new(move |new| {
            if let (Some(nb), Some(place)) = (nb2.upgrade(), place) {
                nb.restore_place(new, place);
            }
        });
        Self::start_connection_with_credential_resolution_observed(
            self.state.clone(),
            nb.clone(),
            self.split_view.clone(),
            self.sidebar.clone(),
            self.monitoring.clone(),
            conn,
            Some(self.activity_coordinator.clone()),
            Some(observer),
        );
    }

    fn wire_reconnect(self: &Rc<Self>) {
        let me = Rc::downgrade(self);
        self.terminal_notebook.set_on_reconnect(move |session, conn| {
            if let Some(w) = me.upgrade() {
                w.reconnect(session, conn, false);
            }
        });
    }

    fn show_config_file_notice(&self) {
        use crate::i18n::i18n_f;
        use crate::state::ConfigFileNotice as N;
        let notice = self.state.borrow_mut().take_config_file_notice();
        let text = match notice {
            None => return,
            Some(N::KeptUnreadable(kept)) => i18n_f(
                "Settings could not be read, so defaults are in use. The unreadable file was kept as {}.",
                &[&kept.display().to_string()],
            ),
            Some(N::WrittenByNewer(v)) => i18n_f(
                "These settings were saved by a newer RustConn ({}). A backup is kept before they are changed.",
                &[&v],
            ),
        };
        self.config_banner.show(text, i18n("Dismiss"), None);
    }
    pub fn show_sync_error(&self, group: &str, error: &str) {
        let t = crate::i18n::i18n_f("Cloud sync failed for '{}': {}", &[group, error]);
        self.sync_banner.show(t, i18n("Dismiss"), None);
    }

    pub fn open_sessions(&self) -> usize {
        let external = external_session_registry().map_or(0, |r| r.active_count());
        open_session_count(self.terminal_notebook.session_count(), 0, external)
    }

    /// Title and path for the header bar.
    pub fn header_title(&self) -> (String, String) {
        let nb = &self.terminal_notebook;
        let Ok(s) = self.state.try_borrow() else { return ("Putter".into(), String::new()) };
        let ui = &s.settings().ui;
        let active = nb.get_active_session_id();
        let title = active
            .filter(|_| ui.window_title_shows_connection)
            .and_then(|id| nb.page(id))
            .map(|p| p.title())
            .filter(|t| !t.is_empty())
            .map_or_else(|| "Putter".to_string(), |t| format!("Putter - {t}"));
        let path = active
            .filter(|_| ui.window_title_shows_path)
            .and_then(|id| nb.get_session_info(id))
            .and_then(|i| s.get_connection(i.connection_id)?.group_id)
            .and_then(|g| s.get_group_path(g));
        (title, path.unwrap_or_default())
    }

    /// Redraws the sidebar after the stored connections changed.
    pub fn reload_sidebar_preserving_state(_: &SharedAppState, sidebar: &SharedSidebar) {
        sidebar.invalidate_search_cache();
        crate::ui::refresh();
    }
    pub fn reload_sidebar(state: &SharedAppState, sidebar: &SharedSidebar) {
        Self::reload_sidebar_preserving_state(state, sidebar);
    }
}
