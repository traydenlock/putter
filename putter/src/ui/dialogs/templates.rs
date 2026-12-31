//! Templates: connections with values filled in.
use rustconn_core::models::{ConnectionTemplate, ProtocolType};
use uuid::Uuid;

use super::{confirm, editor, read, write};
use crate::i18n::{i18n, i18n_f};
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};

const SECTIONS: [&str; 4] = ["SSH Templates", "RDP Templates", "VNC Templates", "SPICE Templates"];
const FILTERS: [&str; 5] = ["All", "SSH", "RDP", "VNC", "SPICE"];

/// The section of a protocol; everything in a terminal is with SSH.
fn section(p: ProtocolType) -> Option<usize> {
    match p {
        ProtocolType::Web => None,
        ProtocolType::Rdp => Some(1),
        ProtocolType::Vnc => Some(2),
        ProtocolType::Spice => Some(3),
        _ => Some(0),
    }
}
fn shown(t: &ConnectionTemplate, filter: usize) -> bool {
    match filter {
        1 => t.protocol == ProtocolType::Ssh,
        2 => t.protocol == ProtocolType::Rdp,
        3 => t.protocol == ProtocolType::Vnc,
        4 => t.protocol == ProtocolType::Spice,
        _ => true,
    }
}
fn details(t: &ConnectionTemplate) -> String {
    if let Some(d) = &t.description {
        return d.clone();
    }
    let mut parts = vec![];
    if !t.host.is_empty() {
        parts.push(i18n_f("Host: {}", &[&t.host]));
    }
    parts.push(i18n_f("Port: {}", &[&t.port.to_string()]));
    if let Some(u) = &t.username {
        parts.push(i18n_f("User: {}", &[u]));
    }
    parts.join(" | ")
}

#[derive(Default)]
struct Manager {
    filter: usize,
    chosen: Option<Uuid>,
}
impl Dialog for Manager {
    fn size(&self) -> (f32, f32) {
        (560., 560.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Manage Templates"));
        if f.header_end_icon("plus", "New Template") {
            editor::open_template(None);
        }
        let all = read(|s| s.get_all_templates()).unwrap_or_default();
        f.group("", "", |f| {
            f.combo("Filter by protocol:", "", &mut self.filter, &FILTERS.map(i18n));
        });
        if all.is_empty() {
            f.empty(
                "file-text",
                "No Templates",
                "Create a template to quickly set up new connections with predefined settings.",
            );
        }
        let mut used = None;
        for (i, title) in SECTIONS.iter().enumerate() {
            let part: Vec<_> =
                all.iter().filter(|t| section(t.protocol) == Some(i) && shown(t, self.filter)).collect();
            if part.is_empty() {
                continue;
            }
            f.group(if self.filter == 0 { title } else { "" }, "", |f| {
                for t in part {
                    let icon = t.icon.clone().unwrap_or_else(|| {
                        crate::terminal::labels::protocol_icon(t.protocol.as_str()).to_string()
                    });
                    let marks = if self.chosen == Some(t.id) { vec!["✓".to_string()] } else { vec![] };
                    if f.item(t.id, &icon, &t.name, &details(t), &marks, &[], true).clicked {
                        self.chosen = Some(t.id);
                    }
                }
            });
        }
        let t = all.into_iter().find(|t| Some(t.id) == self.chosen);
        let on = t.is_some();
        if f.footer_button("Edit", Look::Default, on) {
            editor::open_template(t.clone());
        }
        if f.footer_button("Delete", Look::Destructive, on)
            && let Some(id) = self.chosen
        {
            confirm(
                "Delete Template?",
                &i18n("Are you sure you want to delete this template?"),
                "Delete",
                move || {
                    if let Some(Err(e)) = write(|s| s.delete_template(id)) {
                        tracing::error!("Failed to delete template: {e}");
                    }
                    crate::ui::refresh();
                },
            );
        }
        if f.footer_button("Use Template", Look::Suggested, on) {
            f.close = true;
            used = t;
        }
        if let Some(t) = used {
            let mut c = t.apply(None);
            c.icon = t.icon;
            editor::open_with("New Connection from Template", c, None);
        }
    }
}
pub fn manage() {
    crate::ui::open(Manager::default());
}
