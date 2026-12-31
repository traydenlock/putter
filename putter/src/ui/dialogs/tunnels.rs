//! SSH tunnels that run without a session.
use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{div, px};
use rustconn_core::models::{
    Connection, PortForward, PortForwardDirection, ProtocolConfig, ProtocolType, StandaloneTunnel,
};
use rustconn_core::models::TunnelStatus;
use rustconn_core::tunnel_manager::TunnelManagerError;
use rustconn_core::tunnel_preview::{TunnelPreviewParams, build_tunnel_preview_command};
use secrecy::ExposeSecret;
use uuid::Uuid;

use super::parts::jump_hosts;
use super::{confirm, fail, ok, read, win, write};
use crate::i18n::{i18n, i18n_f};
use crate::toast;
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};
use crate::ui::style::{icon, pal};

const MAX_FORWARDS: usize = 20;

/// Redraws while a dialog shows how tunnels are doing.
struct Watch(Rc<Cell<bool>>);
impl Watch {
    fn new() -> Self {
        let on = Rc::new(Cell::new(true));
        let w = on.clone();
        crate::glib::timeout_add_local(Duration::from_secs(2), move || {
            crate::ui::refresh();
            if w.get() { crate::glib::ControlFlow::Continue } else { crate::glib::ControlFlow::Break }
        });
        Self(on)
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.0.set(false);
    }
}
fn running(id: Uuid) -> bool {
    win().is_some_and(|w| w.tunnel_manager.borrow().is_running(id))
}
fn label(c: &Connection) -> String {
    format!("{} ({}@{})", c.name, c.username.as_deref().unwrap_or("?"), c.host)
}
fn connection(id: Uuid) -> Option<Connection> {
    read(|s| s.get_connection(id).cloned()).flatten()
}

