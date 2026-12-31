//! The script library: edit scripts and run them in the active session.
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use rustconn_core::script::ScriptManager;

use super::{confirm, read, win};
use crate::i18n::{i18n, i18n_f};
use crate::script_runner::{ScriptOutcome, ScriptRunner, is_script_running, script_runtime, stop_script_for_session};
use crate::toast;
use crate::ui::Look;
use crate::ui::form::{Dialog, Form, Row};

#[path = "scripts_text.rs"]
pub mod texts;

pub fn library() -> Option<ScriptManager> {
    read(|s| ScriptManager::new(s.config_manager().clone()))
}
/// The scripts of the library.
pub fn library_ids() -> Vec<String> {
    library().map(|m| m.list_scripts()).unwrap_or_default()
}
/// Puts the example scripts into the library, in the background.
pub fn seed() {
    if let Some(m) = library() {
        std::thread::spawn(move || texts::seed_examples(&m, texts::BUNDLED_EXAMPLES));
    }
}

/// How the run started from this window is doing.
#[derive(Default)]
struct Run {
    since: Cell<Option<Instant>>,
    status: RefCell<String>,
}
#[derive(Default)]
struct Scripts {
    all: Vec<String>,
    query: String,
    chosen: Option<String>,
    /// An editor is shown, for a chosen or a new script.
    editing: bool,
    id: String,
    source: String,
    run: Rc<Run>,
    alive: Rc<Cell<bool>>,
}
impl Scripts {
    fn say(&self, text: String) {
        *self.run.status.borrow_mut() = text;
    }
    fn load(&mut self, id: String) {
        self.editing = true;
        match library().map(|m| m.load_script(&id)) {
            Some(Ok(source)) => {
                self.id.clone_from(&id);
                self.source = source;
                self.chosen = Some(id);
                self.say(i18n("Editing script. Save writes it back to the library."));
            }
            Some(Err(e)) => self.say(format!("{}: {e}", i18n("Could not load script"))),
            None => {}
        }
    }
    fn save(&mut self) {
        let id = self.id.trim().to_string();
        if id.is_empty() {
            return self.say(i18n("A script id is required."));
        }
        match library().map(|m| m.save_script(&id, &self.source)) {
            Some(Err(e)) => self.say(format!("{}: {e}", i18n("Could not save script"))),
            _ => {
                self.say(i18n("Script saved."));
                self.all = library_ids();
                self.chosen = Some(id);
            }
        }
    }
    fn start(&mut self) {
        let Some(w) = win() else { return };
        let Some(session) = w.terminal_notebook.get_active_session_id() else {
            return self.say(i18n("Open a session first, then run the script."));
        };
        let source = match library().map(|m| m.load_script(self.id.trim())) {
            Some(Ok(s)) => s,
            Some(Err(e)) => return self.say(format!("{}: {e}", i18n("Could not load script"))),
            None => return,
        };
        let Some(runtime) = script_runtime() else {
            return self.say(i18n("Script runtime is not ready."));
        };
        let connection = w.terminal_notebook.get_session_info(session).map(|s| s.connection_id).unwrap_or_default();
        let run = self.run.clone();
        let started = Instant::now();
        self.run.since.set(Some(started));
        let done = Rc::new(move |outcome| {
            let seconds = format!("{:.1}", started.elapsed().as_secs_f64());
            *run.status.borrow_mut() = match outcome {
                ScriptOutcome::Finished => i18n_f("Script finished in {} s.", &[&seconds]),
                ScriptOutcome::Stopped => i18n_f("Script stopped after {} s.", &[&seconds]),
                ScriptOutcome::Failed(e) => i18n_f("Script failed after {} s: {}", &[&seconds, &e]),
            };
            run.since.set(None);
            crate::ui::refresh();
        });
        let r = ScriptRunner::start_for_session(
            &source,
            session,
            connection,
            w.state.clone(),
            w.terminal_notebook.clone(),
            runtime.sidebar.clone(),
            runtime.monitoring.clone(),
            runtime,
            Some(done),
        );
        if let Err(e) = r {
            self.run.since.set(None);
            self.say(format!("{}: {e}", i18n("Could not start script")));
        }
    }
    fn stop(&self) {
        let Some(session) = win().and_then(|w| w.terminal_notebook.get_active_session_id()) else {
            return self.say(i18n("Open a session first, then stop the script."));
        };
        let here = self.run.since.get().is_some();
        if !stop_script_for_session(session) {
            self.say(i18n("No script is running on this session."));
        } else if !here {
            self.say(i18n("Script stopped."));
        }
    }
    fn editor(&mut self, f: &mut Form, gone: &Rc<Cell<bool>>) {
        if !self.editing {
            f.empty("square-terminal", "Select or create a script.", "");
            return;
        }
        f.group("", "", |f| {
            f.entry("Script id (file name)", &mut self.id);
        });
        f.code_area("source", &mut self.source);
        let running = win()
            .and_then(|w| w.terminal_notebook.get_active_session_id())
            .is_some_and(is_script_running);
        let status = match self.run.since.get() {
            Some(t) => i18n_f("Script running… {} s", &[&format!("{:.1}", t.elapsed().as_secs_f64())]),
            None => self.run.status.borrow().clone(),
        };
        f.status(&status, false);
        let saved = self.chosen.is_some();
        let buttons = [
            ("Delete", Look::Destructive, saved),
            ("Stop", Look::Default, running),
            ("Save", Look::Default, true),
            ("Run", Look::Suggested, saved && self.run.since.get().is_none()),
        ];
        match f.buttons(&buttons) {
            Some(0) => {
                let gone = gone.clone();
                delete(&self.id, move || gone.set(true));
            }
            Some(1) => self.stop(),
            Some(2) => self.save(),
            Some(_) => self.start(),
            None => {}
        }
    }
}
impl Dialog for Scripts {
    fn size(&self) -> (f32, f32) {
        (860., 620.)
    }
    fn closed(&mut self) {
        self.alive.set(false);
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Scripts"));
        if f.header_end_icon("circle-help", "Script language reference") {
            crate::ui::open(Reference);
        }
        let q = self.query.to_lowercase();
        let shown: Vec<String> = self.all.iter().filter(|i| i.to_lowercase().contains(&q)).cloned().collect();
        let rows: Vec<Row> = shown.iter().map(|i| Row::new("", i.clone(), "")).collect();
        let at = self.chosen.as_ref().and_then(|c| shown.iter().position(|s| s == c));
        let mut query = std::mem::take(&mut self.query);
        let (new, hit) = f.sides(
            250.,
            |f| {
                let new = f.buttons(&[("New Script", Look::Default, true)]).is_some();
                f.search("Search", &mut query);
                if rows.is_empty() {
                    f.empty("square-terminal", "No Scripts", "Scripts are stored in the script library folder.");
                }
                (new, f.list("scripts", 0., at, &rows, false))
            },
            |f| self.editor(f, &GONE.with(Rc::clone)),
        );
        self.query = query;
        if GONE.with(|g| g.replace(false)) {
            *self = Self { run: self.run.clone(), alive: self.alive.clone(), all: library_ids(), ..Self::default() };
            self.say(i18n("Script deleted."));
        }
        if new {
            self.editing = true;
            self.chosen = None;
            self.id.clear();
            self.source.clear();
            self.say(i18n("New script. Enter an id and source, then Save."));
            crate::ui::refresh();
        }
        if let Some(i) = hit.clicked.or(hit.opened) {
            self.load(shown[i].clone());
            crate::ui::refresh();
        }
    }
}
thread_local! {
    /// The script that is shown was deleted.
    static GONE: Rc<Cell<bool>> = Rc::default();
}
/// Asks, then deletes a script from the library.
pub fn delete(id: &str, done: impl FnOnce() + 'static) {
    let id = id.trim().to_string();
    let body = i18n_f("“{}” will be removed from the script library, and every connection and group that runs it will stop running it.", &[&id]);
    confirm("Delete Script?", &body, "Delete", move || {
        match library().map(|m| m.delete_script(&id)) {
            Some(Ok(())) => {
                toast::show_info(&i18n_f("Deleted script “{}”", &[&id]));
                done();
            }
            Some(Err(e)) => toast::show_error(&format!("{}: {e}", i18n("Could not delete script"))),
            None => {}
        }
        crate::ui::refresh();
    });
}
struct Reference;
impl Dialog for Reference {
    fn size(&self) -> (f32, f32) {
        (760., 640.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("RustConn Script Language"));
        f.fill = true;
        f.text_view(&crate::i18n::ours(texts::SCRIPT_LANGUAGE_REFERENCE.replace("RUSTCONN", "PUTTER")));
    }
}
pub fn manage() {
    let alive = Rc::new(Cell::new(true));
    let watch = alive.clone();
    crate::glib::timeout_add_local(Duration::from_millis(400), move || {
        crate::ui::refresh();
        if watch.get() { crate::glib::ControlFlow::Continue } else { crate::glib::ControlFlow::Break }
    });
    crate::ui::open(Scripts { all: library_ids(), alive, ..Scripts::default() });
}
