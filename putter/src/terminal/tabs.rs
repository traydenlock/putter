//! Tabs and their panes.
use super::*;

/// A connection that failed before a session could start.
#[derive(Debug, Clone)]
pub struct ConnectionFailure {
    pub connection_id: Uuid,
    pub name: String,
    pub target: Option<String>,
    pub reason: Option<String>,
}

/// Panes that wait for the sessions of a workspace.
pub struct PendingLayout {
    waiting: Vec<Uuid>,
    early: Vec<Uuid>,
    panes: Vec<PaneId>,
    tab: Option<u64>,
    count: usize,
    ratio: f64,
    size: (f32, f32),
}

pub enum TabKind {
    Welcome,
    Panes(RefCell<Node>),
    Failure(ConnectionFailure),
    Playback(Rc<playback::Playback>),
}

pub struct Tab {
    pub key: u64,
    pub kind: TabKind,
    /// Title and icon of tabs without a session.
    pub page: TabPage,
    pub focused: Cell<PaneId>,
    /// Shows only the focused pane.
    pub zoomed: Cell<bool>,
}

impl Tab {
    pub fn sessions(&self) -> Vec<Uuid> {
        match &self.kind {
            TabKind::Panes(n) => n.borrow().leaves().into_iter().filter_map(|l| l.1).collect(),
            _ => Vec::new(),
        }
    }
    pub fn active_session(&self) -> Option<Uuid> {
        let TabKind::Panes(n) = &self.kind else { return None };
        let leaves = n.borrow().leaves();
        leaves.iter().find(|l| l.0 == self.focused.get()).or(leaves.first()).and_then(|l| l.1)
    }
    pub fn is_split(&self) -> bool {
        matches!(&self.kind, TabKind::Panes(n) if n.borrow().is_split())
    }
}

/// `user@host:port` as the failure page shows it.
pub fn failure_target(conn: &rustconn_core::Connection) -> Option<String> {
    use rustconn_core::models::ProtocolType;
    let host = conn.host.trim();
    if host.is_empty() {
        return None;
    }
    if matches!(
        conn.protocol,
        ProtocolType::Web | ProtocolType::Serial | ProtocolType::Kubernetes | ProtocolType::ZeroTrust
    ) {
        return Some(host.to_owned());
    }
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let address = if conn.port == 0 { host } else { format!("{host}:{}", conn.port) };
    Some(match conn.username.as_deref().map(str::trim) {
        Some(user) if !user.is_empty() => format!("{user}@{address}"),
        _ => address,
    })
}

