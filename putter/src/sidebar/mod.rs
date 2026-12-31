//! What the sidebar knows: session states, selection, expanded groups, search
//! and filter. `crate::ui::sidebar` draws it.
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use rustconn_core::models::{Connection, ConnectionGroup};
use uuid::Uuid;

use crate::i18n::i18n;
use crate::window::tree_order::{self, GroupNode};
use crate::window::types::{get_protocol_string, protocol_matches_filter};

pub mod trash;

pub const PINNED_GROUP_ID: &str = "__pinned__";
pub const TRASH_GROUP_ID: &str = "__trash__";

#[derive(Debug, Clone, Default)]
struct SessionStatusInfo {
    status: String,
    sessions: HashSet<Uuid>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RowIndicators {
    pub recording: bool,
    pub external_session: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Group,
    Connection,
    Favorites,
    Trash,
    Trashed,
}

/// One visible line of the tree.
#[derive(Debug, Clone)]
pub struct Row {
    pub kind: RowKind,
    pub id: String,
    pub depth: usize,
    pub name: String,
    pub icon: String,
    pub protocol: String,
    pub host: String,
    pub description: String,
    pub status: String,
    pub expanded: bool,
    pub pinned: bool,
    pub in_favorites: bool,
    pub environment: String,
    /// `none`, `master` or `import`.
    pub sync_mode: &'static str,
    pub sync_error: String,
    pub dynamic: bool,
    pub root: bool,
    pub wol: bool,
    pub browser_tunnel: bool,
    pub indicators: RowIndicators,
    pub children: usize,
}

impl Row {
    pub fn is_group(&self) -> bool {
        self.kind != RowKind::Connection && self.kind != RowKind::Trashed
    }
    pub fn uuid(&self) -> Option<Uuid> {
        Uuid::parse_str(&self.id).ok()
    }
    fn base(kind: RowKind, id: String, depth: usize, name: String, icon: String) -> Self {
        Self {
            kind,
            id,
            depth,
            name,
            icon,
            protocol: String::new(),
            host: String::new(),
            description: String::new(),
            status: String::new(),
            expanded: false,
            pinned: false,
            in_favorites: false,
            environment: String::new(),
            sync_mode: "none",
            sync_error: String::new(),
            dynamic: false,
            root: depth == 0,
            wol: false,
            browser_tunnel: false,
            indicators: RowIndicators::default(),
            children: 0,
        }
    }
}

pub struct ConnectionSidebar {
    statuses: RefCell<HashMap<String, SessionStatusInfo>>,
    indicators: RefCell<HashMap<String, RowIndicators>>,
    pub expanded: RefCell<HashSet<Uuid>>,
    pub favorites_open: Cell<bool>,
    pub trash_open: Cell<bool>,
    /// Ids of the selected rows. The last one is the cursor.
    pub selected: RefCell<Vec<String>>,
    pub multi: Cell<bool>,
    pub query: RefCell<String>,
    pub filters: RefCell<HashSet<&'static str>>,
    pub visible: Cell<bool>,
    pub search_open: Cell<bool>,
    engine: rustconn_core::search::DebouncedSearchEngine,
    /// State of the default secret backend and its name.
    pub secret_state: RefCell<Option<(rustconn_core::secret::lock_state::BackendLockState, String)>>,
}

impl Default for ConnectionSidebar {
    fn default() -> Self {
        Self {
            statuses: RefCell::default(),
            indicators: RefCell::default(),
            expanded: RefCell::default(),
            favorites_open: Cell::new(true),
            trash_open: Cell::new(false),
            selected: RefCell::default(),
            multi: Cell::new(false),
            query: RefCell::default(),
            filters: RefCell::default(),
            visible: Cell::new(true),
            search_open: Cell::new(false),
            engine: rustconn_core::search::DebouncedSearchEngine::for_search(),
            secret_state: RefCell::default(),
        }
    }
}

impl ConnectionSidebar {
    pub const fn widget(&self) -> crate::gtk4::Widget {
        crate::gtk4::Widget
    }

    // ---- session states -----------------------------------------------------

    pub fn update_connection_status(&self, id: &str, status: &str) {
        self.statuses.borrow_mut().entry(id.to_string()).or_default().status = status.to_string();
        crate::ui::refresh();
    }
    pub fn get_connection_status(&self, id: &str) -> Option<String> {
        self.statuses.borrow().get(id).map(|s| s.status.clone())
    }
    /// A second report for the same session does not count it twice.
    pub fn increment_session_count(&self, id: &str, session: Uuid) {
        let mut all = self.statuses.borrow_mut();
        let info = all.entry(id.to_string()).or_default();
        info.sessions.insert(session);
        info.status = "connected".to_string();
        crate::ui::refresh();
    }
    /// Records that `session` ended. The state stays "connected" while the
    /// connection has another session. Returns the new state.
    pub fn decrement_session_count(&self, id: &str, session: Uuid, failed: bool) -> String {
        crate::ui::refresh();
        let mut all = self.statuses.borrow_mut();
        let Some(info) = all.get_mut(id) else { return String::new() };
        info.sessions.remove(&session);
        if info.sessions.is_empty() {
            info.status = if failed { "failed".to_string() } else { String::new() };
        }
        info.status.clone()
    }
    pub fn set_external_session(&self, id: &str, on: bool) {
        self.indicators.borrow_mut().entry(id.to_string()).or_default().external_session = on;
        crate::ui::refresh();
    }
    pub fn update_connection_recording(&self, id: &str, on: bool) {
        self.indicators.borrow_mut().entry(id.to_string()).or_default().recording = on;
        crate::ui::refresh();
    }

