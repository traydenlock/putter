//! The command palette: connections, commands, tags, groups, tabs, snippets.
use std::collections::HashMap;

use rustconn_core::config::keybindings::default_keybindings;
use rustconn_core::models::{Connection, ConnectionGroup};
use rustconn_core::search::command_palette::{
    CommandPaletteAction, PaletteItem, PaletteMode, builtin_commands, parse_palette_input,
};
use rustconn_core::search::{SearchEngine, SearchQuery};
use uuid::Uuid;

use super::{read, win};
use crate::i18n::i18n;
use crate::ui::form::{Dialog, Form, Row};
use crate::ui::run_action;

struct OpenTabInfo {
    session_id: Uuid,
    title: String,
    protocol: String,
    group: Option<String>,
}
struct SnippetSummary {
    id: Uuid,
    name: String,
    preview: String,
}
struct Palette {
    text: String,
    last: Option<String>,
    at: usize,
    step: i32,
    items: Vec<PaletteItem>,
    connections: Vec<Connection>,
    groups: Vec<ConnectionGroup>,
    tabs: Vec<OpenTabInfo>,
    snippets: Vec<SnippetSummary>,
    shortcuts: HashMap<String, String>,
    engine: SearchEngine,
}
impl Palette {
    fn run(&mut self, f: &mut Form, i: usize) {
        let Some(item) = self.items.get(i) else { return };
        if let CommandPaletteAction::GtkAction(n) = &item.action
            && let Some(t) = n.strip_prefix("win.search:")
        {
            self.text = t.to_string();
            crate::ui::refresh();
            return;
        }
        f.close = true;
        let Some(w) = win() else { return };
        match item.action.clone() {
            CommandPaletteAction::Connect(id) => w.activate_connection(id, false),
            CommandPaletteAction::SwitchTab(id) => w.terminal_notebook.switch_to_tab(id),
            CommandPaletteAction::RunSnippet(id) => match w.terminal_notebook.get_active_session_id() {
                Some(s) => super::snippets::run(id, s, true),
                None => super::snippets::no_terminal(),
            },
            a => {
                if let Some(n) = a.keybinding_action() {
                    run_action(n);
                }
            }
        }
    }
}
impl Dialog for Palette {
    fn size(&self) -> (f32, f32) {
        (600., 460.)
    }
    fn key(&mut self, k: &gpui_kit::Keystroke) -> bool {
        self.step = match k.key.as_str() {
            "down" => 1,
            "up" => -1,
            _ => return false,
        };
        crate::ui::refresh();
        true
    }
    fn draw(&mut self, f: &mut Form) {
        f.bare = true;
        f.fill = true;
        let enter =
            f.search_enter("Search connections, > commands, @ tags, # groups, % tabs, ! snippets", &mut self.text);
        let mut reveal = false;
        if self.last.as_ref() != Some(&self.text) {
            self.last = Some(self.text.clone());
            self.at = 0;
            reveal = true;
            self.items = compute_items(
                &self.text,
                &self.connections,
                &self.groups,
                &self.tabs,
                &self.snippets,
                &self.shortcuts,
                &self.engine,
            );
        }
        if self.step != 0 {
            let last = self.items.len().saturating_sub(1);
            self.at = self.at.saturating_add_signed(self.step as isize).min(last);
            self.step = 0;
            reveal = true;
        }
        if self.items.is_empty() {
            f.text(i18n("No results"));
        }
        let rows: Vec<Row> = self
            .items
            .iter()
            .map(|i| {
                Row::new(i.icon.clone().unwrap_or_default(), i.label.clone(), i.description.clone().unwrap_or_default())
            })
            .collect();
        let hit = f.list("results", 0., Some(self.at), &rows, reveal);
        if let Some(i) = hit.clicked.or(hit.opened).or(enter.then_some(self.at)) {
            self.run(f, i);
        }
    }
}
fn compute_items(
 input: &str,
 connections: &[Connection],
 groups: &[ConnectionGroup],
 open_tabs: &[OpenTabInfo],
 snippets: &[SnippetSummary],
 shortcuts: &HashMap<String, String>,
 engine: &SearchEngine,
) -> Vec<PaletteItem> {
 let (mode, query) = parse_palette_input(input);
 match mode {
  PaletteMode::Commands => filter_commands(query, shortcuts, engine),
  PaletteMode::Tags => filter_by_tag(query, connections),
  PaletteMode::Groups => filter_by_group(query, connections, groups),
  PaletteMode::OpenTabs => filter_open_tabs(query, open_tabs, engine),
  PaletteMode::Snippets => filter_snippets(query, snippets, engine),
  PaletteMode::Connections => {
   search_connections(query, connections, groups, engine)
  }
 }
}
fn filter_snippets(
 query: &str,
 snippets: &[SnippetSummary],
 engine: &SearchEngine,
) -> Vec<PaletteItem> {
 let to_item = |s: &SnippetSummary| {
  let mut item = PaletteItem::new(s.name.clone(), CommandPaletteAction::RunSnippet(s.id))
   .with_icon("utilities-terminal-symbolic");
  if !s.preview.is_empty() {
   item = item.with_description(s.preview.clone());
  }
  item
 };
 if query.is_empty() {
  return snippets.iter().map(to_item).collect();
 }
 let mut scored: Vec<_> = snippets
  .iter()
  .filter_map(|s| {
   let score = engine.fuzzy_score(query, &s.name);
   (score > 0.0).then_some((s, score))
  })
  .collect();
 scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
 scored.into_iter().map(|(s, _)| to_item(s)).collect()
}
fn filter_commands(
 query: &str,
 shortcuts: &HashMap<String, String>,
 engine: &SearchEngine,
) -> Vec<PaletteItem> {
 let mut cmds: Vec<(String, PaletteItem)> = builtin_commands()
  .into_iter()
  .map(|mut item| {
   let english = std::mem::take(&mut item.label);
   item.label = i18n(&english);
   item.description = item
    .action
    .keybinding_action()
    .and_then(|action| shortcuts.get(action))
    .cloned();
   (english, item)
  })
  .collect();
 if query.is_empty() {
  cmds.sort_by_key(|(_, item)| std::cmp::Reverse(item.priority));
 } else {
  let score = |english: &str, item: &PaletteItem| {
   engine
    .fuzzy_score(query, &item.label)
    .max(engine.fuzzy_score(query, english))
  };
  cmds.retain(|(english, item)| score(english, item) > 0.0);
  cmds.sort_by(|(ea, a), (eb, b)| {
   score(eb, b)
    .partial_cmp(&score(ea, a))
    .unwrap_or(std::cmp::Ordering::Equal)
  });
 }
 cmds.into_iter().map(|(_, item)| item).collect()
}
fn filter_open_tabs(
 query: &str,
 open_tabs: &[OpenTabInfo],
 engine: &SearchEngine,
) -> Vec<PaletteItem> {
 let tab_to_item = |tab: &OpenTabInfo| {
  let icon = crate::ui::style::protocol_icon(&tab.protocol);
  let desc = if let Some(ref group) = tab.group {
   format!("[{}] {}", group, tab.protocol.to_uppercase())
  } else {
   tab.protocol.to_uppercase()
  };
  PaletteItem::new(
   tab.title.clone(),
   CommandPaletteAction::SwitchTab(tab.session_id),
  )
  .with_description(desc)
  .with_icon(icon)
 };
 if query.is_empty() {
  return open_tabs.iter().map(tab_to_item).collect();
 }
 let mut scored: Vec<_> = open_tabs
  .iter()
  .filter_map(|tab| {
   let score = engine.fuzzy_score(query, &tab.title);
   if score > 0.0 {
    Some((tab, score))
   } else {
    None
   }
  })
  .collect();
 scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
 scored
  .into_iter()
  .map(|(tab, _)| tab_to_item(tab))
  .collect()
}
fn filter_by_tag(query: &str, connections: &[Connection]) -> Vec<PaletteItem> {
 if query.is_empty() {
  let mut tags: Vec<String> = connections
   .iter()
   .flat_map(|c| c.tags.iter().cloned())
   .collect();
  tags.sort();
  tags.dedup();
  return tags
   .into_iter()
   .map(|tag| {
    PaletteItem::new(
     format!("@{tag}"),
     CommandPaletteAction::GtkAction(format!("win.search:@{tag}")),
    )
    .with_icon("bookmark-new-symbolic")
   })
   .collect();
 }
 let query_lower = query.to_lowercase();
 connections
  .iter()
  .filter(|c| {
   c.tags
    .iter()
    .any(|t| t.to_lowercase().contains(&query_lower))
  })
  .map(connection_to_item)
  .collect()
}
fn filter_by_group(
 query: &str,
 connections: &[Connection],
 groups: &[ConnectionGroup],
) -> Vec<PaletteItem> {
 if query.is_empty() {
  return groups
   .iter()
   .map(|g| {
    PaletteItem::new(
     format!("#{}", g.name),
     CommandPaletteAction::GtkAction(format!("win.search:#{}", g.name)),
    )
    .with_icon("folder-symbolic")
   })
   .collect();
 }
 let query_lower = query.to_lowercase();
 let matching_group_ids: Vec<_> = groups
  .iter()
  .filter(|g| g.name.to_lowercase().contains(&query_lower))
  .map(|g| g.id)
  .collect();
 connections
  .iter()
  .filter(|c| {
   c.group_id
    .is_some_and(|gid| matching_group_ids.contains(&gid))
  })
  .map(connection_to_item)
  .collect()
}
fn search_connections(
 query: &str,
 connections: &[Connection],
 groups: &[ConnectionGroup],
 engine: &SearchEngine,
) -> Vec<PaletteItem> {
 if query.is_empty() {
  let mut recent: Vec<_> = connections.to_vec();
  recent.sort_by_key(|b| std::cmp::Reverse(b.last_connected));
  recent.truncate(20);
  return recent.iter().map(connection_to_item).collect();
 }
 let search_query = SearchQuery::with_text(query);
 let conn_refs: Vec<&Connection> = connections.iter().collect();
 let results = engine.search(&search_query, &conn_refs, groups);
 results
  .iter()
  .filter_map(|r| {
   connections
    .iter()
    .find(|c| c.id == r.connection_id)
    .map(connection_to_item)
  })
  .take(20)
  .collect()
}
fn connection_to_item(conn: &Connection) -> PaletteItem {
 let desc = if let Some(ref user) = conn.username {
  format!("{}@{}:{}", user, conn.host, conn.port)
 } else {
  format!("{}:{}", conn.host, conn.port)
 };
 let icon = crate::ui::style::protocol_icon(&conn.protocol.to_string());
 PaletteItem::new(conn.name.clone(), CommandPaletteAction::Connect(conn.id))
  .with_description(desc)
  .with_icon(icon)
}

/// Opens the palette with a prefix that picks what it searches.
pub fn open(prefix: &str) {
    let Some(w) = win() else { return };
    let tabs = w
        .terminal_notebook
        .get_all_sessions()
        .into_iter()
        .map(|s| OpenTabInfo { session_id: s.id, title: s.name, protocol: s.protocol, group: s.tab_group })
        .collect();
    let p = read(|s| Palette {
        text: prefix.to_string(),
        last: None,
        at: 0,
        step: 0,
        items: vec![],
        connections: s.list_connections_owned(),
        groups: s.list_groups_owned(),
        tabs,
        snippets: s
            .list_snippets()
            .into_iter()
            .map(|s| SnippetSummary {
                id: s.id,
                name: s.name.clone(),
                preview: s.command.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().to_string(),
            })
            .collect(),
        shortcuts: default_keybindings()
            .iter()
            .filter_map(|d| Some((d.action.clone(), crate::accel::label_for(&d.action)?)))
            .collect(),
        engine: SearchEngine::new(),
    });
    if let Some(p) = p {
        crate::ui::open(p);
    }
}