impl TerminalNotebook {
    fn key(&self) -> u64 {
        let k = self.next_key.get();
        self.next_key.set(k + 1);
        k
    }
    pub(super) fn add_tab(&self, kind: TabKind, page: TabPage) -> Rc<Tab> {
        let focused = match &kind {
            TabKind::Panes(n) => n.borrow().leaves()[0].0,
            _ => 0,
        };
        let tab = Rc::new(Tab {
            key: self.key(),
            kind,
            page,
            focused: Cell::new(focused),
            zoomed: Cell::new(false),
        });
        self.tabs.borrow_mut().push(tab.clone());
        self.select(tab.key);
        tab
    }
    pub fn tab(&self, key: u64) -> Option<Rc<Tab>> {
        self.tabs.borrow().iter().find(|t| t.key == key).cloned()
    }
    pub fn selected_tab(&self) -> Option<Rc<Tab>> {
        self.selected.get().and_then(|k| self.tab(k))
    }
    /// `None` shows the welcome page.
    pub fn select(&self, key: u64) {
        self.selected.set(Some(key));
        for t in self.tabs.borrow().iter() {
            for s in t.sessions() {
                if let Some(p) = self.page(s) {
                    p.0.selected.set(t.key == key);
                }
            }
        }
        if let Some(t) = self.tab(key) {
            for s in t.sessions() {
                self.clear_tab_notification(s);
            }
            if let Some(id) = t.active_session() {
                self.focus_session(id);
            }
        }
        crate::ui::refresh();
    }
    fn focus_session(&self, id: Uuid) {
        if let Some(t) = self.get_terminal(id) {
            t.grab_focus();
        } else {
            crate::ui::post(move |v, w, cx| v.focus_screen(id, w, cx));
        }
    }
    pub fn focus_pane(&self, tab: &Tab, pane: PaneId) {
        tab.focused.set(pane);
        if let Some(id) = tab.active_session() {
            self.focus_session(id);
        }
        crate::ui::refresh();
    }
    pub fn tab_of(&self, id: Uuid) -> Option<Rc<Tab>> {
        self.tabs.borrow().iter().find(|t| t.sessions().contains(&id)).cloned()
    }
    pub fn switch_to_tab(&self, id: Uuid) {
        if let Some(t) = self.tab_of(id) {
            if let TabKind::Panes(n) = &t.kind
                && let Some(p) = n.borrow().pane_of(id)
            {
                t.focused.set(p);
            }
            self.select(t.key);
        }
    }
    pub fn get_active_session_id(&self) -> Option<Uuid> {
        self.selected_tab().and_then(|t| t.active_session())
    }
    pub fn get_active_terminal(&self) -> Option<Terminal> {
        self.get_active_session_id().and_then(|id| self.get_terminal(id))
    }
    pub fn ordered_session_ids(&self) -> Vec<Uuid> {
        self.tabs.borrow().iter().flat_map(|t| t.sessions()).collect()
    }
    /// Moves the selection by `step` tabs, around the ends.
    pub fn cycle(&self, step: isize) {
        let next = {
            let tabs = self.tabs.borrow();
            if tabs.is_empty() {
                return;
            }
            let at = tabs.iter().position(|t| Some(t.key) == self.selected.get()).unwrap_or(0);
            tabs[(at as isize + step).rem_euclid(tabs.len() as isize) as usize].key
        };
        self.select(next);
    }
    /// Puts a tab at a position, after a drag.
    pub fn place_tab(&self, key: u64, at: usize) {
        let mut tabs = self.tabs.borrow_mut();
        if let Some(from) = tabs.iter().position(|t| t.key == key) {
            let t = tabs.remove(from);
            let at = at.min(tabs.len());
            tabs.insert(at, t);
        }
        drop(tabs);
        crate::ui::refresh();
    }
    /// Drops a session on a pane: the two sessions change places, or an empty
    /// pane takes it.
    pub fn drop_on_pane(&self, id: Uuid, tab: &Rc<Tab>, pane: PaneId) {
        let TabKind::Panes(n) = &tab.kind else { return };
        let other = n.borrow().leaves().into_iter().find(|l| l.0 == pane).and_then(|l| l.1);
        let Some(from) = self.tab_of(id) else { return };
        match other {
            None => self.move_session_to_pane(id, tab, pane),
            Some(o) if o == id => {}
            Some(o) => {
                let TabKind::Panes(m) = &from.kind else { return };
                let Some(old) = m.borrow().pane_of(id) else { return };
                m.borrow_mut().set_session(old, Some(o));
                n.borrow_mut().set_session(pane, Some(id));
                self.focus_pane(tab, pane);
                self.select(tab.key);
            }
        }
    }
    pub fn move_tab(&self, key: u64, step: isize) {
        let mut tabs = self.tabs.borrow_mut();
        if let Some(at) = tabs.iter().position(|t| t.key == key) {
            let to = at as isize + step;
            if to >= 0 && (to as usize) < tabs.len() {
                tabs.swap(at, to as usize);
            }
        }
        drop(tabs);
        crate::ui::refresh();
    }

    // ---- creating -----------------------------------------------------------