    // ---- selection ----------------------------------------------------------

    pub fn selected_uuids(&self) -> Vec<Uuid> {
        self.selected.borrow().iter().filter_map(|s| Uuid::parse_str(s).ok()).collect()
    }
    pub fn is_selected(&self, id: &str) -> bool {
        self.selected.borrow().iter().any(|s| s == id)
    }
    pub fn select(&self, id: &str) {
        *self.selected.borrow_mut() = vec![id.to_string()];
        crate::ui::refresh();
    }
    pub fn toggle_selected(&self, id: &str) {
        let mut s = self.selected.borrow_mut();
        match s.iter().position(|x| x == id) {
            Some(i) => {
                s.remove(i);
            }
            None => s.push(id.to_string()),
        }
        crate::ui::refresh();
    }
    /// Turns the mode that selects several rows on or off.
    pub fn set_multi(&self, on: bool) {
        self.multi.set(on);
        self.selected.borrow_mut().clear();
        crate::ui::refresh();
    }

    // ---- tree ---------------------------------------------------------------

    pub fn is_open(&self, row: &Row) -> bool {
        match row.kind {
            RowKind::Favorites => self.favorites_open.get(),
            RowKind::Trash => self.trash_open.get(),
            _ => row.uuid().is_some_and(|id| self.expanded.borrow().contains(&id)),
        }
    }
    pub fn set_open(&self, row: &Row, open: bool) {
        match row.kind {
            RowKind::Favorites => self.favorites_open.set(open),
            RowKind::Trash => self.trash_open.set(open),
            _ => {
                if let Some(id) = row.uuid() {
                    let mut e = self.expanded.borrow_mut();
                    if open {
                        e.insert(id);
                    } else {
                        e.remove(&id);
                    }
                }
            }
        }
        crate::ui::refresh();
    }
    /// Opens every group above `group`, and `group` itself.
    pub fn reveal(&self, group: Option<Uuid>, state: &crate::state::AppState) {
        let mut next = group;
        for _ in 0..64 {
            let Some(id) = next else { break };
            self.expanded.borrow_mut().insert(id);
            next = state.get_group(id).and_then(|g| g.parent_id);
        }
    }
    pub fn invalidate_search_cache(&self) {
        self.engine.invalidate_cache();
    }
    pub fn is_searching(&self) -> bool {
        !self.query.borrow().trim().is_empty()
    }

    fn connection_row(
        &self,
        c: &Connection,
        groups: &HashMap<Uuid, &ConnectionGroup>,
        depth: usize,
        in_favorites: bool,
    ) -> Row {
        let id = c.id.to_string();
        let icon = c.icon.clone().unwrap_or_default();
        let env = rustconn_core::models::effective_environment_with(&c.environment, c.group_id, |g| {
            groups.get(&g).copied()
        });
        Row {
            protocol: get_protocol_string(&c.protocol_config),
            host: c.host.clone(),
            description: c.description.clone().unwrap_or_default(),
            status: self.get_connection_status(&id).unwrap_or_default(),
            pinned: c.is_pinned,
            in_favorites,
            environment: env.as_stored().to_string(),
            wol: c.has_wol_config(),
            browser_tunnel: rustconn_core::ssh_tunnel::supports_browser_tunnel(c),
            indicators: self.indicators.borrow().get(&id).copied().unwrap_or_default(),
            ..Row::base(RowKind::Connection, id, depth, c.name.clone(), icon)
        }
    }

    fn push_group(
        &self,
        node: &GroupNode<&ConnectionGroup, &Connection>,
        state: &crate::state::AppState,
        groups: &HashMap<Uuid, &ConnectionGroup>,
        depth: usize,
        out: &mut Vec<Row>,
    ) {
        use rustconn_core::sync::SyncMode;
        let g = node.group;
        let open = self.expanded.borrow().contains(&g.id);
        let env = rustconn_core::models::effective_environment_with(&g.environment, g.parent_id, |id| {
            groups.get(&id).copied()
        });
        let error = state.sync_manager().state().get(&g.id).and_then(|s| s.last_error.clone());
        out.push(Row {
            expanded: open,
            environment: env.as_stored().to_string(),
            sync_mode: match g.sync_mode {
                SyncMode::None => "none",
                SyncMode::Master => "master",
                SyncMode::Import => "import",
            },
            sync_error: error.filter(|_| depth == 0).unwrap_or_default(),
            dynamic: g.dynamic_folder.is_some(),
            description: g.description.clone().unwrap_or_default(),
            children: node.groups.len() + node.conns.len(),
            ..Row::base(
                RowKind::Group,
                g.id.to_string(),
                depth,
                g.name.clone(),
                g.icon.clone().unwrap_or_default(),
            )
        });
        if open {
            for child in &node.groups {
                self.push_group(child, state, groups, depth + 1, out);
            }
            for c in &node.conns {
                out.push(self.connection_row(c, groups, depth + 1, false));
            }
        }
    }

