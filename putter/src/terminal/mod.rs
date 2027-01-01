//! The sessions of the main window: their terminals or remote screens, tabs,
//! panes, output relays, recordings and reconnect state.
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use rustconn_core::automation::{KeyElement, KeySequence};
use rustconn_core::config::TerminalSettings;
use rustconn_core::models::{
    AutomationConfig, BackspaceSends, ConnectionThemeOverride, DeleteSends, HighlightRule,
};
use rustconn_core::protocol::CloudLogin;
use rustconn_core::session::recording::{RecordingMetadata, metadata_path, write_metadata};
use rustconn_core::terminal_themes::{Color, TerminalTheme};
use rustconn_core::{CompiledHighlightRules, Variable};
use uuid::Uuid;

use crate::adw::TabPage;
use crate::automation::AutomationSession;
use crate::embedded_rdp::EmbeddedRdpWidget;
use crate::glib;
use crate::gtk4::Widget;
use crate::i18n::{i18n, i18n_f};
use crate::session::VncSessionWidget;
use crate::split_view::{Node, PaneId};
use crate::vte4::{SignalHandlerId, Terminal};

mod closing;
mod child_env;
#[cfg_attr(windows, path = "child_teardown_windows.rs")]
mod child_teardown;
mod established;
pub(crate) mod labels;
pub mod mouse_capture;
mod output;
mod output_start;
pub mod playback;
pub mod pty_relay;
#[cfg_attr(windows, path = "pty_spawn_windows.rs")]
pub mod pty_spawn;
mod reconnect;
mod recording;
pub mod safe_paste;
pub(crate) mod script_recorder;
mod spawn;
mod tabs;
mod types;

use child_env::build_child_env;
use child_env::{reap_child, watch_child_exit};
pub(crate) use child_env::ChildCleanup;
use established::EstablishedSessions;
use output::grid_size;
pub use closing::{CloseAsk, close_texts};
pub use output_start::ConnectionOutput;
pub use reconnect::Banner;
pub use tabs::{ConnectionFailure, Tab, TabKind, failure_target};
pub use types::*;

/// Parameters for fetching a recording that was made on the remote host.
#[derive(Clone, Debug)]
pub struct SshRecordingParams {
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub identity_file: Option<String>,
    pub agent_socket: Option<String>,
}

struct RemoteRecordingInfo {
    remote_data: String,
    remote_timing: String,
    local_data: PathBuf,
    local_timing: PathBuf,
    ssh_params: SshRecordingParams,
}

/// Which part of the app watches a child's exit. One callback per part.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChildExitHook {
    Disconnect,
    ActivityMonitor,
    Transcript,
    SessionLog,
}

type Shared<T> = Rc<RefCell<T>>;
type Callback2 = Shared<Option<Box<dyn Fn(Uuid, Uuid)>>>;
type Observer = Rc<dyn Fn(&[u8])>;

