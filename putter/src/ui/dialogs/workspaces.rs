//! Workspaces: sets of sessions that open together.
use rustconn_core::models::{WorkspaceEntry, WorkspaceProfile, WorkspaceSplitLayout};
use rustconn_core::session::SessionType;
use uuid::Uuid;

use super::{ask_text, confirm, fail, read, win, write};
use crate::i18n::{i18n, i18n_f};
use crate::split_view::Node;
use crate::terminal::{LOCAL_SHELL_PROTOCOL, TabKind};
use crate::toast::{self, ToastType};
use crate::ui::Look;
use crate::ui::form::{Dialog, Form, Row};
use crate::window::MainWindow;

struct Manager(Option<Uuid>);
impl Dialog for Manager {
    fn size(&self) -> (f32, f32) {
        (500., 480.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Workspace Profiles"));
        f.fill = true;
        if f.header_end("Save Current", true) {
            save_current();
        }
        f.text(i18n("Open a saved workspace to restore all its connections at once."));
        let all: Vec<(Uuid, String, usize)> = read(|s| {
            s.list_workspace_profiles().iter().map(|w| (w.id, w.name.clone(), w.entry_count())).collect()
        })
        .unwrap_or_default();
        if all.is_empty() {
            f.empty("layout-grid", "No workspace profiles saved", "Save your current sessions to create one");
        }
        let rows: Vec<Row> = all
            .iter()
            .map(|(_, n, c)| Row::new("layout-grid", n.clone(), i18n_f("{} connections", &[&c.to_string()])))
            .collect();
        let at = all.iter().position(|w| Some(w.0) == self.0);
        let hit = f.list("workspaces", 0., at, &rows, false);
        if let Some(i) = hit.clicked.or(hit.opened) {
            self.0 = Some(all[i].0);
        }
        let on = at.is_some();
        let (id, name) = at.map(|i| (all[i].0, all[i].1.clone())).unwrap_or_default();
        if f.footer_button("Delete", Look::Destructive, on) {
            let body = i18n_f("Workspace \"{}\" will be permanently removed.", &[&name]);
            confirm("Delete Workspace?", &body, "Delete", move || {
                if let Some(Err(e)) = write(|s| s.delete_workspace_profile(id)) {
                    fail("Error", &e);
                }
                crate::ui::refresh();
            });
        }
        if f.footer_button("Rename", Look::Default, on) {
            ask_text(
                i18n("Rename Workspace"),
                i18n("Enter a new name:"),
                i18n("Rename"),
                name,
                not_empty,
                move |n| {
                    if let Some(Err(e)) = write(|s| s.rename_workspace_profile(id, n.trim().to_string())) {
                        fail("Error", &e);
                    }
                    crate::ui::refresh();
                },
            );
        }
        if f.footer_button("Open", Look::Suggested, on) || hit.opened.is_some() {
            f.close = true;
            open(id);
        }
    }
}
fn not_empty(t: &str) -> Result<(), String> {
    if t.trim().is_empty() { Err(String::new()) } else { Ok(()) }
}
pub fn manage() {
    crate::ui::open(Manager(None));
}

/// Opens the sessions of a workspace and puts the split ones side by side.
fn open(id: Uuid) {
    let Some(w) = win() else { return };
    let Some(p) = read(|s| s.get_workspace_profile(id).cloned()).flatten() else { return };
    let nb = &w.terminal_notebook;
    let l = &p.split_layout;
    if l.is_split {
        let of = |i: usize| p.entries.get(i).map(|e| e.connection_id);
        let mut guests: Vec<usize> = l.split_guests.clone();
        if guests.is_empty() {
            guests.extend(l.split_guest_entry_index);
        }
        if let Some(owner) = l.split_owner_entry_index.and_then(of) {
            let mut all = vec![owner];
            all.extend(guests.into_iter().filter_map(of));
            nb.expect_layout(all, l.extra_splits + 2, l.split_ratio, crate::ui::last_size());
        }
    }
    for e in &p.entries {
        if e.connection_id.is_nil() && e.protocol == LOCAL_SHELL_PROTOCOL {
            MainWindow::open_local_shell_with_split(
                nb,
                &w.split_view,
                Some(&w.state),
                Some(&e.connection_name),
                e.tab_group.as_deref(),
            );
        } else {
            w.start(e.connection_id);
        }
    }
}

fn save_current() {
    let Some(w) = win() else { return };
    let nb = &w.terminal_notebook;
    let mut ids = nb.ordered_session_ids();
    ids.extend(nb.detached_session_ids());
    let ids: Vec<Uuid> = ids.into_iter().filter(|id| nb.get_session_info(*id).is_some()).collect();
    let entries: Vec<WorkspaceEntry> = ids
        .iter()
        .filter_map(|id| nb.get_session_info(*id))
        .enumerate()
        .map(|(i, s)| {
            let kind = if s.is_embedded { SessionType::Embedded } else { SessionType::External };
            let e = WorkspaceEntry::new(s.connection_id, s.name.clone(), s.protocol.clone(), kind, i);
            match s.tab_group {
                Some(g) => e.with_tab_group(g),
                None => e,
            }
        })
        .collect();
    if entries.is_empty() {
        toast::show(&i18n("No active sessions to save"), ToastType::Info, None);
        return;
    }
    let mut layout = WorkspaceSplitLayout::default();
    if let Some(tab) = nb.selected_tab()
        && let TabKind::Panes(n) = &tab.kind
        && let Node::Split { columns, ratio, .. } = &*n.borrow()
    {
        let shown = n.borrow().leaves();
        let mut at = shown.iter().filter_map(|l| ids.iter().position(|id| Some(*id) == l.1));
        layout.is_split = true;
        layout.horizontal = !columns;
        layout.split_ratio = f64::from(*ratio);
        layout.split_owner_entry_index = at.next();
        layout.split_guests = at.collect();
        layout.split_guest_entry_index = layout.split_guests.first().copied();
        layout.extra_splits = shown.len().saturating_sub(2);
        layout.split_directions = n.borrow().directions();
    }
    ask_text(
        i18n("Save Workspace"),
        i18n("Enter a name for this workspace profile:"),
        i18n("Save"),
        "",
        not_empty,
        move |name| {
            let name = name.trim();
            let mut p = WorkspaceProfile::new(name);
            entries.into_iter().for_each(|e| p.add_entry(e));
            p.set_split_layout(layout);
            match write(|s| s.create_workspace_profile(p)) {
                Some(Err(e)) => fail("Failed to save workspace", &e),
                _ => toast::show_success(&i18n_f("Workspace '{}' saved", &[name])),
            }
            crate::ui::refresh();
        },
    );
}