    /// The visible rows from top to bottom.
    pub fn rows(&self, state: &crate::state::AppState) -> Vec<Row> {
        let (groups, conns) = (state.list_groups(), state.list_connections());
        let by_id: HashMap<Uuid, &ConnectionGroup> = groups.iter().map(|g| (g.id, *g)).collect();
        if self.is_searching() {
            return self
                .matches(&groups, &conns)
                .into_iter()
                .map(|c| self.connection_row(c, &by_id, 0, false))
                .collect();
        }
        let order = tree_order::order_by_index(&groups, &conns);
        let mut out = Vec::new();
        if !order.favorites.is_empty() {
            let open = self.favorites_open.get();
            out.push(Row {
                expanded: open,
                children: order.favorites.len(),
                ..Row::base(RowKind::Favorites, PINNED_GROUP_ID.into(), 0, i18n("Favorites"), "⭐".into())
            });
            if open {
                out.extend(order.favorites.iter().map(|c| self.connection_row(c, &by_id, 1, true)));
            }
        }
        for root in &order.roots {
            self.push_group(root, state, &by_id, 0, &mut out);
        }
        out.extend(order.ungrouped.iter().map(|c| self.connection_row(c, &by_id, 0, false)));
        let trashed = state.trash_entries();
        if trash::row_visible(&trashed) {
            let open = self.trash_open.get();
            out.push(Row {
                expanded: open,
                children: trashed.len(),
                ..Row::base(
                    RowKind::Trash,
                    TRASH_GROUP_ID.into(),
                    0,
                    i18n("Trash"),
                    "user-trash-symbolic".into(),
                )
            });
            if open {
                out.extend(trashed.iter().map(|t| {
                    let icon = match t.kind {
                        trash::TrashKind::Connection => "computer-symbolic",
                        trash::TrashKind::Group => "folder-symbolic",
                    };
                    let id = trash::trash_item_id(t.kind, t.id);
                    Row::base(RowKind::Trashed, id, 1, t.name.clone(), icon.into())
                }));
            }
        }
        out
    }

    fn matches<'a>(&self, groups: &[&ConnectionGroup], conns: &[&'a Connection]) -> Vec<&'a Connection> {
        let query = self.query.borrow().trim().to_string();
        let conns: Vec<&Connection> = conns.to_vec();
        let names: Option<Vec<&str>> = ["protocol:", "proto:", "p:"]
            .iter()
            .find_map(|p| query.strip_prefix(p))
            .map(|n| vec![n])
            .or_else(|| query.strip_prefix("protocols:").map(|n| n.split(',').collect()));
        if let Some(names) = names {
            return conns
                .into_iter()
                .filter(|c| protocol_matches_filter(&get_protocol_string(&c.protocol_config), &names))
                .collect();
        }
        use rustconn_core::search::{SearchEngine, SearchQuery};
        let parsed = SearchEngine::parse_query(&query).unwrap_or_else(|_| SearchQuery::with_text(&query));
        let found = self.engine.search_debounced(&parsed, &conns, groups).unwrap_or_default();
        let by_id: HashMap<Uuid, &Connection> = conns.iter().map(|c| (c.id, *c)).collect();
        found.iter().filter_map(|r| by_id.get(&r.connection_id).copied()).collect()
    }
}

/// The selected row, as the actions on it see it.
pub struct SelectedItem {
    id: String,
    name: String,
    group: bool,
}
impl SelectedItem {
    pub fn id(&self) -> String {
        self.id.clone()
    }
    pub fn name(&self) -> String {
        self.name.clone()
    }
    pub fn is_group(&self) -> bool {
        self.group
    }
}
impl ConnectionSidebar {
    /// The selected connection or group. Rows such as Favorites do not count.
    pub fn get_selected_item(&self) -> Option<SelectedItem> {
        let id = self.selected.borrow().last().cloned()?;
        let uuid = Uuid::parse_str(&id).ok()?;
        let w = crate::window::main_window()?;
        let s = w.state.try_borrow().ok()?;
        if let Some(c) = s.get_connection(uuid) {
            return Some(SelectedItem { id, name: c.name.clone(), group: false });
        }
        let name = s.get_group(uuid)?.name.clone();
        Some(SelectedItem { id, name, group: true })
    }
    pub fn get_selected_ids(&self) -> Vec<Uuid> {
        self.selected_uuids()
    }
    pub fn select_item_by_id(&self, id: Uuid) {
        self.select(&id.to_string());
    }
}