    /// Shows the welcome page while no other tab is open.
    pub fn ensure_welcome(&self) {
        if self.show_welcome.get() && self.tabs.borrow().is_empty() {
            self.add_tab(TabKind::Welcome, TabPage::new(&i18n("Welcome"), "go-home-symbolic"));
        }
    }
    /// Shows the welcome page, adding it when it is not there.
    pub fn open_welcome(&self) {
        let there = self.tabs.borrow().iter().find(|t| matches!(t.kind, TabKind::Welcome)).map(|t| t.key);
        match there {
            Some(k) => self.selected.set(Some(k)),
            None => {
                self.add_tab(TabKind::Welcome, TabPage::new(&i18n("Welcome"), "go-home-symbolic"));
            }
        }
        crate::ui::refresh();
    }
    fn remove_welcome(&self) {
        self.tabs.borrow_mut().retain(|t| !matches!(t.kind, TabKind::Welcome));
    }
    /// Shows the icon of an edited connection on its open tabs.
    pub fn refresh_connection_icon(&self, connection_id: Uuid) {
        let custom = self.connection_icon_for(connection_id);
        for (id, info) in self.session_info.borrow().iter() {
            if info.connection_id == connection_id
                && let Some(page) = self.sessions.borrow().get(id)
            {
                let plain = labels::protocol_icon(&info.protocol).to_string();
                page.set_icon(if custom.is_empty() { &plain } else { &custom });
            }
        }
    }
    fn add_session(
        &self,
        id: Uuid,
        connection_id: Uuid,
        title: &str,
        protocol: &str,
        host: Option<String>,
        is_embedded: bool,
    ) {
        let icon = Some(self.connection_icon_for(connection_id))
            .filter(|_| protocol != super::LOCAL_SHELL_PROTOCOL)
            .filter(|i| !i.is_empty())
            .unwrap_or_else(|| match protocol {
                super::LOCAL_SHELL_PROTOCOL => "square-terminal".to_string(),
                p => labels::protocol_icon(p).to_string(),
            });
        self.sessions.borrow_mut().insert(id, TabPage::new(title, &icon));
        self.session_info.borrow_mut().insert(
            id,
            TerminalSession {
                id,
                connection_id,
                name: title.to_string(),
                custom_label: false,
                protocol: protocol.to_string(),
                is_embedded,
                host,
                log_file: None,
                history_entry_id: None,
                tab_group: None,
                tab_color_index: None,
                connected_at: chrono::Utc::now(),
                reconnected_at: None,
                title_host: None,
            },
        );
        self.remove_welcome();
        self.close_failure_tab(connection_id);
        // A split that waits for a session takes it into its empty pane.
        let waiting = self.selected_tab().filter(|t| t.is_split() && t.active_session().is_none());
        if let Some(tab) = waiting {
            if let TabKind::Panes(n) = &tab.kind {
                n.borrow_mut().set_session(tab.focused.get(), Some(id));
            }
            self.select(tab.key);
        } else {
            let leaf = Node::Leaf { id: self.key(), session: Some(id) };
            self.add_tab(TabKind::Panes(RefCell::new(leaf)), TabPage::default());
        }
        if let Some(cb) = &*self.on_session_created.borrow() {
            cb(id, connection_id);
        }
        self.resolve_cluster_pending(connection_id, id);
        crate::ui::detached::claim(connection_id, id);
        self.resolve_layout(connection_id, id);
    }
    /// Remembers which connections share a tab once their sessions exist. The
    /// first one owns the tab.
    pub fn expect_layout(&self, connections: Vec<Uuid>, panes: usize, ratio: f64, size: (f32, f32)) {
        *self.pending_layout.borrow_mut() =
            Some(PendingLayout { waiting: connections, early: vec![], panes: vec![], tab: None, count: panes, ratio, size });
    }
    fn resolve_layout(&self, connection: Uuid, session: Uuid) {
        let mut slot = self.pending_layout.borrow_mut();
        let Some(l) = slot.as_mut() else { return };
        let Some(at) = l.waiting.iter().position(|c| *c == connection) else { return };
        l.waiting.remove(at);
        let owner = l.tab.is_none() && at == 0;
        if owner {
            let Some(tab) = self.tab_of(session) else { return };
            let TabKind::Panes(n) = &tab.kind else { return };
            let plan = rustconn_core::split::balanced_split_plan(
                f64::from(l.size.0),
                f64::from(l.size.1),
                l.count.saturating_sub(1),
            );
            let mut panes = vec![n.borrow().leaves()[0].0];
            for step in &plan {
                let (split, leaf) = (self.key(), self.key());
                if n.borrow_mut().split(panes[step.target], !step.horizontal, split, leaf) {
                    panes.push(leaf);
                }
            }
            if let Node::Split { ratio, .. } = &mut *n.borrow_mut() {
                *ratio = l.ratio as f32;
            }
            l.panes = panes.split_off(1);
            l.panes.reverse();
            l.tab = Some(tab.key);
        } else {
            l.early.push(session);
        }
        let mut moves = vec![];
        if l.tab.is_some() {
            for s in std::mem::take(&mut l.early) {
                if let Some(p) = l.panes.pop() {
                    moves.push((s, p));
                }
            }
        }
        let (key, done) = (l.tab, l.waiting.is_empty());
        if done {
            *slot = None;
        }
        drop(slot);
        if let Some(tab) = key.and_then(|k| self.tab(k)) {
            for (s, p) in moves {
                self.move_session_to_pane(s, &tab, p);
            }
        }
    }
    #[expect(clippy::too_many_arguments, reason = "same shape as the original's call sites")]
    pub fn create_terminal_tab_with_settings(
        &self,
        connection_id: Uuid,
        title: &str,
        protocol: &str,
        automation: Option<&AutomationConfig>,
        settings: &TerminalSettings,
        theme_override: Option<&ConnectionThemeOverride>,
        variables: &[Variable],
    ) -> Uuid {
        apply_global_flags(settings);
        self.keep_history_on_reconnect.set(settings.keep_history_on_reconnect);
        let id = Uuid::new_v4();
        let base = TerminalTheme::resolve(&settings.color_theme, crate::ui::is_dark());
        let terminal = Terminal::new(settings, themed(&base, theme_override));
        self.arm_automation(id, &terminal, automation, variables, None);
        self.terminals.borrow_mut().insert(id, terminal.clone());
        self.add_session(id, connection_id, title, protocol, None, true);
        self.watch_first_output(id, protocol, &terminal);
        id
    }
    /// The "Connecting" card goes with the first output, a key press or the exit.
    fn watch_first_output(&self, id: Uuid, protocol: &str, terminal: &Terminal) {
        if protocol == LOCAL_SHELL_PROTOCOL {
            return;
        }
        if protocol == "serial" {
            self.mark_session_established(id);
            return;
        }
        self.rearm_connecting(id);
        let (connecting, mark) = (self.connecting.clone(), self.established_marker(id));
        self.add_output_observer(id, move |chunk| {
            if connecting.borrow().contains(&id) && rustconn_core::session::has_printable_text(chunk) {
                connecting.borrow_mut().remove(&id);
                mark();
            }
        });
        let connecting = self.connecting.clone();
        terminal.connect_child_exited(move |_, _| {
            connecting.borrow_mut().remove(&id);
        });
        let connecting = self.connecting.clone();
        terminal.connect_commit(move |_, text, _| {
            if !text.is_empty() && !text.starts_with('\u{1b}') {
                connecting.borrow_mut().remove(&id);
            }
        });
    }
    pub(super) fn rearm_connecting(&self, id: Uuid) {
        let Some(info) = self.get_session_info(id) else { return };
        match info.protocol.as_str() {
            LOCAL_SHELL_PROTOCOL => {}
            "serial" => self.mark_session_established(id),
            _ => {
                self.clear_session_established(id);
                self.connecting.borrow_mut().insert(id);
                if let Some(p) = self.page(id) {
                    p.set_loading(true);
                }
            }
        }
    }
    pub(super) fn dismiss_connecting(&self, id: Uuid) {
        self.connecting.borrow_mut().remove(&id);
    }
    pub fn create_vnc_session_tab(self: &Rc<Self>, connection_id: Uuid, title: &str) -> Uuid {
        self.create_vnc_session_tab_with_host(connection_id, title, "")
    }
    pub fn create_vnc_session_tab_with_host(
        self: &Rc<Self>,
        connection_id: Uuid,
        title: &str,
        host: &str,
    ) -> Uuid {
        let id = Uuid::new_v4();
        let w = Rc::new(VncSessionWidget::new());
        let weak = Rc::downgrade(self);
        w.connect_view_only_changed(move |on| {
            if let Some(n) = weak.upgrade() {
                n.set_view_only_marker(id, on);
            }
        });
        w.connect_frame_arrived(self.established_marker(id));
        w.connect_connecting_changed(self.tab_loading_setter(id));
        self.session_widgets.borrow_mut().insert(id, SessionWidgetStorage::Vnc(w));
        let host = (!host.is_empty()).then(|| host.to_owned());
        self.add_session(id, connection_id, title, "vnc", host, true);
        id
    }
    pub fn add_embedded_rdp_tab(
        self: &Rc<Self>,
        id: Uuid,
        connection_id: Uuid,
        title: &str,
        w: Rc<EmbeddedRdpWidget>,
    ) {
        let weak = Rc::downgrade(self);
        w.connect_view_only_changed(move |on| {
            if let Some(n) = weak.upgrade() {
                n.set_view_only_marker(id, on);
            }
        });
        w.connect_frame_arrived(self.established_marker(id));
        w.connect_connecting_changed(self.tab_loading_setter(id));
        self.session_widgets.borrow_mut().insert(id, SessionWidgetStorage::EmbeddedRdp(w));
        self.add_session(id, connection_id, title, "rdp", None, true);
    }
    /// A tab for a client that runs in a window of its own.
    pub fn add_embedded_session_tab(
        &self,
        id: Uuid,
        connection_id: Uuid,
        title: &str,
        protocol: &str,
        _: &Widget,
        process: Option<Rc<RefCell<Option<std::process::Child>>>>,
    ) {
        if let Some(p) = process {
            self.session_widgets.borrow_mut().insert(id, SessionWidgetStorage::ExternalProcess(p));
        }
        self.add_session(id, connection_id, title, protocol, None, false);
    }
    pub fn external_process(&self, id: Uuid) -> Option<Rc<RefCell<Option<std::process::Child>>>> {
        match self.session_widgets.borrow().get(&id)? {
            SessionWidgetStorage::ExternalProcess(p) => Some(p.clone()),
            _ => None,
        }
    }

