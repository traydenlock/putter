//! The dialogs. Small ones that ask one thing are in this file.
pub mod about;
pub mod batch;
pub mod clusters;
pub mod components;
pub mod details;
pub mod diagnostics;
pub mod editor;
pub mod export;
pub mod find;
pub mod group;
pub mod history;
pub mod icon_picker;
pub mod import;
pub mod key_setup;
mod key_setup_text;
pub mod logs;
pub mod netscan;
pub mod palette;
pub mod partial;
pub mod parts;
pub mod password;
pub mod quick_connect;
pub mod recordings;
pub mod remote_edit;
pub mod remote_script;
pub mod scripts;
pub mod sessions;
pub mod settings;
pub mod shortcuts;
pub mod smart_folder;
pub mod snippets;
pub mod statistics;
pub mod templates;
pub mod themes;
pub mod tunnels;
pub mod variables;
pub mod vault_entry;
pub mod wizard;
pub mod wol;
pub mod workspaces;

use std::rc::Rc;

use gpui_kit::*;
use rustconn_core::config::SecretBackendType;
use rustconn_core::models::{Connection, ConnectionGroup};
use uuid::Uuid;

use super::form::{Dialog, Form, Row};
use super::remote::Remote;
use super::{Look, refresh};
use crate::i18n::{i18n, i18n_f};
use crate::state::{AppState, with_state, with_state_mut};
use crate::toast::{self, ToastType};
use crate::window::{MainWindow, main_window, operations};

type Done = Box<dyn FnOnce(String)>;
type Check = Box<dyn Fn(&str) -> Result<(), String>>;

/// Runs `f` with the main window, which exists whenever a dialog does.
pub fn win() -> Option<Rc<MainWindow>> {
    main_window()
}
pub fn read<R>(f: impl FnOnce(&AppState) -> R) -> Option<R> {
    win().map(|w| with_state(&w.state, f))
}
pub fn write<R>(f: impl FnOnce(&mut AppState) -> R) -> Option<R> {
    win().map(|w| with_state_mut(&w.state, f))
}
pub fn reload() {
    if let Some(w) = win() {
        w.reload();
    }
    refresh();
}
pub fn ok(t: &str) {
    toast::show_success(&i18n(t));
}
pub fn fail(heading: &str, text: &str) {
    crate::alert::show_error(&crate::gtk4::Widget, &i18n(heading), text);
}

