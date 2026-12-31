//! "Quick Connect": a session without a saved connection.
use rustconn_core::connection_link::ConnectionLink;
use rustconn_core::models::{ConnectionTemplate, ProtocolType};
use secrecy::SecretString;

use super::parts::some_text;
use super::{read, win};
use crate::i18n::i18n;
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};
use crate::window::quick::*;
use crate::window::types::*;

const PORTS: [u16; 4] = [22, 3389, 5900, 23];
fn index(p: ProtocolType) -> usize {
    match p {
        ProtocolType::Rdp => 1,
        ProtocolType::Vnc => 2,
        ProtocolType::Telnet => 3,
        _ => 0,
    }
}
struct Quick {
    templates: Vec<ConnectionTemplate>,
    template: usize,
    protocol: usize,
    host: String,
    port: u16,
    port_set: bool,
    username: String,
    password: String,
}
impl Quick {
    fn connect(&self) {
        let Some(w) = win() else { return };
        let host = self.host.trim().to_string();
        let username = some_text(&self.username);
        add_to_quick_connect_history(
            &w.quick_connect_history,
            QuickConnectHistoryEntry::new(self.protocol as u32, host.clone(), self.port, username.clone()),
        );
        persist_quick_connect_history(&w.quick_connect_history, &w.state);
        let settings = w.state.borrow().settings().terminal.clone();
        let params = QuickConnectParams {
            host: host.clone(),
            port: self.port,
            username,
            password: (!self.password.is_empty()).then(|| SecretString::from(self.password.clone())),
        };
        let nb = &w.terminal_notebook;
        let id = match self.protocol {
            0 => start_quick_ssh(nb, Some(&w.state), &params, &settings),
            1 => start_quick_rdp(nb, &w.split_view, &w.sidebar, &params),
            2 => start_quick_vnc(nb, &w.split_view, &w.sidebar, &params),
            _ => start_quick_telnet(nb, Some(&w.state), &params, &settings),
        };
        if let Some(id) = id {
            let p = [ProtocolType::Ssh, ProtocolType::Rdp, ProtocolType::Vnc, ProtocolType::Telnet][self.protocol];
            record_quick_session(id, p, &host, self.port);
        }
    }
}
impl Dialog for Quick {
    fn size(&self) -> (f32, f32) {
        (450., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Quick Connect"));
        f.text(i18n("⚠ This connection will not be saved"));
        let mut enter = false;
        f.group("", "", |f| {
            if !self.templates.is_empty() {
                let mut all = vec![i18n("(None)")];
                all.extend(self.templates.iter().map(|t| t.name.clone()));
                if f.combo("Template", "", &mut self.template, &all)
                    && let Some(t) = self.template.checked_sub(1).and_then(|i| self.templates.get(i))
                {
                    self.protocol = index(t.protocol);
                    if !t.host.is_empty() {
                        self.host.clone_from(&t.host);
                    }
                    self.port = t.port;
                    self.port_set = false;
                    if let Some(u) = &t.username {
                        self.username.clone_from(u);
                    }
                }
            }
            if f.combo("Protocol", "", &mut self.protocol, &["SSH", "RDP", "VNC", "Telnet"]) && !self.port_set {
                self.port = PORTS[self.protocol];
            }
            enter |= f.entry_enter("Host", &mut self.host);
            self.port_set |= f.number("Port", "", &mut self.port, (1, 65535), 1);
            enter |= f.entry_enter("Username", &mut self.username);
            enter |= f.password_enter("Password", &mut self.password);
        });
        let t = self.host.to_lowercase();
        let recent: Vec<_> = win()
            .map(|w| w.quick_connect_history.borrow().iter().cloned().collect::<Vec<_>>())
            .unwrap_or_default()
            .into_iter()
            .filter(|e| {
                t.is_empty()
                    || e.host.to_lowercase().contains(&t)
                    || e.username.as_ref().is_some_and(|u| u.to_lowercase().contains(&t))
            })
            .collect();
        if !recent.is_empty() {
            f.group("Recent", "", |f| {
                for (i, e) in recent.iter().enumerate() {
                    if f.item(i, "corner-down-right", &e.display_string(), "", &[], &[], true).clicked {
                        self.protocol = e.protocol_index as usize;
                        self.host.clone_from(&e.host);
                        self.port = e.port;
                        self.username = e.username.clone().unwrap_or_default();
                        f.changed = true;
                    }
                }
            });
        }
        let ok = !self.host.trim().is_empty();
        if f.wants_close() {
            f.close = true;
        }
        if (f.header_end("Connect", ok) || enter) && ok {
            f.close = true;
            self.connect();
        }
    }
}
fn empty() -> Quick {
    Quick {
        templates: read(|s| s.get_all_templates()).unwrap_or_default(),
        template: 0,
        protocol: 0,
        host: String::new(),
        port: 22,
        port_set: false,
        username: String::new(),
        password: String::new(),
    }
}
/// Opens the dialog for a quick connection from the history.
pub fn again(protocol: &str, host: &str, port: u16, username: Option<String>) {
    let mut q = empty();
    q.protocol = match protocol {
        "rdp" => 1,
        "vnc" => 2,
        "telnet" => 3,
        _ => 0,
    };
    q.host = host.to_string();
    q.port = port;
    q.port_set = true;
    q.username = username.unwrap_or_default();
    crate::ui::open(q);
}
pub fn open(link: Option<ConnectionLink>) {
    let mut q = empty();
    if let Some(l) = link {
        q.protocol = index(l.protocol());
        q.host = l.host().to_string();
        q.port = l.port();
        q.port_set = true;
        q.username = l.username().unwrap_or_default().to_string();
    }
    crate::ui::open(q);
}