#[derive(Default)]
pub struct TerminalNotebook {
    pub tabs: RefCell<Vec<Rc<Tab>>>,
    pub selected: Cell<Option<u64>>,
    next_key: Cell<u64>,
    /// Sessions that are shown in windows of their own.
    pub detached: RefCell<HashSet<Uuid>>,
    pub show_welcome: Cell<bool>,
    sessions: Shared<HashMap<Uuid, TabPage>>,
    terminals: Shared<HashMap<Uuid, Terminal>>,
    session_widgets: Shared<HashMap<Uuid, SessionWidgetStorage>>,
    session_info: Shared<HashMap<Uuid, TerminalSession>>,
    automation_sessions: Shared<HashMap<Uuid, AutomationSession>>,
    pty_relays: Shared<HashMap<Uuid, pty_relay::PtyRelay>>,
    pty_size_timers: Shared<HashMap<Uuid, glib::SourceId>>,
    vte_child_pids: Shared<HashMap<Uuid, i32>>,
    output_filters: RefCell<HashMap<Uuid, Vec<String>>>,
    output_observers: Shared<HashMap<Uuid, Vec<Observer>>>,
    commit_forwarded: RefCell<HashSet<Uuid>>,
    exit_hooks: RefCell<HashMap<(Uuid, ChildExitHook), SignalHandlerId>>,
    cursor_row_base: RefCell<HashMap<Uuid, output_start::OutputStart>>,
    kept_history_rules: RefCell<HashMap<Uuid, String>>,
    disconnected_sessions: Shared<HashSet<Uuid>>,
    established_sessions: Shared<EstablishedSessions>,
    /// Sessions that show the "Connecting" card until the first output.
    connecting: Shared<HashSet<Uuid>>,
    pub banners: RefCell<HashMap<Uuid, Banner>>,
    poll_cancel_tokens: RefCell<HashMap<Uuid, std::sync::Arc<std::sync::atomic::AtomicBool>>>,
    short_lived_reconnects: RefCell<HashMap<Uuid, u32>>,
    auto_reconnect_eligible: RefCell<HashSet<Uuid>>,
    ssh_tunnels: RefCell<HashMap<Uuid, rustconn_core::ssh_tunnel::SshTunnel>>,
    active_recordings: RefCell<HashSet<Uuid>>,
    recording_paths: RefCell<HashMap<Uuid, (PathBuf, PathBuf, String, Instant)>>,
    remote_recordings: RefCell<HashMap<Uuid, RemoteRecordingInfo>>,
    script_recording: Shared<Option<script_recorder::ActiveScriptRecording>>,
    session_themes: RefCell<HashMap<Uuid, String>>,
    session_rules: RefCell<HashMap<Uuid, Vec<HighlightRule>>>,
    cluster_pending: RefCell<HashMap<Uuid, PendingCluster>>,
    pending_layout: RefCell<Option<tabs::PendingLayout>>,
    pub cluster_sessions: RefCell<HashMap<Uuid, ClusterTabs>>,
    pub keep_history_on_reconnect: Cell<bool>,
    pub max_scrollback_on_reconnect: Cell<Option<u32>>,
    on_reconnect: Callback2,
    on_cloud_login: RefCell<Option<Box<dyn Fn(Uuid, Uuid, CloudLogin)>>>,
    on_spawn_failed: RefCell<Option<Box<dyn Fn(Uuid)>>>,
    on_recording_changed: RefCell<Option<Box<dyn Fn(Uuid, bool)>>>,
    on_session_created: Callback2,
    on_page_closed: Callback2,
    icon_provider: RefCell<Option<Box<dyn Fn(Uuid) -> String>>>,
}

impl TerminalNotebook {
    pub fn new() -> Rc<Self> {
        let n = Self::default();
        n.next_key.set(1);
        Rc::new(n)
    }
    pub const fn widget(&self) -> Widget {
        Widget
    }
    pub const fn show_tab_view_content(&self) {}
    /// Sessions always live in the main window.
    pub fn is_detached(&self, id: Uuid) -> bool {
        self.detached.borrow().contains(&id)
    }
    pub fn detached_session_ids(&self) -> Vec<Uuid> {
        self.detached.borrow().iter().copied().collect()
    }
    pub fn get_terminal(&self, id: Uuid) -> Option<Terminal> {
        self.terminals.borrow().get(&id).cloned()
    }
    pub fn terminals(&self) -> Vec<(Uuid, Terminal)> {
        self.terminals.borrow().iter().map(|(k, v)| (*k, v.clone())).collect()
    }
    pub fn get_vnc_widget(&self, id: Uuid) -> Option<Rc<VncSessionWidget>> {
        match self.session_widgets.borrow().get(&id)? {
            SessionWidgetStorage::Vnc(w) => Some(w.clone()),
            _ => None,
        }
    }
    pub fn get_rdp_widget(&self, id: Uuid) -> Option<Rc<EmbeddedRdpWidget>> {
        match self.session_widgets.borrow().get(&id)? {
            SessionWidgetStorage::EmbeddedRdp(w) => Some(w.clone()),
            _ => None,
        }
    }
    pub fn get_session_info(&self, id: Uuid) -> Option<TerminalSession> {
        self.session_info.borrow().get(&id).cloned()
    }
    pub fn all_sessions(&self) -> Vec<TerminalSession> {
        let mut v: Vec<_> = self.session_info.borrow().values().cloned().collect();
        v.sort_by_key(|s| s.connected_at);
        v
    }
    pub fn live_sessions(&self) -> Vec<TerminalSession> {
        let gone = self.disconnected_sessions.borrow();
        self.all_sessions().into_iter().filter(|s| !gone.contains(&s.id)).collect()
    }
    pub fn sessions_map(&self) -> Shared<HashMap<Uuid, TabPage>> {
        self.sessions.clone()
    }
    pub fn page(&self, id: Uuid) -> Option<TabPage> {
        self.sessions.borrow().get(&id).cloned()
    }
    pub fn session_content_box(&self, id: Uuid) -> Option<Widget> {
        self.sessions.borrow().contains_key(&id).then_some(Widget)
    }
    pub fn get_session_container(&self, id: Uuid) -> Option<Widget> {
        self.session_content_box(id)
    }
    pub fn is_session_disconnected(&self, id: Uuid) -> bool {
        self.disconnected_sessions.borrow().contains(&id)
    }
    pub fn is_connecting(&self, id: Uuid) -> bool {
        self.connecting.borrow().contains(&id)
    }
    pub fn session_started_at(&self, id: Uuid) -> Option<chrono::DateTime<chrono::Utc>> {
        self.session_info.borrow().get(&id).map(TerminalSession::started_at)
    }
    pub fn store_ssh_tunnel(&self, id: Uuid, t: rustconn_core::ssh_tunnel::SshTunnel) {
        self.ssh_tunnels.borrow_mut().insert(id, t);
    }
    pub fn set_history_entry_id(&self, id: Uuid, entry: Uuid) {
        if let Some(i) = self.session_info.borrow_mut().get_mut(&id) {
            i.history_entry_id = Some(entry);
        }
    }
    pub fn set_log_file(&self, id: Uuid, path: PathBuf) {
        if let Some(i) = self.session_info.borrow_mut().get_mut(&id) {
            i.log_file = Some(path);
        }
    }
    /// Columns and rows of a terminal session.
    pub fn terminal_grid(&self, id: Uuid) -> Option<(u16, u16)> {
        let (rows, cols) = output::grid_size(&self.get_terminal(id)?);
        Some((cols, rows))
    }
    pub fn session_child_pid(&self, id: Uuid) -> Option<i32> {
        self.vte_child_pids.borrow().get(&id).copied()
    }
    /// Whether a full-screen or busy program runs in front of the local shell.
    pub fn has_foreground_job(&self, id: Uuid) -> bool {
        let shell = self.session_child_pid(id);
        self.pty_relays
            .borrow()
            .get(&id)
            .and_then(pty_relay::PtyRelay::foreground_pgrp)
            .is_some_and(|fg| Some(fg) != shell)
    }

