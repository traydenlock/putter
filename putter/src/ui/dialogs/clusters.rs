//! Clusters: connections that open together.
use rustconn_core::cluster::{AutoMembership, Cluster};
use uuid::Uuid;

use super::parts::some_text;
use super::{confirm, fail, read, win, write};
use crate::i18n::{i18n, i18n_f, ni18n_f};
use crate::toast;
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};
use crate::window::MainWindow;
use crate::window::session_start::report_unexplained_failure;
use crate::window::types::ConnectionStartResult;

struct Manager;
impl Dialog for Manager {
    fn size(&self) -> (f32, f32) {
        (620., 540.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Manage Clusters"));
        if f.header_end_icon("plus", "New Cluster") {
            edit(None, &[]);
        }
        f.text(i18n("Clusters open multiple servers together. To mirror keystrokes across them, split the resulting tabs and use the Broadcast toggle in the header bar."));
        let all = read(|s| {
            let live = s.list_connections();
            s.get_all_clusters()
                .into_iter()
                .map(|c| (c.clone(), c.resolve_members(live.iter().copied()).len()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
        if all.is_empty() {
            f.text(i18n("No clusters defined. Click 'New Cluster' to create one."));
        }
        f.group("", "", |f| {
            for (c, n) in all {
                let sub = ni18n_f("{} connection", "{} connections", n as u32, &[&n.to_string()]);
                let hit = f.item(
                    c.id,
                    "network",
                    &c.name,
                    &sub,
                    &[],
                    &[
                        ("play", "Connect to cluster"),
                        ("app-window", "Connect to cluster in a new window"),
                        ("square", "Disconnect all cluster sessions"),
                        ("pencil", "Edit Cluster"),
                        ("trash", "Delete cluster"),
                    ],
                    false,
                );
                match hit.button {
                    Some(b @ (0 | 1)) => {
                        f.close = true;
                        connect(c.id, b == 1);
                    }
                    Some(2) => {
                        if let Some(w) = win() {
                            w.terminal_notebook.close_cluster(c.id);
                        }
                    }
                    Some(3) => edit(Some(c), &[]),
                    Some(_) => {
                        let body = i18n_f("Are you sure you want to delete the cluster '{}'?\nThis will not delete the connections in the cluster.", &[&c.name]);
                        confirm("Delete Cluster?", &body, "Delete", move || {
                            if let Some(Err(e)) = write(|s| s.delete_cluster(c.id)) {
                                fail("Error Deleting Cluster", &i18n_f("Failed to delete cluster: {}", &[&e]));
                            }
                            crate::ui::refresh();
                        });
                    }
                    None => {}
                }
            }
        });
    }
}
pub fn manage() {
    crate::ui::open(Manager);
}

// ---- opening one ------------------------------------------------------------------

/// Opens every member; asks first when there are many.
pub fn connect(id: Uuid, in_window: bool) {
    let found = read(|s| {
        s.get_cluster(id).map(|c| (c.resolve_members(s.list_connections()), c.name.clone(), c.auto_membership.is_some()))
    });
    let Some((ids, name, pattern)) = found.flatten() else { return };
    if ids.is_empty() {
        toast::show_error_toast_on_active_window(&i18n("Cluster has no connections"));
        return;
    }
    if ids.len() <= 10 {
        return check_jumps(id, name, in_window, ids);
    }
    let n = ids.len();
    let mut body = ni18n_f(
        "“{}” opens {} connection at once.",
        "“{}” opens {} connections at once.",
        n as u32,
        &[&name, &n.to_string()],
    );
    if pattern {
        body.push_str("\n\n");
        body.push_str(&i18n("Most of them may come from its auto-membership pattern. If that is more than you expected, cancel and narrow the pattern."));
    }
    let answers =
        vec![("cancel", i18n("Cancel"), Look::Default), ("connect", i18n("Connect All"), Look::Suggested)];
    crate::ui::alert(&i18n("Open All Connections?"), &body, answers, move |r| {
        if r == "connect" {
            check_jumps(id, name.clone(), in_window, ids.clone());
        }
    });
}
fn check_jumps(id: Uuid, name: String, in_window: bool, ids: Vec<Uuid>) {
    let broken: Vec<(Uuid, String)> = read(|s| {
        s.skipped_bastions(&ids)
            .into_iter()
            .filter_map(|(id, _)| s.get_connection(id).map(|c| (id, c.name.clone())))
            .collect()
    })
    .unwrap_or_default();
    if broken.is_empty() {
        return dispatch(id, &name, in_window, ids);
    }
    let names: Vec<_> = broken.iter().map(|(_, n)| format!("“{n}”")).collect();
    let body = format!(
        "{}\n\n{}",
        ni18n_f(
            "{} cluster member has a jump host that no longer exists or points to itself: {}.",
            "{} cluster members have a jump host that no longer exists or points to itself: {}.",
            broken.len() as u32,
            &[&broken.len().to_string(), &names.join(", ")],
        ),
        i18n("Connecting now skips those jump hosts, so these members may reach their servers directly. Open a member on its own to see the details."),
    );
    let answers =
        vec![("cancel", i18n("Cancel"), Look::Default), ("connect", i18n("Connect Anyway"), Look::Destructive)];
    crate::ui::alert(&i18n("Jump Host Unavailable"), &body, answers, move |r| {
        if r == "connect" {
            read(|s| broken.iter().for_each(|(id, _)| s.confirm_bastion_skip(*id)));
            dispatch(id, &name, in_window, ids.clone());
        }
    });
}
fn dispatch(cluster: Uuid, name: &str, in_window: bool, ids: Vec<Uuid>) {
    let Some(w) = win() else { return };
    for id in &ids {
        w.terminal_notebook.mark_cluster_pending(cluster, name, *id, in_window);
    }
    // Passwords come first, so a vault asks once and not for every member.
    let all: Vec<Uuid> =
        read(|s| ids.iter().flat_map(|id| std::iter::once(*id).chain(s.jump_password_ids(*id))).collect())
            .unwrap_or_default();
    let state = w.state.clone();
    crate::state::warm_connection_passwords(&state, &all, move || {
        let nb = &w.terminal_notebook;
        for id in &ids {
            let before = nb.failure_tab_of(*id);
            let r =
                MainWindow::start_connection_bastion_prechecked(&w.state, nb, &w.sidebar, &w.monitoring, *id);
            if matches!(r, ConnectionStartResult::Failed) {
                nb.forget_cluster_pending(*id);
                w.sidebar.update_connection_status(&id.to_string(), "failed");
                report_unexplained_failure(&w.state, nb, *id, before.as_ref());
            }
        }
    });
}

// ---- editor -----------------------------------------------------------------------

struct Editor {
    old: Option<Cluster>,
    name: String,
    pattern: String,
    query: String,
    /// Id, name, host, icon, chosen.
    rows: Vec<(Uuid, String, String, bool)>,
}
impl Dialog for Editor {
    fn size(&self) -> (f32, f32) {
        (560., 680.)
    }
    fn guarded(&self) -> bool {
        true
    }
    fn draw(&mut self, f: &mut Form) {
        let edit = self.old.is_some();
        f.title(i18n(if edit { "Edit Cluster" } else { "New Cluster" }));
        let rule = AutoMembership::parse(&self.pattern);
        f.group("Cluster Details", "", |f| {
            f.entry_hint("Name", "", &mut self.name, &i18n("Enter cluster name"));
            f.entry_hint(
                "Auto-membership pattern",
                "Regular expression matched anywhere in a connection’s name or host; case-sensitive, prefix (?i) to ignore case",
                &mut self.pattern,
                &i18n("e.g. ^prod-web\\d+"),
            );
        });
        match &rule {
            Ok(None) => {}
            Ok(Some(r)) => {
                let n = self.rows.iter().filter(|c| r.matches(&c.1, &c.2)).count();
                f.status(
                    &ni18n_f(
                        "{} connection matches this pattern",
                        "{} connections match this pattern",
                        n as u32,
                        &[&n.to_string()],
                    ),
                    false,
                );
            }
            Err(_) => f.status(&i18n("Invalid regex pattern"), true),
        }
        f.heading("Connections");
        f.text(i18n("Select connections to include in this cluster"));
        f.search("Filter connections…", &mut self.query);
        let q = self.query.to_lowercase();
        let hit = |r: &(Uuid, String, String, bool)| {
            q.is_empty() || r.1.to_lowercase().contains(&q) || r.2.to_lowercase().contains(&q)
        };
        f.group("", "", |f| {
            for r in self.rows.iter_mut().filter(|r| hit(r)) {
                let label = format!("{} ({})", r.1, r.2);
                f.scope(r.0, |f| f.check(&label, "", &mut r.3));
            }
        });
        if let Some(i) = f.buttons(&[("Select All", Look::Default, true), ("Deselect All", Look::Default, true)]) {
            for r in self.rows.iter_mut().filter(|r| hit(r)) {
                r.3 = i == 0;
            }
            f.changed = true;
            crate::ui::refresh();
        }
        if f.header_end(if edit { "Save" } else { "Create" }, !self.name.trim().is_empty()) {
            let warn = |t: &str| toast::show_error_toast_on_active_window(&i18n(t));
            if rule.is_err() {
                return warn("Invalid regex pattern");
            }
            let chosen: Vec<Uuid> = self.rows.iter().filter(|r| r.3).map(|r| r.0).collect();
            let auto = some_text(&self.pattern);
            if chosen.is_empty() && auto.is_none() {
                return warn("Select at least one connection or set an auto-membership pattern");
            }
            let name = self.name.trim().to_string();
            let mut c = self.old.as_ref().map_or_else(|| Cluster::new(name.clone()), |o| Cluster::with_id(o.id, name.clone()));
            chosen.into_iter().for_each(|id| c.add_connection(id));
            c.auto_membership = auto;
            let r = write(|s| if edit { s.update_cluster(c) } else { s.create_cluster(c).map(|_| ()) });
            match r {
                Some(Err(e)) => fail(
                    if edit { "Error Updating Cluster" } else { "Error Creating Cluster" },
                    &i18n_f("Failed to save cluster: {}", &[&e]),
                ),
                _ => f.close = true,
            }
        }
    }
}
fn edit(old: Option<Cluster>, chosen: &[Uuid]) {
    let rows = read(|s| {
        s.list_connections()
            .into_iter()
            .map(|c| {
                let on = chosen.contains(&c.id) || old.as_ref().is_some_and(|o| o.contains_connection(c.id));
                (c.id, c.name.clone(), c.host.clone(), on)
            })
            .collect()
    })
    .unwrap_or_default();
    crate::ui::open(Editor {
        name: old.as_ref().map(|o| o.name.clone()).unwrap_or_default(),
        pattern: old.as_ref().and_then(|o| o.auto_membership.clone()).unwrap_or_default(),
        query: String::new(),
        rows,
        old,
    });
}
/// A new cluster of these connections.
pub fn new_with(chosen: &[Uuid]) {
    edit(None, chosen);
}