struct Ask {
    heading: String,
    body: String,
    ok: String,
    value: String,
    check: Check,
    done: Option<Done>,
}
impl Dialog for Ask {
    fn size(&self) -> (f32, f32) {
        (460., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.alert = true;
        f.title(self.heading.clone());
        if !self.body.is_empty() {
            f.text(self.body.clone());
        }
        let mut enter = false;
        let v = &mut self.value;
        f.group("", "", |f| enter = f.entry_enter("", v));
        let error = (self.check)(&self.value).err();
        f.status(error.as_deref().unwrap_or(""), true);
        if f.footer_button("Cancel", Look::Default, true) || f.wants_close() {
            f.close = true;
        }
        let good = error.is_none();
        let label = self.ok.clone();
        if f.footer_button(&label, Look::Suggested, good) || (enter && good) {
            f.close = true;
            if let Some(d) = self.done.take() {
                let v = self.value.clone();
                crate::glib::idle_add_local_once(move || d(v));
            }
        }
    }
}
/// Asks for one line of text. `check` returns what is wrong with it.
pub fn ask_text(
    heading: impl Into<String>,
    body: impl Into<String>,
    ok: impl Into<String>,
    initial: impl Into<String>,
    check: impl Fn(&str) -> Result<(), String> + 'static,
    done: impl FnOnce(String) + 'static,
) {
    super::open(Ask {
        heading: heading.into(),
        body: body.into(),
        ok: ok.into(),
        value: initial.into(),
        check: Box::new(check),
        done: Some(Box::new(done)),
    });
}

/// Asks for confirmation of something that can't be undone.
pub fn confirm(heading: &str, body: &str, yes: &str, done: impl FnOnce() + 'static) {
    let done = std::cell::RefCell::new(Some(done));
    crate::alert::show_confirm(&crate::gtk4::Widget, &i18n(heading), body, &i18n(yes), true, move |ok| {
        if ok && let Some(d) = done.borrow_mut().take() {
            d();
        }
    });
}

struct SearchHelp;
impl Dialog for SearchHelp {
    fn size(&self) -> (f32, f32) {
        (400., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Search Syntax"));
        for line in [
            i18n_f("{}: Search by name", &["name"]),
            i18n_f("@{}: Search by username", &["username"]),
            i18n_f("#{}: Search by tag", &["tag"]),
            i18n_f("{}: Search by IP", &["1.2.3.4"]),
            i18n_f("protocol:{}: Filter by protocol", &["ssh"]),
            i18n_f("group:{}: Search in group", &["name"]),
        ] {
            f.add(div().child(format!("• {line}")));
        }
    }
}
pub fn search_help() {
    super::open(SearchHelp);
}

struct TypeText {
    remote: Remote,
    text: String,
    hidden: bool,
}
impl Dialog for TypeText {
    fn size(&self) -> (f32, f32) {
        (480., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Type Text into Remote Session"));
        f.text(i18n("Text entered here will be sent as keystrokes to the remote session. It will not be placed in the system clipboard."));
        let mut enter = false;
        f.group("", "", |f| {
            if self.hidden {
                enter = f.password_enter("Text", &mut self.text);
            } else {
                f.area("", &mut self.text, 6);
            }
            f.check("Hide text (password mode)", "", &mut self.hidden);
        });
        f.cancel_button();
        if f.header_end("Type Now", true) || enter {
            if self.text.is_empty() {
                toast::show(&i18n("No text to type"), ToastType::Warning, None);
                return;
            }
            f.close = true;
            let n = self.text.chars().count().to_string();
            toast::show(&i18n_f("Typing {} chars…", &[&n]), ToastType::Info, None);
            self.remote.type_text(&std::mem::take(&mut self.text));
        }
    }
}
pub fn type_text(remote: Remote) {
    super::open(TypeText { remote, text: String::new(), hidden: false });
}

pub fn open_password_manager(_: &Rc<MainWindow>, backend: SecretBackendType, url: Option<&str>) {
    if let Err(e) = rustconn_core::secret::open_password_manager(&backend, url) {
        tracing::warn!(%e, "could not open the password manager");
        toast::show(
            &i18n("Could not open the password manager. Check that its application is installed."),
            ToastType::Warning,
            None,
        );
    }
}

// ---- tabs ----------------------------------------------------------------------

struct Split {
    tab: u64,
    owner: String,
    choices: Vec<(Uuid, String, String, bool)>,
}
impl Dialog for Split {
    fn size(&self) -> (f32, f32) {
        (460., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.alert = true;
        f.title(i18n("Split with Other Tabs"));
        f.text(i18n_f(
            "Choose the tabs to show next to “{}”. They are arranged in a grid and keep their connections.",
            &[&self.owner],
        ));
        f.group("", "", |f| {
            for c in &mut self.choices {
                f.scope(c.0, |f| f.check(&c.1, &c.2, &mut c.3));
            }
        });
        if f.footer_button("Cancel", Look::Default, true) || f.wants_close() {
            f.close = true;
        }
        let any = self.choices.iter().any(|c| c.3);
        if f.footer_button("Split", Look::Suggested, any) {
            f.close = true;
            let Some(w) = win() else { return };
            let guests: Vec<Uuid> = self.choices.iter().filter(|c| c.3).map(|c| c.0).collect();
            w.terminal_notebook.split_with(self.tab, &guests, super::last_size());
        }
    }
}
pub fn split_with(tab: u64) {
    let warn = |t: &str| toast::show(&i18n(t), ToastType::Warning, None);
    let Some(w) = win() else { return };
    let nb = &w.terminal_notebook;
    let Some(t) = nb.tab(tab) else { return };
    if t.is_split() {
        return warn("This tab already has a split. Remove it first, or use Select Tab in a pane.");
    }
    let Some(owner) = t.active_session() else { return };
    let choices: Vec<_> = nb
        .tabs
        .borrow()
        .iter()
        .filter(|x| x.key != tab && !x.is_split())
        .filter_map(|x| nb.get_session_info(x.active_session()?))
        .map(|i| (i.id, i.name, i.protocol.to_uppercase(), false))
        .collect();
    if choices.is_empty() {
        return warn("There are no other tabs that can be shown in a split.");
    }
    let owner = nb.get_session_info(owner).map(|i| i.name).unwrap_or_default();
    super::open(Split { tab, owner, choices });
}

pub fn rename_tab(id: Uuid) {
    let Some(w) = win() else { return };
    let Some(info) = w.terminal_notebook.get_session_info(id) else { return };
    let local = info.protocol == crate::terminal::LOCAL_SHELL_PROTOCOL;
    let saved = read(|s| s.get_connection(info.connection_id).map(|c| c.name.clone())).flatten();
    let current = info.name.clone();
    ask_text(
        i18n("Rename Tab"),
        i18n("The label names this tab only. Leave it empty to go back to the tab's own name."),
        i18n("Apply"),
        info.name,
        |_| Ok(()),
        move |t| {
            let typed = t.trim();
            let own = if local { Some(i18n("Local Shell")) } else { saved };
            let custom = !typed.is_empty()
                && own.as_deref().map(str::trim) != Some(typed)
                && (info.custom_label || typed != current.trim());
            let label = if typed.is_empty() { own.unwrap_or(current) } else { typed.to_string() };
            w.terminal_notebook.set_session_label(id, &label, custom);
        },
    );
}

struct TabGroup {
    session: Uuid,
    name: String,
    known: Vec<String>,
}
impl Dialog for TabGroup {
    fn size(&self) -> (f32, f32) {
        (440., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.alert = true;
        f.title(i18n("Set Tab Group"));
        if self.known.is_empty() {
            f.text(i18n("Enter a group name for this tab"));
        } else {
            f.text(i18n("Existing groups:"));
            let all: Vec<_> = self.known.iter().map(|n| (n.as_str(), Look::Default, true)).collect();
            if let Some(i) = f.buttons(&all) {
                self.name.clone_from(&self.known[i]);
            }
            f.text(i18n("or enter a new name:"));
        }
        let mut enter = false;
        f.group("", "", |f| enter = f.entry_enter("New group name…", &mut self.name));
        if f.footer_button("Cancel", Look::Default, true) || f.wants_close() {
            f.close = true;
        }
        let good = !self.name.trim().is_empty();
        if f.footer_button("Apply", Look::Suggested, good) || (enter && good) {
            f.close = true;
            if let Some(w) = win() {
                w.terminal_notebook.set_tab_group(self.session, self.name.trim());
            }
        }
    }
}
pub fn tab_group(session: Uuid) {
    let Some(w) = win() else { return };
    let nb = &w.terminal_notebook;
    super::open(TabGroup { session, name: nb.get_tab_group(session).unwrap_or_default(), known: nb.tab_groups() });
}

struct PickTheme {
    session: Uuid,
    names: Vec<String>,
    first: bool,
}
impl Dialog for PickTheme {
    fn size(&self) -> (f32, f32) {
        (440., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.alert = true;
        f.title(i18n("Terminal Theme"));
        let Some(w) = win() else { return };
        let nb = &w.terminal_notebook;
        let current = nb
            .session_theme(self.session)
            .or_else(|| read(|s| s.settings().terminal.color_theme.clone()));
        let at = self.names.iter().position(|n| Some(n) == current.as_ref());
        let rows: Vec<Row> = self
            .names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let label = if n == rustconn_core::terminal_themes::FOLLOW_SYSTEM_THEME {
                    i18n("Follow System")
                } else {
                    n.clone()
                };
                let mut r = Row::new("", label, "");
                if at == Some(i) {
                    r.end = "✓".into();
                }
                r
            })
            .collect();
        let hit = f.list("themes", 360., at, &rows, std::mem::take(&mut self.first));
        if let Some(i) = hit.clicked.or(hit.opened) {
            nb.set_session_theme(self.session, &self.names[i]);
        }
        if f.footer_button("Close", Look::Default, true) || f.wants_close() {
            f.close = true;
        }
    }
}
pub fn terminal_theme(session: Uuid) {
    let names = rustconn_core::terminal_themes::TerminalTheme::theme_names();
    super::open(PickTheme { session, names, first: true });
}

// ---- connections and groups ----------------------------------------------------------

struct Range {
    source: Connection,
    name: String,
    host: String,
    derived: String,
}
impl Dialog for Range {
    fn size(&self) -> (f32, f32) {
        (480., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        use rustconn_core::connection::host_range;
        let Some(w) = win() else { return };
        f.alert = true;
        f.title(i18n_f("Duplicate ‘{}’ as a Range", &[&self.source.name]));
        f.text(i18n(
            "Creates one copy per number, for example web[01-10]. A leading zero in the first number keeps the numbers padded.",
        ));
        let mut enter = false;
        f.group("", "", |f| {
            enter |= f.entry_enter("Name Pattern", &mut self.name);
            enter |= f.entry_enter("Host Pattern", &mut self.host);
        });
        let derived = host_range::derive_host_pattern(&self.source, &self.name).unwrap_or_default();
        if derived != self.derived {
            if self.host == self.derived {
                self.host.clone_from(&derived);
                f.changed = true;
                super::refresh();
            }
            self.derived = derived;
        }
        let plan = operations::plan_range(&w.state, &self.source, &self.name, &self.host);
        match &plan {
            Err(e) => f.status(&operations::range_error_text(e), true),
            Ok(p) => {
                let t = match (p.created.first(), p.created.last()) {
                    (Some(a), Some(b)) => {
                        let mut t = i18n_f(
                            "Connections to create: {} (‘{}’ to ‘{}’)",
                            &[&p.created.len().to_string(), &a.name, &b.name],
                        );
                        if !p.skipped.is_empty() {
                            t.push('\n');
                            t.push_str(&i18n_f(
                                "Already exist, will be skipped: {}",
                                &[&p.skipped.len().to_string()],
                            ));
                        }
                        t
                    }
                    _ => i18n("All of these names already exist"),
                };
                f.status(&t, false);
            }
        }
        let good = plan.is_ok_and(|p| !p.created.is_empty());
        if f.footer_button("Cancel", Look::Default, true) || f.wants_close() {
            f.close = true;
        }
        if f.footer_button("Create", Look::Suggested, good) || (enter && good) {
            f.close = true;
            operations::create_range_duplicates(
                &crate::gtk4::Widget,
                &w.state,
                &w.sidebar,
                &self.source,
                &self.name,
                &self.host,
            );
            refresh();
        }
    }
}
pub fn duplicate_range(id: Uuid) {
    use rustconn_core::connection::host_range;
    let Some(source) = read(|s| s.get_connection(id).cloned()).flatten() else { return };
    let name = host_range::suggest_name_pattern(&source.name).unwrap_or_default();
    let derived = host_range::derive_host_pattern(&source, &name).unwrap_or_default();
    super::open(Range { source, name, host: derived.clone(), derived });
}

struct Rename {
    id: Uuid,
    group: bool,
    old: String,
    name: String,
}
impl Rename {
    fn apply(&self) -> Result<(), (String, String)> {
        let name = self.name.trim().to_string();
        let error = |e: String| (i18n("Error"), e);
        let invalid = |e: String| (i18n("Validation Error"), e);
        if name.is_empty() {
            return Err(invalid(i18n("Name cannot be empty")));
        }
        if name == self.old {
            return Ok(());
        }
        let Some(w) = win() else { return Ok(()) };
        if self.group {
            let taken = read(|s| {
                let parent = s.get_group(self.id).and_then(|g| g.parent_id);
                s.sibling_group_exists(&name, parent, Some(self.id))
            });
            if taken == Some(true) {
                return Err(invalid(i18n_f("Group with name '{}' already exists", &[&name])));
            }
            write(|s| {
                let Some(mut g) = s.get_group(self.id).cloned() else { return Ok(()) };
                g.name = name;
                let before = s.list_groups_owned();
                s.update_group(self.id, g)?;
                crate::state::migrate_vault_entries_on_group_change(
                    &s.settings().clone(),
                    &before,
                    &s.list_groups_owned(),
                    &s.list_connections_owned(),
                    self.id,
                );
                Ok(())
            })
            .unwrap_or(Ok(()))
            .map_err(error)?;
        } else {
            let Some(mut c) = read(|s| s.get_connection(self.id).cloned()).flatten() else { return Ok(()) };
            c.name.clone_from(&name);
            write(|s| s.update_connection(self.id, c.clone())).unwrap_or(Ok(())).map_err(error)?;
            w.terminal_notebook.rename_connection_sessions(self.id, &name);
            if c.password_source == rustconn_core::models::PasswordSource::Vault {
                let parts = read(|s| (s.settings().clone(), s.list_groups_owned(), s.list_connections_owned()));
                let Some((settings, groups, live)) = parts else { return Ok(()) };
                let old = self.old.clone();
                let protocol = c.protocol_config.protocol_type().as_str().to_lowercase();
                crate::utils::spawn_blocking_with_callback(
                    move || crate::state::rename_vault_credential(&settings, &groups, &c, &old, &protocol, &live),
                    |r: Result<(), String>| {
                        if let Err(e) = r {
                            toast::show_error_toast_on_active_window(&i18n_f("Failed to rename vault entry: {}", &[&e]));
                        }
                    },
                );
            }
        }
        reload();
        Ok(())
    }
}
impl Dialog for Rename {
    fn size(&self) -> (f32, f32) {
        (420., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n(if self.group { "Rename Group" } else { "Rename Connection" }));
        let mut enter = false;
        f.group("", "", |f| enter = f.entry_enter("Name", &mut self.name));
        if f.header_end("Rename", true) || enter {
            match self.apply() {
                Ok(()) => f.close = true,
                Err((h, e)) => crate::alert::show_error(&crate::gtk4::Widget, &h, &e),
            }
        }
    }
}
pub fn rename_item(id: Uuid) {
    let found = read(|s| {
        s.get_group(id)
            .map(|g| (true, g.name.clone()))
            .or_else(|| s.get_connection(id).map(|c| (false, c.name.clone())))
    });
    if let Some((group, name)) = found.flatten() {
        super::open(Rename { id, group, old: name.clone(), name });
    }
}

struct Move {
    text: String,
    connections: Vec<Uuid>,
    groups: Vec<Uuid>,
    to: Option<Uuid>,
    choices: Vec<(Option<Uuid>, String)>,
    single: bool,
}
impl Dialog for Move {
    fn size(&self) -> (f32, f32) {
        (440., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Move"));
        f.text(self.text.clone());
        f.group("", "", |f| {
            f.pick("Group", "", &mut self.to, &self.choices);
        });
        if f.header_end("Move", true) {
            f.close = true;
            let mut failed = Vec::new();
            write(|s| {
                for g in &self.groups {
                    failed.extend(s.move_group_to_parent(*g, self.to).err());
                }
                for c in &self.connections {
                    failed.extend(s.move_connection_to_group(*c, self.to).err());
                }
            });
            reload();
            let n = self.groups.len() + self.connections.len() - failed.len();
            if !failed.is_empty() {
                fail("Error Moving Item", &failed.join("\n"));
            } else if !self.single {
                toast::show_success(&i18n_f("Moved {} item(s).", &[&n.to_string()]));
            }
        }
    }
}
pub fn move_items(ids: Vec<Uuid>) {
    let made = read(|s| {
        let (groups, connections): (Vec<_>, Vec<_>) = ids.iter().partition(|i| s.get_group(**i).is_some());
        // Something whose group moves along stays in that group.
        let inside = |mut at: Option<Uuid>| {
            let mut seen = std::collections::HashSet::new();
            while let Some(g) = at.filter(|g| seen.insert(*g)) {
                if groups.contains(&g) {
                    return true;
                }
                at = s.get_group(g).and_then(|g| g.parent_id);
            }
            false
        };
        let groups: Vec<Uuid> =
            groups.iter().copied().filter(|g| !inside(s.get_group(*g).and_then(|g| g.parent_id))).collect();
        let connections: Vec<Uuid> =
            connections.into_iter().filter(|c| !inside(s.get_connection(*c).and_then(|c| c.group_id))).collect();
        let mut choices: Vec<(Option<Uuid>, String)> = s
            .list_groups()
            .into_iter()
            .filter(|g: &&ConnectionGroup| {
                !groups.iter().any(|m| *m == g.id || operations::is_descendant_of_group(s, g.id, *m))
            })
            .map(|g| (Some(g.id), s.get_group_path(g.id).unwrap_or_else(|| g.name.clone())))
            .collect();
        choices.sort_by_key(|c| c.1.to_lowercase());
        let (nc, ng) = (connections.len().to_string(), groups.len().to_string());
        let single = connections.len() + groups.len() == 1;
        let (text, none, to) = if single {
            let (name, at) = match groups.first() {
                Some(g) => s.get_group(*g).map(|g| (g.name.clone(), g.parent_id)),
                None => s.get_connection(connections[0]).map(|c| (c.name.clone(), c.group_id)),
            }
            .unwrap_or_default();
            let none = if groups.is_empty() { "(Ungrouped)" } else { "(Root Level)" };
            (i18n_f("Move '{}' to:", &[&name]), none, at)
        } else if groups.is_empty() {
            (i18n_f("Select a group for {} connection(s):", &[&nc]), "(No Group)", None)
        } else if connections.is_empty() {
            (i18n_f("Select parent for {} group(s):", &[&ng]), "(Root Level)", None)
        } else {
            let t = i18n_f("Select destination for {} connection(s) and {} group(s):", &[&nc, &ng]);
            (t, "(Root Level)", None)
        };
        choices.insert(0, (None, i18n(none)));
        Move { text, connections, groups, to, choices, single }
    });
    if let Some(m) = made.filter(|m| !m.connections.is_empty() || !m.groups.is_empty()) {
        super::open(m);
    }
}