    // ---- clusters -----------------------------------------------------------

    pub fn mark_cluster_pending(&self, cluster: Uuid, group: &str, connection: Uuid, in_window: bool) {
        self.cluster_pending.borrow_mut().insert(
            connection,
            PendingCluster { cluster_id: cluster, group: group.to_owned(), in_window },
        );
    }
    pub fn forget_cluster_pending(&self, connection: Uuid) {
        self.cluster_pending.borrow_mut().remove(&connection);
    }
    /// Closes every session that this cluster opened.
    pub fn close_cluster(&self, cluster: Uuid) {
        let tabs = self.cluster_sessions.borrow_mut().remove(&cluster);
        for id in tabs.into_iter().flat_map(|t| t.sessions) {
            self.close_tab(id);
        }
    }
    fn resolve_cluster_pending(&self, connection: Uuid, session: Uuid) {
        let Some(p) = self.cluster_pending.borrow_mut().remove(&connection) else { return };
        self.cluster_sessions
            .borrow_mut()
            .entry(p.cluster_id)
            .or_insert_with(|| ClusterTabs { group: p.group.clone(), sessions: Vec::new() })
            .sessions
            .push(session);
        if p.in_window {
            crate::ui::detached::join(p.cluster_id, &p.group, session);
        } else {
            self.set_tab_group(session, &p.group);
        }
    }

    // ---- hooks --------------------------------------------------------------

    pub fn connect_child_exited(&self, id: Uuid, hook: ChildExitHook, f: impl Fn(i32) + 'static) {
        let Some(t) = self.get_terminal(id) else { return };
        let sig = t.connect_child_exited(move |_, status| f(status));
        if let Some(old) = self.exit_hooks.borrow_mut().insert((id, hook), sig) {
            t.disconnect(old);
        }
    }
    pub fn connect_contents_changed(&self, id: Uuid, f: impl Fn() + 'static) {
        if let Some(t) = self.get_terminal(id) {
            t.connect_contents_changed(move |_| f());
        }
    }
    pub fn connect_cursor_moved(&self, id: Uuid, f: impl Fn() + 'static) {
        if let Some(t) = self.get_terminal(id) {
            t.connect_cursor_moved(move |_| f());
        }
    }
    pub fn connect_commit(&self, id: Uuid, f: impl Fn(&str) + 'static) {
        if let Some(t) = self.get_terminal(id) {
            t.connect_commit(move |_, text, _| f(text));
        }
    }
    pub fn set_on_reconnect(&self, f: impl Fn(Uuid, Uuid) + 'static) {
        *self.on_reconnect.borrow_mut() = Some(Box::new(f));
    }
    pub fn reconnect_callback(&self) -> Callback2 {
        self.on_reconnect.clone()
    }
    pub fn set_on_cloud_login(&self, f: impl Fn(Uuid, Uuid, CloudLogin) + 'static) {
        *self.on_cloud_login.borrow_mut() = Some(Box::new(f));
    }
    pub fn set_on_spawn_failed(&self, f: impl Fn(Uuid) + 'static) {
        *self.on_spawn_failed.borrow_mut() = Some(Box::new(f));
    }
    pub fn set_on_recording_changed(&self, f: impl Fn(Uuid, bool) + 'static) {
        *self.on_recording_changed.borrow_mut() = Some(Box::new(f));
    }
    pub fn set_on_session_created(&self, f: impl Fn(Uuid, Uuid) + 'static) {
        *self.on_session_created.borrow_mut() = Some(Box::new(f));
    }
    /// Called with the session and connection ids after a session is gone.
    pub fn set_on_page_closed(&self, f: impl Fn(Uuid, Uuid) + 'static) {
        *self.on_page_closed.borrow_mut() = Some(Box::new(f));
    }
    pub fn set_connection_icon_provider(&self, f: impl Fn(Uuid) -> String + 'static) {
        *self.icon_provider.borrow_mut() = Some(Box::new(f));
    }

