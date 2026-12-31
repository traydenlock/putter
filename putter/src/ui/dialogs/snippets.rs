//! Snippets: the library, the picker, the editor and running one.
use std::collections::HashMap;

use rustconn_core::models::{ScriptDelivery, Snippet, SnippetTarget, SnippetVariable};
use rustconn_core::models::SnippetSort;
use rustconn_core::snippet::SnippetManager;
use uuid::Uuid;

use super::parts::some_text;
use super::{confirm, fail, read, win, write};
use crate::i18n::{i18n, i18n_f};
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};
use crate::window::snippets::{resolve_snippet_variables, send};

pub fn no_terminal() {
    fail("No Active Terminal", &i18n("Open a terminal session first before executing a snippet."));
}
fn preview(command: &str) -> String {
    match command.char_indices().nth(50) {
        Some((i, _)) => format!("{}…", &command[..i]),
        None => command.to_string(),
    }
}
/// Runs a snippet in the terminal that has the focus.
fn run_here(id: Uuid) {
    let session = win().and_then(|w| {
        let nb = &w.terminal_notebook;
        nb.get_active_session_id().filter(|s| nb.get_terminal(*s).is_some())
    });
    match session {
        Some(s) => run(id, s, false),
        None => no_terminal(),
    }
}
/// Runs a snippet in a session. Asks for variables that have no value.
pub fn run(id: Uuid, session: Uuid, always_ask: bool) {
    let Some(w) = win() else { return };
    let Some(snippet) = read(|s| s.get_snippet(id).cloned()).flatten() else { return };
    let nb = &w.terminal_notebook;
    if nb.get_terminal(session).is_none() {
        return no_terminal();
    }
    let names = SnippetManager::extract_variables(&snippet.command);
    if names.is_empty() {
        let command = snippet.command.clone();
        return send(nb, session, &snippet, command, always_ask);
    }
    let (known, missing) = resolve_snippet_variables(&snippet, &w.state);
    if missing.is_empty() {
        let command = SnippetManager::substitute_variables(&snippet.command, &known);
        return send(nb, session, &snippet, command, always_ask);
    }
    let values = names
        .into_iter()
        .map(|n| {
            let hint =
                snippet.variables.iter().find(|v| v.name == n).and_then(|v| v.description.clone()).unwrap_or_default();
            let value = known.get(&n).cloned().unwrap_or_default();
            (n, hint, value)
        })
        .collect();
    crate::ui::open(Values { snippet, session, always_ask, values });
}

