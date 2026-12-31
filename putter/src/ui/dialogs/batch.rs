//! Changes some fields of many connections at once.
use rustconn_core::models::{Connection, ProtocolConfig};
use uuid::Uuid;

use super::{read, reload, write};
use crate::alert;
use crate::gtk4::Widget;
use crate::i18n::{i18n, i18n_f, ni18n_f};
use crate::toast::{self, ToastType};
use crate::ui::form::{Dialog, Form};

#[derive(Debug, Default, PartialEq)]
struct Targets {
    ids: Vec<Uuid>,
    managed: usize,
}
/// The connections that the selection stands for. `expand`: also those in the
/// selected groups, in all of their levels or only the first.
fn resolve_targets(
    selected: &[Uuid],
    connections: &[(Uuid, Option<Uuid>)],
    groups: &[(Uuid, Option<Uuid>)],
    expand: Option<bool>,
) -> Vec<Uuid> {
    let mut scope: Vec<Uuid> = match expand {
        None => vec![],
        Some(_) => groups.iter().map(|g| g.0).filter(|id| selected.contains(id)).collect(),
    };
    if expand == Some(true) {
        let mut i = 0;
        while i < scope.len() {
            let below = groups.iter().filter(|g| g.1 == Some(scope[i]) && !scope.contains(&g.0)).map(|g| g.0);
            let below: Vec<Uuid> = below.collect();
            scope.extend(below);
            i += 1;
        }
    }
    let direct = connections.iter().filter(|c| selected.contains(&c.0));
    let inside = connections
        .iter()
        .filter(|c| !selected.contains(&c.0) && c.1.is_some_and(|g| scope.contains(&g)));
    direct.chain(inside).map(|c| c.0).collect()
}
fn resolve(selected: &[Uuid], expand: Option<bool>) -> Targets {
    read(|s| {
        let connections: Vec<_> = s.list_connections().iter().map(|c| (c.id, c.group_id)).collect();
        let groups: Vec<_> = s.list_groups().iter().map(|g| (g.id, g.parent_id)).collect();
        let synced = |id: &Uuid| {
            s.get_connection(*id).and_then(|c| c.group_id).is_some_and(|g| s.is_in_sync_import_subtree(g))
        };
        let (managed, ids): (Vec<_>, Vec<_>) =
            resolve_targets(selected, &connections, &groups, expand).into_iter().partition(synced);
        Targets { ids, managed: managed.len() }
    })
    .unwrap_or_default()
}
fn count(one: &str, many: &str, n: usize) -> String {
    ni18n_f(one, many, n as u32, &[&n.to_string()])
}