    // ---- panes --------------------------------------------------------------

    /// Splits the focused pane; `columns` puts the new one to the right.
    pub fn split_focused(&self, columns: bool) {
        let Some(tab) = self.selected_tab() else { return };
        let TabKind::Panes(n) = &tab.kind else { return };
        let (split, leaf) = (self.key(), self.key());
        if n.borrow_mut().split(tab.focused.get(), columns, split, leaf) {
            tab.zoomed.set(false);
            self.focus_pane(&tab, leaf);
        }
    }
    /// Shows other sessions next to the one of a tab, in a balanced grid.
    pub fn split_with(&self, tab: u64, guests: &[Uuid], (w, h): (f32, f32)) {
        let Some(tab) = self.tab(tab) else { return };
        let TabKind::Panes(n) = &tab.kind else { return };
        let mut panes = vec![n.borrow().leaves()[0].0];
        let plan = rustconn_core::split::balanced_split_plan(f64::from(w), f64::from(h), guests.len());
        for (step, guest) in plan.iter().zip(guests) {
            let (split, leaf) = (self.key(), self.key());
            if n.borrow_mut().split(panes[step.target], !step.horizontal, split, leaf) {
                panes.push(leaf);
                self.move_session_to_pane(*guest, &tab, leaf);
            }
        }
        self.focus_pane(&tab, panes[0]);
        self.select(tab.key);
    }
    /// Closes a pane; its session goes back to a tab of its own.
    pub fn close_pane(&self, tab: &Rc<Tab>, pane: PaneId) {
        let TabKind::Panes(n) = &tab.kind else { return };
        let session = n.borrow().leaves().iter().find(|l| l.0 == pane).and_then(|l| l.1);
        if !n.borrow_mut().remove(pane) {
            return;
        }
        let first = n.borrow().leaves()[0].0;
        tab.focused.set(first);
        tab.zoomed.set(false);
        if let Some(id) = session {
            let leaf = Node::Leaf { id: self.key(), session: Some(id) };
            self.add_tab(TabKind::Panes(RefCell::new(leaf)), TabPage::default());
        }
        self.select(tab.key);
    }
    /// Takes a session out of the tabs, for a window of its own.
    pub fn detach(&self, id: Uuid) {
        if let Some(tab) = self.tab_of(id)
            && let TabKind::Panes(n) = &tab.kind
        {
            let pane = n.borrow().pane_of(id);
            if let Some(p) = pane {
                n.borrow_mut().set_session(p, None);
                if n.borrow_mut().remove(p) {
                    let first = n.borrow().leaves()[0].0;
                    tab.focused.set(first);
                } else {
                    self.drop_tab(tab.key);
                }
            }
        }
        self.detached.borrow_mut().insert(id);
        crate::ui::refresh();
    }
    /// Brings a session from its own window back into a tab.
    pub fn attach(&self, id: Uuid) {
        if self.detached.borrow_mut().remove(&id) && self.get_session_info(id).is_some() {
            self.remove_welcome();
            let leaf = Node::Leaf { id: self.key(), session: Some(id) };
            self.add_tab(TabKind::Panes(RefCell::new(leaf)), TabPage::default());
        }
    }
    /// Moves a session into a pane. A tab that this leaves empty goes away.
    pub fn move_session_to_pane(&self, id: Uuid, tab: &Rc<Tab>, pane: PaneId) {
        let TabKind::Panes(target) = &tab.kind else { return };
        if let Some(from) = self.tab_of(id)
            && let TabKind::Panes(n) = &from.kind
        {
            let old = n.borrow().pane_of(id);
            if let Some(old) = old {
                if from.key == tab.key && old == pane {
                    return;
                }
                n.borrow_mut().set_session(old, None);
                if !n.borrow_mut().remove(old) {
                    self.tabs.borrow_mut().retain(|t| t.key != from.key);
                } else if from.key != tab.key {
                    let first = n.borrow().leaves()[0].0;
                    from.focused.set(first);
                }
            }
        }
        target.borrow_mut().set_session(pane, Some(id));
        tab.focused.set(pane);
        self.select(tab.key);
    }