    // ---- automation ---------------------------------------------------------

    fn arm_automation(
        &self,
        id: Uuid,
        terminal: &Terminal,
        automation: Option<&AutomationConfig>,
        variables: &[Variable],
        kept_history_rule: Option<String>,
    ) {
        let Some(cfg) = automation.filter(|c| !c.expect_rules.is_empty()) else { return };
        self.automation_sessions
            .borrow_mut()
            .insert(id, crate::automation::arm(terminal.clone(), cfg, variables, kept_history_rule));
    }
    pub fn reattach_automation(&self, id: Uuid, automation: &AutomationConfig, variables: &[Variable]) {
        if let Some(t) = self.get_terminal(id) {
            let rule = self.kept_history_rules.borrow().get(&id).cloned();
            self.arm_automation(id, &t, Some(automation), variables, rule);
        }
    }
    pub fn clear_automation_session(&self, id: Uuid) {
        self.automation_sessions.borrow_mut().remove(&id);
    }

    // ---- text and keys ------------------------------------------------------

    pub fn execute_key_sequence(&self, id: Uuid, sequence: &KeySequence) {
        let Some(t) = self.get_terminal(id) else { return };
        let mut delay = 0_u64;
        for element in sequence.elements.clone() {
            let bytes: Vec<u8> = match element {
                KeyElement::Wait(ms) => {
                    delay += u64::from(ms);
                    continue;
                }
                KeyElement::Text(s) => s.into_bytes(),
                KeyElement::SpecialKey(k) => k.to_vte_bytes().to_vec(),
                KeyElement::Variable(name) => {
                    tracing::warn!(variable = %name, "Unresolved variable in key sequence");
                    continue;
                }
            };
            let t = t.clone();
            let send = move || script_recorder::suppress_recording(|| t.feed_child(&bytes));
            if delay == 0 {
                send();
            } else {
                glib::timeout_add_local_once(std::time::Duration::from_millis(delay), send);
            }
        }
    }
    pub fn send_text_to_session(&self, id: Uuid, text: &str) {
        if let Some(t) = self.get_terminal(id) {
            script_recorder::suppress_recording(|| t.feed_child(text.as_bytes()));
        }
    }
    pub fn send_text(&self, text: &str) {
        if let Some(id) = self.get_active_session_id() {
            self.send_text_to_session(id, text);
        }
    }
    pub fn display_output(&self, id: Uuid, text: &str) {
        if let Some(t) = self.get_terminal(id) {
            t.feed(text.as_bytes());
        }
    }
    pub fn get_terminal_text(&self, id: Uuid) -> Option<String> {
        self.get_terminal(id).map(|t| screen_text(&t))
    }
    pub fn get_cursor_line_text(&self, id: Uuid) -> Option<String> {
        let t = self.get_terminal(id)?;
        let row = t.cursor_position().1;
        let line = output::rows_text(&t, row, row);
        if !line.trim().is_empty() {
            return Some(line);
        }
        output::rows_text(&t, (row - t.row_count() + 1).max(0), row)
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .map(str::to_owned)
    }

    // ---- settings, colors and highlights ------------------------------------

