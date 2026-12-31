//! The open sessions, and text for one of them.
use uuid::Uuid;

use super::{confirm, read, win};
use crate::i18n::{i18n, i18n_f};
use crate::ui::Look;
use crate::ui::form::{Dialog, Form, Row};

struct Sessions {
    selected: Option<Uuid>,
}
impl Dialog for Sessions {
    fn size(&self) -> (f32, f32) {
        (560., 520.)
    }
    fn draw(&mut self, f: &mut Form) {
        let Some(w) = win() else { return };
        let nb = w.terminal_notebook.clone();
        f.title(i18n("Active Sessions"));
        f.fill = true;
        if f.header_start_icon("refresh-cw", "Refresh") {
            crate::ui::refresh();
        }
        let mut ids = nb.ordered_session_ids();
        ids.extend(nb.detached_session_ids());
        let all: Vec<_> = ids.into_iter().filter_map(|id| nb.get_session_info(id)).collect();
        f.text(i18n_f("{} active session(s)", &[&all.len().to_string()]));
        let rows: Vec<Row> = all
            .iter()
            .map(|i| {
                let protocol = i.protocol.to_uppercase();
                let sub = read(|s| s.get_connection(i.connection_id).map(|c| c.host.clone()))
                    .flatten()
                    .map_or_else(|| protocol.clone(), |h| format!("{h} ({protocol})"));
                let mut r = Row::new(crate::ui::style::protocol_icon(&i.protocol), i.name.clone(), sub);
                if nb.is_detached(i.id) {
                    r.end = i18n_f("{} — in a separate window", &[&protocol]);
                }
                r
            })
            .collect();
        if rows.is_empty() {
            f.empty("play", "No Active Sessions", "Open a connection to start a session");
        }
        let at = all.iter().position(|i| Some(i.id) == self.selected);
        let hit = f.list("sessions", 0., at, &rows, false);
        if let Some(i) = hit.clicked.or(hit.opened) {
            self.selected = Some(all[i].id);
        }
        let on = at.is_some();
        let id = self.selected.unwrap_or_default();
        if f.footer_button("Switch To", Look::Default, on) || hit.opened.is_some() {
            f.close = true;
            if nb.is_detached(id) {
                crate::ui::detached::show(id);
            } else {
                nb.switch_to_tab(id);
            }
        }
        if f.footer_button("Send Text", Look::Default, on) {
            send_text(id);
        }
        if f.footer_button("Terminate", Look::Destructive, on) {
            let body = i18n("Are you sure you want to terminate this session?");
            confirm("Terminate Session?", &body, "Terminate", move || nb.close_tab(id));
        }
    }
}
pub fn open() {
    crate::ui::open(Sessions { selected: None });
}

struct SendText {
    session: Uuid,
    text: String,
    newline: bool,
}
impl Dialog for SendText {
    fn size(&self) -> (f32, f32) {
        (460., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Send Text to Session"));
        f.text(i18n("Enter text to send to the session:"));
        let mut enter = false;
        f.group("", "", |f| {
            enter = f.entry_enter("Text to send…", &mut self.text);
            f.check("Append newline (press Enter)", "", &mut self.newline);
        });
        f.cancel_button();
        if f.header_end("Send", true) || enter {
            f.close = true;
            if let Some(w) = win().filter(|_| !self.text.is_empty()) {
                let end = if self.newline { "\n" } else { "" };
                w.terminal_notebook.send_text_to_session(self.session, &format!("{}{end}", self.text));
            }
        }
    }
}
pub fn send_text(session: Uuid) {
    crate::ui::open(SendText { session, text: String::new(), newline: true });
}