struct Values {
    snippet: Snippet,
    session: Uuid,
    always_ask: bool,
    values: Vec<(String, String, String)>,
}
impl Dialog for Values {
    fn size(&self) -> (f32, f32) {
        (460., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Enter Variable Values"));
        let mut enter = false;
        f.group("", "", |f| {
            for (n, hint, v) in &mut self.values {
                if hint.is_empty() {
                    enter |= f.entry_enter(n, v);
                } else {
                    f.entry_hint(n, hint, v, "");
                }
            }
        });
        if f.header_end("Execute", true) || enter {
            f.close = true;
            let values: HashMap<_, _> = self.values.iter().map(|(n, _, v)| (n.clone(), v.clone())).collect();
            let command = SnippetManager::substitute_variables(&self.snippet.command, &values);
            if let Some(w) = win() {
                send(&w.terminal_notebook, self.session, &self.snippet, command, self.always_ask);
            }
        }
    }
}

// ---- lists ---------------------------------------------------------------------

struct Manager {
    query: String,
    sort: usize,
}
impl Dialog for Manager {
    fn size(&self) -> (f32, f32) {
        (600., 620.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Manage Snippets"));
        if f.header_end_icon("plus", "New Snippet") {
            edit(None, String::new());
        }
        f.search("Search snippets…", &mut self.query);
        let all = read(|s| {
            let mut v = if self.query.is_empty() { s.list_snippets() } else { s.search_snippets(&self.query) };
            SnippetSort::from_index(self.sort as u32).sort(&mut v);
            v.into_iter().map(|s| (s.id, s.name.clone(), preview(&s.command))).collect::<Vec<_>>()
        })
        .unwrap_or_default();
        f.group("", "", |f| {
            let names: Vec<_> = SnippetSort::all().iter().map(|s| i18n(s.display_name())).collect();
            f.combo("Sort snippets by", "", &mut self.sort, &names);
        });
        if all.is_empty() {
            f.empty("clipboard-list", "No snippets available", "");
        }
        f.group("", "", |f| {
            for (id, name, command) in all {
                let hit = f.item(
                    id,
                    "",
                    &name,
                    &command,
                    &[],
                    &[("play", "Execute"), ("pencil", "Edit"), ("trash", "Delete")],
                    false,
                );
                match hit.button {
                    Some(0) => run_here(id),
                    Some(1) => edit(read(|s| s.get_snippet(id).cloned()).flatten(), String::new()),
                    Some(_) => {
                        let body = i18n("Are you sure you want to delete this snippet?");
                        confirm("Delete Snippet?", &body, "Delete", move || {
                            if let Some(Err(e)) = write(|s| s.delete_snippet(id)) {
                                fail("Could Not Delete Snippet", &i18n_f("Deleting the snippet failed: {}", &[&e]));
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
    crate::ui::open(Manager { query: String::new(), sort: SnippetSort::default().index() as usize });
}

struct Picker(String);
impl Dialog for Picker {
    fn size(&self) -> (f32, f32) {
        (520., 520.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Execute Snippet"));
        f.search("Search snippets…", &mut self.0);
        let all = read(|s| {
            let v = if self.0.is_empty() { s.list_snippets() } else { s.search_snippets(&self.0) };
            v.into_iter()
                .filter(|s| s.target.is_terminal_compatible())
                .map(|s| (s.id, s.name.clone(), preview(&s.command), s.category.clone().unwrap_or_default()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
        if all.is_empty() {
            f.empty("clipboard-list", "No snippets available", "Create snippets in the Manage Snippets dialog");
        }
        f.group("", "", |f| {
            for (id, name, command, category) in all {
                if f.item(id, "", &name, &command, &[category], &[], true).clicked {
                    f.close = true;
                    run_here(id);
                }
            }
        });
    }
}
pub fn pick() {
    crate::ui::open(Picker(String::new()));
}

// ---- editor ----------------------------------------------------------------------

struct Editor {
    old: Option<Snippet>,
    name: String,
    description: String,
    category: String,
    tags: String,
    target: SnippetTarget,
    delivery: ScriptDelivery,
    ask: bool,
    command: String,
    variables: Vec<(String, String, String)>,
}
impl Editor {
    fn build(&self) -> Snippet {
        let mut s = self.old.clone().unwrap_or_else(|| Snippet::new(String::new(), String::new()));
        s.name = self.name.trim().to_string();
        s.command.clone_from(&self.command);
        s.description = some_text(&self.description);
        s.category = some_text(&self.category);
        s.tags = self.tags.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
        s.target = self.target;
        s.delivery = self.delivery;
        s.confirm_before_run = self.ask;
        s.variables = self
            .variables
            .iter()
            .map(|(n, d, v)| SnippetVariable {
                name: n.clone(),
                description: some_text(d),
                default_value: (!v.is_empty()).then(|| v.clone()),
            })
            .collect();
        s
    }
}
impl Dialog for Editor {
    fn size(&self) -> (f32, f32) {
        (600., 680.)
    }
    fn guarded(&self) -> bool {
        true
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n(if self.old.is_some() { "Edit Snippet" } else { "New Snippet" }));
        f.group("Snippet Info", "", |f| {
            f.entry_hint("Name", "", &mut self.name, &i18n("Enter snippet name"));
            f.entry_hint("Description", "", &mut self.description, &i18n("Optional description"));
            f.entry_hint("Category", "", &mut self.category, &i18n("e.g., System, Network"));
            f.entry_hint("Tags", "Comma-separated", &mut self.tags, &i18n("tag1, tag2, …"));
            let targets = [
                (SnippetTarget::Terminal, i18n("Terminal (SSH/Local)")),
                (SnippetTarget::Windows, i18n("Windows (RDP)")),
                (SnippetTarget::Any, i18n("Any")),
            ];
            f.pick("Target", "Where this snippet can be executed", &mut self.target, &targets);
            let ways = [
                (ScriptDelivery::Auto, i18n("Auto")),
                (ScriptDelivery::Clipboard, i18n("Clipboard (fast)")),
                (ScriptDelivery::Autotype, i18n("Autotype (reliable)")),
            ];
            f.pick("Delivery", "How to send the script to the remote session", &mut self.delivery, &ways);
            f.switch(
                "Confirm before running",
                "Show a confirmation dialog every time this snippet is run",
                &mut self.ask,
            );
        });
        f.group("Command", "Use ${variable_name} for placeholders", |f| {
            f.area("", &mut self.command, 6);
        });
        for n in SnippetManager::extract_variables(&self.command) {
            if !self.variables.iter().any(|v| v.0 == n) {
                self.variables.push((n, String::new(), String::new()));
            }
        }
        f.heading("Variables");
        f.text(i18n("Variables are auto-detected from ${name} placeholders in the command"));
        for (n, d, v) in &mut self.variables {
            f.scope(n.as_str(), |f| {
                f.group("", "", |f| {
                    f.item("name", "", &i18n("Name"), n, &[], &[], false);
                    f.entry("Description", d);
                    f.entry("Default", v);
                });
            });
        }
        let good = !self.name.trim().is_empty() && !self.command.trim().is_empty();
        if f.header_end(if self.old.is_some() { "Save" } else { "Create" }, good) {
            let s = self.build();
            let r = match &self.old {
                Some(o) => write(|st| st.update_snippet(o.id, s)),
                None => write(|st| st.create_snippet(s).map(|_| ())),
            };
            match r {
                Some(Err(e)) => fail("Could Not Save Snippet", &e),
                _ => f.close = true,
            }
        }
    }
}
fn edit(old: Option<Snippet>, command: String) {
    let s = old.clone().unwrap_or_else(|| Snippet::new(String::new(), command));
    crate::ui::open(Editor {
        old,
        name: s.name,
        description: s.description.unwrap_or_default(),
        category: s.category.unwrap_or_default(),
        tags: s.tags.join(", "),
        target: s.target,
        delivery: s.delivery,
        ask: s.confirm_before_run,
        command: s.command,
        variables: s
            .variables
            .into_iter()
            .map(|v| (v.name, v.description.unwrap_or_default(), v.default_value.unwrap_or_default()))
            .collect(),
    });
}
/// Opens the editor for a new snippet with this command.
pub fn edit_new(command: String) {
    edit(None, command);
}
