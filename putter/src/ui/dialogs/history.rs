//! Earlier sessions.
use rustconn_core::models::ConnectionHistoryEntry;

use super::{confirm, read, win, write};
use crate::i18n::{i18n, i18n_f};
use crate::ui::Look;
use crate::ui::form::{Dialog, Form, Row};

struct History {
    all: Vec<ConnectionHistoryEntry>,
    query: String,
    selected: Option<uuid::Uuid>,
    cleared: super::parts::Slot<bool>,
}
impl History {
    fn connect(&self, e: &ConnectionHistoryEntry) {
        let Some(w) = win() else { return };
        if e.is_quick_connect() {
            super::quick_connect::again(&e.protocol, &e.host, e.port, e.username.clone());
        } else {
            w.start(e.connection_id);
        }
    }
}
impl Dialog for History {
    fn size(&self) -> (f32, f32) {
        (600., 620.)
    }
    fn draw(&mut self, f: &mut Form) {
        if self.cleared.take().is_some() {
            self.all.clear();
        }
        f.title(i18n("Connection History"));
        f.fill = true;
        f.search("Search history…", &mut self.query);
        let q = self.query.to_lowercase();
        let has = |t: &str| t.to_lowercase().contains(&q);
        let shown: Vec<ConnectionHistoryEntry> = self
            .all
            .iter()
            .filter(|e| {
                q.is_empty()
                    || has(&e.connection_name)
                    || has(&e.host)
                    || has(&e.protocol)
                    || e.username.as_deref().is_some_and(has)
            })
            .cloned()
            .collect();
        let mut open = None;
        if self.all.is_empty() {
            f.empty("history", "No Connection History", "Connections you open will appear here");
        } else {
            let rows: Vec<Row> = shown
                .iter()
                .map(|e| {
                    let user = e.username.as_deref().unwrap_or("(no user)");
                    let sub = format!("{} • {}:{} • {user}", e.protocol.to_uppercase(), e.host, e.port);
                    let mut r =
                        Row::new(if e.successful { "check" } else { "circle-x" }, e.connection_name.clone(), sub);
                    r.end = e.started_at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string();
                    if error_of(e).is_some() {
                        r.buttons.push(("info", "Show error details"));
                    }
                    r.buttons.push(("trash", "Remove from history"));
                    r
                })
                .collect();
            let at = shown.iter().position(|e| Some(e.id) == self.selected);
            let hit = f.list("history", 0., at, &rows, false);
            if let Some(i) = hit.clicked {
                self.selected = Some(shown[i].id);
            }
            open = hit.opened.map(|i| shown[i].clone());
            if let Some((i, b)) = hit.button {
                let e = &shown[i];
                if let Some(text) = error_of(e).filter(|_| b == 0) {
                    crate::alert::show_alert(
                        &crate::gtk4::Widget,
                        &i18n_f("Could not connect to {}", &[&e.connection_name]),
                        text,
                    );
                } else {
                    self.all.retain(|x| x.id != e.id);
                    write(|s| s.remove_history_entry(e.id));
                }
            }
        }
        if f.footer_button("Clear History", Look::Destructive, !self.all.is_empty()) {
            let cleared = self.cleared.clone();
            let body = i18n("All connection history entries will be permanently removed.");
            confirm("Clear History?", &body, "Clear", move || {
                write(|s| s.clear_history());
                cleared.put(true);
            });
        }
        let picked = self.selected.and_then(|id| shown.iter().find(|e| e.id == id).cloned());
        if f.footer_button("Connect", Look::Suggested, picked.is_some()) {
            open = picked;
        }
        if let Some(e) = open {
            f.close = true;
            self.connect(&e);
        }
    }
}
fn error_of(e: &ConnectionHistoryEntry) -> Option<&str> {
    e.error_message.as_deref().filter(|t| !e.successful && !t.is_empty())
}
pub fn open() {
    let mut all = read(|s| s.history_entries().to_vec()).unwrap_or_default();
    all.sort_by_key(|e| std::cmp::Reverse(e.started_at));
    crate::ui::open(History { all, query: String::new(), selected: None, cleared: Default::default() });
}