struct Manager {
    open: HashSet<Uuid>,
    _watch: Watch,
}
impl Dialog for Manager {
    fn size(&self) -> (f32, f32) {
        (600., 540.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("SSH Tunnels"));
        if f.header_end_icon("plus", "Add Tunnel") {
            build(None);
        }
        let all = read(|s| s.settings().standalone_tunnels.clone()).unwrap_or_default();
        if all.is_empty() {
            f.empty("waypoints", "No Tunnels Configured", "SSH tunnels forward ports through encrypted connections");
            if f.buttons(&[("Add Tunnel", Look::Suggested, true)]).is_some() {
                build(None);
            }
            return;
        }
        let (up, down): (Vec<_>, Vec<_>) = all.into_iter().partition(|t| running(t.id));
        for (title, part, up) in [("Active", up, true), ("Stopped", down, false)] {
            f.group(title, "", |f| {
                for t in part {
                    f.scope(t.id, |f| self.row(f, t, up));
                }
            });
        }
    }
}
impl Manager {
    fn row(&mut self, f: &mut Form, t: StandaloneTunnel, up: bool) {
        let summary =
            if t.forwards.is_empty() { i18n("No port forwards configured") } else { t.forwards_summary() };
        let failure = win()
            .filter(|_| !up)
            .and_then(|w| w.tunnel_manager.borrow().last_failure(t.id).map(|e| e.trim().to_string()));
        let (name, state) = match (&failure, up) {
            (Some(_), _) => ("triangle-alert", "Stopped unexpectedly"),
            (None, true) => ("circle-check", "Running"),
            (None, false) => ("circle", "Stopped"),
        };
        let toggle = if up { ("square", "Stop Tunnel") } else { ("play", "Start Tunnel") };
        let hit = f.item("head", name, &t.name, &summary, &[i18n(state)], &[toggle], true);
        if hit.clicked && !self.open.remove(&t.id) {
            self.open.insert(t.id);
        }
        if hit.button.is_some() {
            if up {
                stop(&t);
            } else {
                start(&t);
            }
            crate::ui::refresh();
        }
        if !self.open.contains(&t.id) {
            return;
        }
        let c = connection(t.connection_id).map_or_else(|| i18n("Unknown connection"), |c| label(&c));
        f.info("SSH Connection", &c);
        if let Some(e) = failure {
            f.info("Last Error", &e);
        }
        let buttons = [("pencil", "Edit Tunnel"), ("trash", "Delete Tunnel")];
        match f.item("actions", "", &i18n("Actions"), "", &[], &buttons, false).button {
            Some(0) => build(Some(t)),
            Some(_) => delete(t),
            None => {}
        }
    }
}
fn stop(t: &StandaloneTunnel) {
    let Some(w) = win() else { return };
    let r = w.tunnel_manager.borrow_mut().stop(t.id);
    if let Err(e) = r {
        tracing::error!("Failed to stop tunnel: {e}");
        toast::show_error(&i18n_f("Could not stop tunnel '{}'.", &[&t.name]));
    }
}
fn start(t: &StandaloneTunnel) {
    let Some(w) = win() else { return };
    let Some(mut c) = connection(t.connection_id) else {
        let text = "“{}” refers to an SSH connection that no longer exists. Edit the tunnel and pick a connection.";
        return fail("Tunnel Did Not Start", &i18n_f(text, &[&t.name]));
    };
    let password = read(|s| s.get_cached_credentials(t.connection_id).map(|c| c.password.clone()))
        .flatten()
        .filter(|p| !p.expose_secret().is_empty());
    let groups = read(|s| s.list_groups_owned()).unwrap_or_default();
    let agent = rustconn_core::connection::ssh_inheritance::resolve_ssh_agent_socket(&c, &groups);
    if let ProtocolConfig::Ssh(cfg) = &mut c.protocol_config {
        cfg.ssh_agent_socket = agent;
    }
    let r = w.tunnel_manager.borrow_mut().start(t, &c, password.as_ref(), &[]);
    if let Err(e) = r {
        fail("Tunnel Did Not Start", &start_error(&t.name, &e));
    }
}
fn start_error(name: &str, e: &TunnelManagerError) -> String {
    match e {
        TunnelManagerError::ProgramNotFound { program } => {
            let remedy = match program.as_str() {
                "ssh" => i18n("Install the OpenSSH client and try again."),
                "mptcpize" => i18n("It ships with the Multipath TCP tools (package “mptcpd” on most distributions). Install them, or turn off Multipath TCP for this connection."),
                _ => i18n("Install it, or make sure it can be found on PATH."),
            };
            i18n_f("“{}” needs {}, which is not installed or not on PATH. {}", &[name, program, &remedy])
        }
        TunnelManagerError::NotSshConnection(_) => i18n_f(
            "“{}” is attached to a connection that is not SSH. Port forwarding needs an SSH connection.",
            &[name],
        ),
        TunnelManagerError::AlreadyRunning(_) => i18n_f("“{}” is already running.", &[name]),
        _ => i18n_f("“{}” could not be started: {}", &[name, &e.to_string()]),
    }
}
fn delete(t: StandaloneTunnel) {
    let body = i18n_f("Tunnel \"{}\" will be permanently removed.", &[&t.name]);
    confirm("Delete Tunnel?", &body, "Delete", move || {
        if running(t.id) {
            stop(&t);
        }
        let r = write(|s| {
            s.settings_mut().standalone_tunnels.retain(|o| o.id != t.id);
            s.save_settings()
        });
        if let Some(Err(e)) = r {
            fail(
                "Could Not Save Changes",
                &i18n_f("The tunnel was removed, but saving the change failed and it may return on next launch: {}", &[&e]),
            );
        }
        crate::ui::refresh();
    });
}
pub fn open() {
    crate::ui::open(Manager { open: HashSet::new(), _watch: Watch::new() });
}

// ---- the builder ------------------------------------------------------------------

