//! What the shown session's connection is made of.
use super::{read, win};
use crate::i18n::i18n;
use crate::ui::form::{Dialog, Form};
use crate::ui::{Look, run_action};
use crate::window::copy_field_actions::{ConnectionDetails, connection_details};

struct Details(Option<ConnectionDetails>);
impl Dialog for Details {
    fn size(&self) -> (f32, f32) {
        (440., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Connection Details"));
        let Some(d) = &self.0 else {
            f.text(i18n("This session has no saved connection"));
            return;
        };
        f.title(d.name.clone());
        f.subtitle(d.protocol.clone());
        let id = d.id;
        f.group("", "", |f| {
            let mut add = |t: &str, v: &str| {
                f.item(t, "", &i18n(t), v, &[], &[], false);
            };
            if let Some(v) = &d.description {
                add("Description", v);
            }
            if let Some(v) = &d.group_path {
                add("Group", v);
            }
            if !d.tags.is_empty() {
                add("Tags", &d.tags.join(", "));
            }
            if let Some(v) = &d.environment {
                add("Environment", v);
            }
            add("Credentials", &d.credential_source);
            add("Route", &d.route.clone().unwrap_or_else(|| i18n("Direct")));
            let last = d.last_connected.and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map_or_else(
                || i18n("Never"),
                |t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string(),
            );
            add("Last connected", &last);
        });
        let pressed = f.buttons(&[
            ("Connect", Look::Suggested, true),
            ("Diagnose…", Look::Default, true),
            ("Edit…", Look::Default, true),
            ("Copy Address", Look::Default, true),
        ]);
        if let Some(i) = pressed {
            f.close = true;
            match i {
                0 => run_action(&format!("connect::{id}")),
                1 => super::diagnostics::open(id),
                2 => run_action(&format!("edit-connection-by-id::{id}")),
                _ => run_action(&format!("copy-connection-field::{id}|address")),
            }
        }
        for own in [false, true] {
            f.group("", "", |f| {
                for r in d.rows.iter().filter(|r| r.is_property == own) {
                    let value = r.value.as_deref().unwrap_or_default();
                    if f.item(&r.label, "", &r.label, value, &[], &[("copy", "Copy")], false).button.is_some() {
                        run_action(&format!("copy-connection-field::{}", r.target));
                    }
                }
            });
        }
    }
}
pub fn open() {
    let id = win().and_then(|w| {
        let nb = &w.terminal_notebook;
        nb.get_session_info(nb.get_active_session_id()?).map(|i| i.connection_id)
    });
    let d = id.and_then(|id| read(|s| connection_details(s, id)).flatten());
    crate::ui::open(Details(d));
}