    pub fn apply_settings(
        &self,
        settings: &TerminalSettings,
        theme_override: impl Fn(Uuid) -> Option<ConnectionThemeOverride>,
    ) {
        apply_global_flags(settings);
        self.keep_history_on_reconnect.set(settings.keep_history_on_reconnect);
        self.session_themes.borrow_mut().clear();
        let base = crate::ui::schemes::terminal(&settings.color_theme);
        for (id, t) in self.terminals() {
            let over = self.get_session_info(id).and_then(|i| theme_override(i.connection_id));
            t.apply_settings(settings, themed(&base, over.as_ref()));
        }
    }
    pub fn set_session_theme(&self, id: Uuid, name: &str) {
        if let Some(t) = self.get_terminal(id) {
            *t.0.theme.borrow_mut() = crate::ui::schemes::terminal(name);
            self.session_themes.borrow_mut().insert(id, name.to_string());
            crate::ui::refresh();
        }
    }
    pub fn session_theme(&self, id: Uuid) -> Option<String> {
        self.session_themes.borrow().get(&id).cloned()
    }
    pub fn set_highlight_rules(
        &self,
        id: Uuid,
        global: &[HighlightRule],
        own: &[HighlightRule],
        builtin: bool,
    ) {
        self.session_rules.borrow_mut().insert(id, own.to_vec());
        if let Some(t) = self.get_terminal(id) {
            *t.0.highlight.borrow_mut() =
                Some(CompiledHighlightRules::compile_with_options(global, own, builtin));
        }
    }
    pub fn reapply_highlight_rules(&self, global: &[HighlightRule], builtin: bool) {
        let all: Vec<_> = self.session_rules.borrow().iter().map(|(k, v)| (*k, v.clone())).collect();
        for (id, own) in all {
            self.set_highlight_rules(id, global, &own, builtin);
        }
    }

    // ---- shutdown -----------------------------------------------------------

    pub fn flush_active_recordings(&self) {
        let ids: Vec<Uuid> = self.active_recordings.borrow().iter().copied().collect();
        for id in ids {
            self.stop_recording_blocking(id);
        }
    }
    pub fn shutdown_sessions(&self) {
        for w in self.session_widgets.borrow().values() {
            match w {
                SessionWidgetStorage::ExternalProcess(p) => {
                    if let Some(mut c) = p.borrow_mut().take() {
                        let _ = c.kill();
                        let _ = c.wait();
                    }
                }
                SessionWidgetStorage::Vnc(v) => v.disconnect(),
                SessionWidgetStorage::EmbeddedRdp(r) => r.disconnect(),
            }
        }
        for (_, timer) in self.pty_size_timers.borrow_mut().drain() {
            timer.remove();
        }
        self.pty_relays.borrow_mut().clear();
        let pids: Vec<i32> = self.vte_child_pids.borrow_mut().drain().map(|(_, p)| p).collect();
        child_teardown::terminate_child_groups_blocking(&pids);
        self.ssh_tunnels.borrow_mut().clear();
    }
}

/// Text of the rows on screen.
pub fn screen_text(t: &Terminal) -> String {
    let (_, row) = t.cursor_position();
    let n = t.row_count();
    output::rows_text(t, (row - n + 1).max(0), row + n - 1)
}

/// Settings that apply to every terminal at once.
pub fn apply_global_flags(s: &TerminalSettings) {
    mouse_capture::set_enabled(s.disable_app_mouse_capture);
    mouse_capture::set_wheel_paging(s.wheel_pages_on_alt_screen);
    safe_paste::set_confirm_multiline_paste(s.confirm_multiline_paste);
}

/// `base` with the colors a connection sets for itself.
pub fn themed(base: &TerminalTheme, o: Option<&ConnectionThemeOverride>) -> TerminalTheme {
    let mut t = base.clone();
    if let Some(o) = o {
        let set = |slot: &mut Color, hex: &Option<String>| {
            if let Some(c) = hex.as_deref().map(Color::from_hex) {
                *slot = c;
            }
        };
        set(&mut t.background, &o.background);
        set(&mut t.foreground, &o.foreground);
        set(&mut t.cursor, &o.cursor);
    }
    t
}

pub mod termprops {
    /// Calls `f` with the exit code whenever the shell reports a finished command.
    pub fn connect_command_finished(
        t: &crate::vte4::Terminal,
        f: impl Fn(Option<u64>) + 'static,
    ) -> bool {
        t.connect_command_finished(f);
        true
    }
}

/// Gives every terminal the changed settings.
pub fn apply_settings_to_all(w: &crate::window::MainWindow, settings: &TerminalSettings) {
    let state = w.state.clone();
    w.terminal_notebook
        .apply_settings(settings, |c| crate::window::protocols::state_theme_override(&state, c));
}