/// A value and whether it is applied.
#[derive(Clone, Default)]
struct Field<T>(bool, T);
impl<T: Clone> Field<T> {
    fn get(&self) -> Option<T> {
        self.0.then(|| self.1.clone())
    }
}
#[derive(Clone)]
struct Batch {
    selected: Vec<Uuid>,
    has_group: bool,
    include: bool,
    depth: usize,
    groups: Vec<(Option<Uuid>, String)>,
    group: Field<Option<Uuid>>,
    tags: Field<String>,
    icon: Field<String>,
    username: Field<String>,
    port: Field<u16>,
    x11: Field<bool>,
    agent: Field<bool>,
    compression: Field<bool>,
}
impl Batch {
    fn plain(&self) -> bool {
        self.group.0 || self.tags.0 || self.icon.0 || self.username.0 || self.port.0
    }
    fn ssh(&self) -> bool {
        self.x11.0 || self.agent.0 || self.compression.0
    }
    /// The connection with the changes; `None` when nothing of them fits it.
    fn change(&self, c: &Connection, skipped: &mut usize) -> Option<Connection> {
        let mut c = c.clone();
        if let Some(t) = self.tags.get() {
            c.tags = t.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
        }
        if let Some(i) = self.icon.get() {
            c.icon = super::parts::some_text(&i);
        }
        if let Some(u) = self.username.get() {
            c.username = super::parts::some_text(&u);
        }
        c.port = self.port.get().unwrap_or(c.port);
        if self.ssh() {
            if let ProtocolConfig::Ssh(cfg) | ProtocolConfig::Sftp(cfg) = &mut c.protocol_config {
                cfg.x11_forwarding = self.x11.get().unwrap_or(cfg.x11_forwarding);
                cfg.agent_forwarding = self.agent.get().unwrap_or(cfg.agent_forwarding);
                cfg.compression = self.compression.get().unwrap_or(cfg.compression);
            } else {
                *skipped += 1;
                if !self.plain() {
                    return None;
                }
            }
        }
        Some(c)
    }
    fn apply(&self, ids: &[Uuid]) {
        let (mut before, mut updated, mut skipped) = (vec![], 0, 0);
        write(|s| {
            let route = s.remembered_route_snapshot();
            s.with_persist_batch(|s| {
                for id in ids {
                    let Some(old) = s.get_connection(*id).cloned() else { continue };
                    let Some(new) = self.change(&old, &mut skipped) else { continue };
                    if s.update_connection(*id, new).is_err() {
                        continue;
                    }
                    let moved = match self.group.get() {
                        Some(g) if g != old.group_id => s.move_connection_to_group(*id, g),
                        _ => Ok(()),
                    };
                    if let Err(e) = &moved {
                        tracing::warn!("batch edit: could not move a connection: {e}");
                    }
                    updated += usize::from(moved.is_ok());
                    before.push(old);
                }
            });
            s.absorb_local_route_change(&route);
        });
        let text = if skipped > 0 {
            i18n_f("Updated {}, skipped {} non-SSH", &[&updated.to_string(), &skipped.to_string()])
        } else {
            count("Updated {} connection", "Updated {} connections", updated)
        };
        toast::show(&text, ToastType::Info, Some((i18n("Undo"), std::rc::Rc::new(move || undo(&before)))));
        reload();
    }
}
fn undo(before: &[Connection]) {
    write(|s| {
        let route = s.remembered_route_snapshot();
        s.with_persist_batch(|s| {
            for old in before {
                let now = s.get_connection(old.id).map(|c| c.group_id);
                let mut c = old.clone();
                // The move is undone on its own, so both groups are updated.
                c.group_id = now.unwrap_or(c.group_id);
                let _ = s.update_connection(old.id, c);
                if now.is_some_and(|g| g != old.group_id) {
                    let _ = s.move_connection_to_group(old.id, old.group_id);
                }
            }
        });
        s.absorb_local_route_change(&route);
    });
    reload();
}
impl Dialog for Batch {
    fn size(&self) -> (f32, f32) {
        (520., 640.)
    }
    fn guarded(&self) -> bool {
        true
    }
    fn draw(&mut self, f: &mut Form) {
        let t = resolve(&self.selected, self.include.then_some(self.depth == 1));
        let n = t.ids.len();
        f.title(count("Edit {} Connection", "Edit {} Connections", n));
        f.cancel_button();
        let go = f.header_end("Apply", n > 0 && (self.plain() || self.ssh()));
        if self.has_group {
            f.group("Selected groups", "", |f| {
                f.switch(
                    "Include connections in selected groups",
                    "Off: selected groups are ignored",
                    &mut self.include,
                );
                f.enabled(self.include, |f| {
                    f.combo("Depth", "", &mut self.depth, &["1 level", "All sub-levels"].map(i18n));
                });
            });
        }
        if self.has_group || t.managed > 0 {
            f.status(&count("Will change {} connection", "Will change {} connections", n), false);
        }
        if t.managed > 0 {
            f.status(
                &count(
                    "{} connection managed by cloud sync is left out",
                    "{} connections managed by cloud sync are left out",
                    t.managed,
                ),
                false,
            );
        }
        f.group("Fields to change", "Only checked fields are applied to the selection", |f| {
            f.check("Apply group change", "", &mut self.group.0);
            f.enabled(self.group.0, |f| f.pick("Group", "", &mut self.group.1, &self.groups));
            f.check("Apply tags change", "", &mut self.tags.0);
            f.enabled(self.tags.0, |f| f.entry("Tags (comma-separated, replaces existing)", &mut self.tags.1));
            f.check("Apply icon change", "", &mut self.icon.0);
            f.enabled(self.icon.0, |f| {
                f.icon_field("Icon (emoji or GTK icon name, empty clears)", "", &mut self.icon.1, "")
            });
            f.check("Apply username change", "", &mut self.username.0);
            f.enabled(self.username.0, |f| f.entry("Username (empty clears)", &mut self.username.1));
            f.check("Apply port change", "", &mut self.port.0);
            f.enabled(self.port.0, |f| f.number("Port", "", &mut self.port.1, (1, 65535), 1));
        });
        f.group("SSH options", "Applied to SSH and SFTP connections only", |f| {
            for (apply, title, field) in [
                ("Apply X11 forwarding change", "X11 Forwarding", &mut self.x11),
                ("Apply agent forwarding change", "Agent Forwarding", &mut self.agent),
                ("Apply compression change", "Compression", &mut self.compression),
            ] {
                f.check(apply, "", &mut field.0);
                f.enabled(field.0, |f| f.switch(title, "", &mut field.1));
            }
        });
        if go {
            if let Some(Err(e)) = self.icon.get().map(|i| rustconn_core::dialog_utils::validate_icon(i.trim())) {
                return alert::show_validation_error(&Widget, &i18n(&e.to_string()));
            }
            self.apply(&t.ids);
            f.close = true;
        }
    }
}
pub fn open(selected: Vec<Uuid>) {
    let has_group = read(|s| selected.iter().any(|id| s.get_group(*id).is_some())).unwrap_or(false);
    if resolve(&selected, has_group.then_some(true)).ids.len() < 2 {
        alert::show_alert(
            &Widget,
            &i18n("Batch Edit"),
            &i18n("Select two or more connections to edit them together."),
        );
        return;
    }
    let mut groups: Vec<(Option<Uuid>, String)> = read(|s| {
        s.list_groups()
            .into_iter()
            .filter(|g| !s.is_in_sync_import_subtree(g.id))
            .map(|g| (Some(g.id), s.get_group_path(g.id).unwrap_or_else(|| g.name.clone())))
            .collect()
    })
    .unwrap_or_default();
    groups.sort_by_key(|g| g.1.to_lowercase());
    groups.insert(0, (None, i18n("(No Group)")));
    crate::ui::open(Batch {
        selected,
        has_group,
        include: false,
        depth: 0,
        groups,
        group: Field::default(),
        tags: Field::default(),
        icon: Field::default(),
        username: Field::default(),
        port: Field(false, 22),
        x11: Field::default(),
        agent: Field::default(),
        compression: Field::default(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn groups_are_expanded_only_as_deep_as_asked() {
        let id = Uuid::from_u128;
        let groups = [(id(1), None), (id(2), Some(id(1)))];
        let connections = [(id(10), Some(id(1))), (id(11), Some(id(2))), (id(12), None)];
        let of = |sel: &[Uuid], e| resolve_targets(sel, &connections, &groups, e);
        assert_eq!(of(&[id(1), id(12)], None), [id(12)]);
        assert_eq!(of(&[id(1), id(12)], Some(false)), [id(12), id(10)]);
        assert_eq!(of(&[id(1)], Some(true)), [id(10), id(11)]);
    }
}