    // ---- failures and playback ----------------------------------------------

    pub fn show_connection_failure(&self, failure: &ConnectionFailure) {
        self.forget_cluster_pending(failure.connection_id);
        self.close_failure_tab(failure.connection_id);
        let page = TabPage::new(&failure.name, "dialog-error-symbolic");
        page.set_tooltip(&i18n_f("Connection to ‘{}’ failed", &[&failure.name]));
        self.add_tab(TabKind::Failure(failure.clone()), page);
    }
    pub fn failure_tab_of(&self, connection: Uuid) -> Option<TabPage> {
        self.tabs
            .borrow()
            .iter()
            .find(|t| matches!(&t.kind, TabKind::Failure(f) if f.connection_id == connection))
            .map(|t| t.page.clone())
    }
    pub fn close_failure_tab(&self, connection: Uuid) {
        let key = self
            .tabs
            .borrow()
            .iter()
            .find(|t| matches!(&t.kind, TabKind::Failure(f) if f.connection_id == connection))
            .map(|t| t.key);
        if let Some(k) = key {
            self.drop_tab(k);
        }
    }

    // ---- closing ------------------------------------------------------------

    fn drop_tab(&self, key: u64) {
        let next = {
            let mut tabs = self.tabs.borrow_mut();
            let Some(at) = tabs.iter().position(|t| t.key == key) else { return };
            tabs.remove(at);
            tabs.get(at).or_else(|| tabs.last()).map(|t| t.key)
        };
        if self.selected.get() == Some(key) {
            match next {
                Some(k) => self.select(k),
                None => {
                    self.selected.set(None);
                    self.ensure_welcome();
                }
            }
        }
        crate::ui::refresh();
    }
    /// Closes a tab with every session in it, without asking.
    pub fn close_whole_tab(&self, key: u64) {
        let Some(tab) = self.tab(key) else { return };
        let ids = tab.sessions();
        self.drop_tab(key);
        for id in ids {
            self.end_session(id);
        }
    }
    /// Closes one session, and its tab or pane, without asking.
    pub fn close_tab(&self, id: Uuid) {
        if let Some(tab) = self.tab_of(id)
            && let TabKind::Panes(n) = &tab.kind
        {
            let pane = n.borrow().pane_of(id);
            if let Some(p) = pane {
                n.borrow_mut().set_session(p, None);
                if n.borrow_mut().remove(p) {
                    let first = n.borrow().leaves()[0].0;
                    tab.focused.set(first);
                    self.select(self.selected.get().unwrap_or(tab.key));
                } else {
                    self.drop_tab(tab.key);
                }
            }
        }
        self.end_session(id);
    }
    fn end_session(&self, id: Uuid) {
        let Some(info) = self.get_session_info(id) else { return };
        self.stop_recording(id);
        self.finalize_recording_for_session(id);
        self.cancel_poll(id);
        self.teardown_relay(id);
        if let Some(pid) = self.vte_child_pids.borrow_mut().remove(&id) {
            child_teardown::terminate_child_group(pid);
        }
        match self.session_widgets.borrow_mut().remove(&id) {
            Some(SessionWidgetStorage::Vnc(w)) => w.disconnect(),
            Some(SessionWidgetStorage::EmbeddedRdp(w)) => w.disconnect(),
            Some(SessionWidgetStorage::ExternalProcess(p)) => {
                if let Some(mut c) = p.borrow_mut().take() {
                    let _ = c.kill();
                    std::thread::spawn(move || c.wait());
                }
            }
            None => {}
        }
        if let Some(cb) = &*self.on_page_closed.borrow() {
            cb(id, info.connection_id);
        }
        self.ssh_tunnels.borrow_mut().remove(&id);
        self.terminals.borrow_mut().remove(&id);
        self.sessions.borrow_mut().remove(&id);
        self.session_info.borrow_mut().remove(&id);
        self.automation_sessions.borrow_mut().remove(&id);
        self.output_observers.borrow_mut().remove(&id);
        self.output_filters.borrow_mut().remove(&id);
        self.commit_forwarded.borrow_mut().remove(&id);
        self.exit_hooks.borrow_mut().retain(|k, _| k.0 != id);
        self.cursor_row_base.borrow_mut().remove(&id);
        self.kept_history_rules.borrow_mut().remove(&id);
        self.disconnected_sessions.borrow_mut().remove(&id);
        self.connecting.borrow_mut().remove(&id);
        self.clear_session_established(id);
        self.banners.borrow_mut().remove(&id);
        self.detached.borrow_mut().remove(&id);
        self.short_lived_reconnects.borrow_mut().remove(&id);
        self.auto_reconnect_eligible.borrow_mut().remove(&id);
        self.session_themes.borrow_mut().remove(&id);
        self.session_rules.borrow_mut().remove(&id);
        for c in self.cluster_sessions.borrow_mut().values_mut() {
            c.sessions.retain(|s| *s != id);
        }
        self.cluster_sessions.borrow_mut().retain(|_, c| !c.sessions.is_empty());
        crate::ui::refresh();
    }
}

