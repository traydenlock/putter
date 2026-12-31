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
pub mod import;
pub mod key_setup;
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

use super::form::{Dialog, Form};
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

pub fn search_help() {}
pub fn type_text(_: Remote) {}
pub fn open_password_manager(_: &Rc<MainWindow>, _: SecretBackendType, _: Option<&str>) {}
pub fn split_with(_: u64) {}
pub fn rename_tab(_: Uuid) {}
pub fn tab_group(_: Uuid) {}
pub fn terminal_theme(_: Uuid) {}
pub fn duplicate_range(_: Uuid) {}
pub fn rename_item(_: Uuid) {}
pub fn move_items(_: Vec<Uuid>) {}