struct Builder {
    t: StandaloneTunnel,
    new: bool,
    step: usize,
    /// How many SSH connections were known; the newest is chosen when one is added.
    known: Vec<Uuid>,
    jump: Option<Uuid>,
    open: HashSet<usize>,
    saved: Rc<Cell<bool>>,
    _watch: Option<Watch>,
}
fn ssh_connections() -> Vec<Connection> {
    let mut all: Vec<Connection> = read(|s| {
        s.list_connections().into_iter().filter(|c| c.protocol == ProtocolType::Ssh).cloned().collect()
    })
    .unwrap_or_default();
    all.sort_by_key(|c| c.name.to_lowercase());
    all
}
fn valid(p: &PortForward) -> bool {
    p.local_port != 0
        && (p.direction == PortForwardDirection::Dynamic
            || (!p.remote_host.trim().is_empty() && p.remote_port != 0))
}
impl Builder {
    fn bastion(&self) -> Option<Connection> {
        let own = || match connection(self.t.connection_id)?.protocol_config {
            ProtocolConfig::Ssh(c) => c.jump_host_id,
            _ => None,
        };
        connection(self.jump.or_else(own)?)
    }
    fn diagram(&self, f: &mut Form) {
        let p = pal();
        let first = self.t.forwards.first();
        let c = connection(self.t.connection_id);
        let via = self.bastion().map(|b| b.host).or_else(|| match &c.as_ref()?.protocol_config {
            ProtocolConfig::Ssh(c) => c.proxy_jump.clone(),
            _ => None,
        });
        let port = |n: Option<u16>| n.map(|n| format!(":{n}")).unwrap_or_default();
        let mut nodes = vec![("monitor", i18n("Localhost"), port(first.map(|p| p.local_port)))];
        if let Some(b) = via {
            nodes.push(("lock", b, String::new()));
        }
        nodes.push(if first.is_some_and(|p| p.direction == PortForwardDirection::Dynamic) {
            ("server", i18n("SOCKS proxy"), String::new())
        } else {
            let host = c.map_or_else(|| i18n("Target"), |c| c.host);
            ("server", host, port(first.map(|p| p.remote_port)))
        });
        let status = (!self.new).then(|| win().map(|w| w.tunnel_manager.borrow().status(self.t.id))).flatten();
        let color = match &status {
            Some(TunnelStatus::Running) => p.ok,
            Some(TunnelStatus::Starting) => p.warn,
            Some(TunnelStatus::Failed(_)) => p.error,
            _ => p.dim,
        };
        let mut line = div().flex().items_center().justify_center().gap(px(10.)).py(px(8.));
        for (i, (name, host, port)) in nodes.into_iter().enumerate() {
            if i > 0 {
                line = line.child(div().text_color(color).child("→"));
            }
            line = line.child(
                super::super::style::card()
                    .flex()
                    .flex_col()
                    .items_center()
                    .px(px(14.))
                    .py(px(8.))
                    .gap(px(2.))
                    .child(icon(name, 16., p.fg))
                    .child(div().max_w(px(150.)).truncate().child(host))
                    .when(!port.is_empty(), |d| d.child(div().text_color(p.dim).child(port)))
                    .when(status.is_some(), |d| d.child(div().text_color(color).child("●"))),
            );
        }
        f.add(line);
        match status {
            Some(TunnelStatus::Running) => f.status(&i18n("Status: Running"), false),
            Some(TunnelStatus::Starting) => f.status(&i18n("Status: Starting"), false),
            Some(TunnelStatus::Failed(e)) => {
                let e: String = e.chars().take(200).collect();
                f.status(&format!("{}: {e}", i18n("Status: Failed")), true);
            }
            Some(TunnelStatus::Stopped) => f.status(&i18n("Status: Stopped"), false),
            None => {}
        }
    }
    fn first(&mut self, f: &mut Form) {
        let all = ssh_connections();
        if all.is_empty() {
            f.empty("server", "No SSH connections available", "Create an SSH connection first to set up a tunnel");
            if f.buttons(&[("New SSH Connection", Look::Suggested, true)]).is_some() {
                crate::ui::run_action("new-connection-advanced");
            }
            return;
        }
        if let Some(c) = all.iter().find(|c| !self.known.contains(&c.id)) {
            self.t.connection_id = c.id;
        }
        self.known = all.iter().map(|c| c.id).collect();
        f.group("General", "", |f| {
            f.entry("Tunnel Name", &mut self.t.name);
        });
        let name = |c: &Connection| match &c.username {
            Some(u) => format!("{} ({u}@{})", c.name, c.host),
            None => format!("{} ({})", c.name, c.host),
        };
        let choices: Vec<_> = all.iter().map(|c| (c.id, name(c))).collect();
        f.group("SSH Connection", "", |f| {
            f.pick("Connection", "", &mut self.t.connection_id, &choices);
        });
        let hosts = jump_hosts(Some(self.t.connection_id), self.jump.as_slice());
        f.group("Jump Host", "Override bastion/proxy host", |f| {
            f.pick("Jump Host", "", &mut self.jump, &hosts);
        });
        if f.buttons(&[("New SSH Connection", Look::Default, true)]).is_some() {
            crate::ui::run_action("new-connection-advanced");
        }
        self.diagram(f);
        let name_ok = (1..=128).contains(&self.t.name.trim().len());
        if f.footer_button("Next", Look::Suggested, name_ok && self.known.contains(&self.t.connection_id)) {
            self.step = 1;
        }
    }
    fn second(&mut self, f: &mut Form) {
        let mut gone = None;
        let add = f.group_with(
            "Port Forwards",
            "",
            (self.t.forwards.len() < MAX_FORWARDS).then_some(("plus", "Add port forwarding rule")),
            |f| {
                for (i, p) in self.t.forwards.iter_mut().enumerate() {
                    let bin = [("trash", "Remove this port forwarding rule")];
                    let arrow = if self.open.contains(&i) { "chevron-down" } else { "chevron-right" };
                    let hit = f.item(("forward", i), arrow, &p.display_summary(), "", &[], &bin, true);
                    if hit.button.is_some() {
                        gone = Some(i);
                    }
                    if hit.clicked && !self.open.remove(&i) {
                        self.open.insert(i);
                    }
                    if self.open.contains(&i) {
                        f.scope(("rule", i), |f| rule(f, p));
                    }
                }
            },
        );
        if let Some(i) = gone {
            self.t.forwards.remove(i);
            self.open = self.open.iter().filter(|o| **o != i).map(|o| if *o > i { o - 1 } else { *o }).collect();
        }
        if add {
            self.open.insert(self.t.forwards.len());
            self.t.forwards.push(PortForward {
                direction: PortForwardDirection::Local,
                local_port: 8080,
                remote_host: "localhost".into(),
                remote_port: 80,
            });
        }
        f.group("Options", "", |f| {
            f.switch("Auto-start on launch", "Start this tunnel when the application launches", &mut self.t.auto_start);
            f.switch(
                "Auto-reconnect on failure",
                "Automatically reconnect when the tunnel drops",
                &mut self.t.auto_reconnect,
            );
        });
        f.heading("Path Preview");
        self.diagram(f);
        if f.footer_button("Next", Look::Suggested, self.t.forwards.iter().all(valid)) {
            self.step = 2;
        }
    }
    fn review(&mut self, f: &mut Form) {
        f.heading("Tunnel Path");
        self.diagram(f);
        let c = connection(self.t.connection_id);
        let bastion = self.bastion();
        let yes = |on| i18n(if on { "Yes" } else { "No" });
        f.group("Summary", "", |f| {
            f.info("Name", self.t.name.trim());
            f.info("Connection", &c.as_ref().map_or_else(|| i18n("None"), label));
            if let Some(b) = &bastion {
                f.info("Jump Host", &format!("{} ({})", b.name, b.host));
            }
            let all: Vec<_> = self.t.forwards.iter().map(PortForward::display_summary).collect();
            f.info("Forwards", &if all.is_empty() { i18n("None") } else { all.join(", ") });
            f.info("Auto-start", &yes(self.t.auto_start));
            f.info("Auto-reconnect", &yes(self.t.auto_reconnect));
        });
        if let Some(c) = &c {
            let ProtocolConfig::Ssh(ssh) = &c.protocol_config else { return };
            let jump = bastion.map_or_else(
                || ssh.proxy_jump.clone(),
                |b| {
                    let at = format!("{}@{}", b.username.as_deref().unwrap_or("root"), b.host);
                    Some(if b.port == 22 { at } else { format!("{at}:{}", b.port) })
                },
            );
            let key = ssh.key_path.as_ref().map(|p| p.display().to_string());
            let command = build_tunnel_preview_command(&TunnelPreviewParams {
                host: &c.host,
                port: c.port,
                username: c.username.as_deref(),
                forwards: &self.t.forwards,
                proxy_jump: jump.as_deref(),
                identity_file: key.as_deref(),
            });
            if f.group_with("SSH Command", "", Some(("copy", "Copy SSH command to clipboard")), |f| {
                f.code(&command, 90.);
            }) {
                crate::ui::copy_text(command);
                ok("Copied");
            }
        }
        if self.t.forwards.is_empty() {
            f.text(i18n("No port forwarding rules configured"));
        }
        if f.footer_button(if self.new { "Create" } else { "Save" }, Look::Suggested, true) {
            self.save();
        }
    }
    fn save(&self) {
        let (t, new, saved) = (self.t.clone(), self.new, self.saved.clone());
        if !running(t.id) {
            return store(t, new, &saved);
        }
        let answers =
            vec![("cancel", i18n("Cancel"), Look::Default), ("save", i18n("Save Anyway"), Look::Suggested)];
        let body = i18n("This tunnel is currently running. Saving changes will not restart it automatically. You may need to stop and restart the tunnel for changes to take effect.");
        crate::ui::alert(&i18n("Tunnel is Running"), &body, answers, move |r| {
            if r == "save" {
                store(t.clone(), new, &saved);
                crate::ui::refresh();
            }
        });
    }
}
fn rule(f: &mut Form, p: &mut PortForward) {
    let kinds = [
        (PortForwardDirection::Local, i18n("Local (-L)")),
        (PortForwardDirection::Remote, i18n("Remote (-R)")),
        (PortForwardDirection::Dynamic, i18n("Dynamic (-D)")),
    ];
    f.pick("Direction", "", &mut p.direction, &kinds);
    let note = if p.local_port < 1024 { "Privileged port (requires elevated permissions)" } else { "" };
    f.number("Local Port", note, &mut p.local_port, (1, 65535), 1);
    if p.direction != PortForwardDirection::Dynamic {
        f.entry("Remote Host", &mut p.remote_host);
        if p.remote_host.trim().is_empty() {
            f.status(&i18n("Remote host is required"), true);
        }
        f.number("Remote Port", "", &mut p.remote_port, (1, 65535), 1);
    }
}
fn store(mut t: StandaloneTunnel, new: bool, saved: &Cell<bool>) {
    t.name = t.name.trim().to_string();
    for p in &mut t.forwards {
        p.remote_host = p.remote_host.trim().to_string();
    }
    let r = write(|s| {
        let all = &mut s.settings_mut().standalone_tunnels;
        if new {
            all.push(t);
        } else if let Some(old) = all.iter_mut().find(|o| o.id == t.id) {
            *old = t;
        }
        s.save_settings()
    });
    match r {
        Some(Err(e)) => fail(
            "Could Not Save Tunnel",
            &i18n_f("Saving the tunnel failed and your changes may be lost: {}", &[&e]),
        ),
        _ => saved.set(true),
    }
}
impl Dialog for Builder {
    fn size(&self) -> (f32, f32) {
        (560., 640.)
    }
    fn guarded(&self) -> bool {
        true
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(match self.step {
            0 => i18n(if self.new { "New Tunnel" } else { "Edit Tunnel" }),
            1 => i18n("Port Forwards"),
            _ => i18n("Review"),
        });
        if self.step > 0 && f.header_start_icon("chevron-left", "Back") {
            self.step -= 1;
        }
        let at = self.step;
        f.scope(("step", at), |f| match at {
            0 => self.first(f),
            1 => self.second(f),
            _ => self.review(f),
        });
        if at != self.step {
            crate::ui::refresh();
        }
        f.close |= self.saved.get();
    }
}
fn build(old: Option<StandaloneTunnel>) {
    let known: Vec<Uuid> = ssh_connections().iter().map(|c| c.id).collect();
    let new = old.is_none();
    let missing = old.as_ref().is_some_and(|t| !known.contains(&t.connection_id));
    let t = old.unwrap_or_else(|| StandaloneTunnel::new(String::new(), known.first().copied().unwrap_or_default()));
    let jump = connection(t.connection_id).and_then(|c| match c.protocol_config {
        ProtocolConfig::Ssh(c) => c.jump_host_id,
        _ => None,
    });
    crate::ui::open(Builder {
        jump,
        t,
        new,
        step: 0,
        known,
        open: HashSet::new(),
        saved: Rc::default(),
        _watch: (!new).then(Watch::new),
    });
    if missing {
        fail(
            "Connection Not Found",
            &i18n("The SSH connection referenced by this tunnel no longer exists. Select a different connection."),
        );
    }
}