/// Where a session sits, to put its successor in the same place.
#[derive(Clone, Copy, Debug)]
pub enum Place {
    /// Index of a tab that showed only this session.
    Tab(usize),
    Pane(u64, PaneId),
}

impl TerminalNotebook {
    pub fn place_of(&self, id: Uuid) -> Option<Place> {
        let tab = self.tab_of(id)?;
        if let TabKind::Panes(n) = &tab.kind
            && n.borrow().is_split()
        {
            return n.borrow().pane_of(id).map(|p| Place::Pane(tab.key, p));
        }
        self.tabs.borrow().iter().position(|t| t.key == tab.key).map(Place::Tab)
    }
    pub fn restore_place(&self, id: Uuid, place: Place) {
        match place {
            Place::Tab(at) => {
                let mut tabs = self.tabs.borrow_mut();
                if let Some(now) = tabs.iter().position(|t| t.sessions() == [id]) {
                    let t = tabs.remove(now);
                    let at = at.min(tabs.len());
                    tabs.insert(at, t);
                }
            }
            Place::Pane(key, pane) => {
                if let Some(tab) = self.tab(key)
                    && let TabKind::Panes(n) = &tab.kind
                    && n.borrow().leaves().iter().any(|l| l.0 == pane)
                {
                    self.move_session_to_pane(id, &tab, pane);
                }
            }
        }
        crate::ui::refresh();
    }
    pub fn session_count(&self) -> usize {
        self.sessions.borrow().len()
    }
    pub fn get_all_sessions(&self) -> Vec<TerminalSession> {
        self.all_sessions()
    }
}
