//! The Connection page of Settings: network, browser, SSH agent and clients.
use std::path::{Path, PathBuf};

use rustconn_core::config::AppSettings;
use rustconn_core::models::{Connection, ConnectionGroup};
use rustconn_core::protocol::{HostInfo, install_plan};
use rustconn_core::rdp_client::openh264_download as h264;
use rustconn_core::ssh_agent::{AgentKey, AgentStatus, SshAgentManager};
use uuid::Uuid;

use super::super::parts::*;
use super::super::{fail, win};
use crate::dialogs::settings::clients::{ClientInfo, detect_all_clients};
use crate::dialogs::settings::socket_validation_message;
use crate::gtk4::Widget;
use crate::i18n::{i18n, i18n_f};
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};

const START_PAGES: [(&str, &str); 3] = [
    ("Google", "https://www.google.com"),
    ("DuckDuckGo", "https://duckduckgo.com"),
    ("ifconfig.me (show exit IP)", "https://ifconfig.me"),
];
type Clients = (Vec<ClientInfo>, Vec<ClientInfo>, Vec<ClientInfo>);

pub struct ConnectionPage {
    jump_hosts: Vec<(Option<Uuid>, String)>,
    custom_page: bool,
    socket: Option<String>,
    status: Option<Result<AgentStatus, String>>,
    status_job: Job<Result<AgentStatus, String>>,
    files: Option<Result<Vec<PathBuf>, ()>>,
    files_job: Job<Result<Vec<PathBuf>, ()>>,
    reload: Slot<()>,
    clients: Option<Clients>,
    clients_job: Job<Clients>,
    host: HostInfo,
    codec: Job<Result<(), String>>,
    codec_start: Slot<()>,
    codec_error: String,
}
impl ConnectionPage {
    pub fn new(s: &AppSettings, connections: &[Connection], groups: &[ConnectionGroup]) -> Self {
        let keep: Vec<Uuid> = s.network.jump_host_id.into_iter().collect();
        let mut p = ConnectionPage {
            jump_hosts: jump_host_choices(connections, groups, &keep),
            custom_page: false,
            socket: SshAgentManager::from_env().socket_path().map(str::to_owned),
            status: None,
            status_job: Job::default(),
            files: None,
            files_job: Job::default(),
            reload: Slot::default(),
            clients: None,
            clients_job: Job::default(),
            host: HostInfo::detect(),
            codec: Job::default(),
            codec_start: Slot::default(),
            codec_error: String::new(),
        };
        p.refresh_agent();
        p.files_job.start(|| SshAgentManager::list_key_files().map_err(drop));
        p.clients_job.start(|| detect_all_clients(false));
        p
    }
    fn refresh_agent(&mut self) {
        self.status = None;
        let m = SshAgentManager::new(self.socket.clone());
        self.status_job.start(move || m.get_status().map_err(|e| e.to_string()));
    }
    pub fn draw(&mut self, f: &mut Form, s: &mut AppSettings) {
        if let Some(r) = self.status_job.done() {
            self.status = Some(r);
        }
        if let Some(r) = self.files_job.done() {
            self.files = Some(r);
        }
        if let Some(r) = self.clients_job.done() {
            self.clients = Some(r);
        }
        if self.reload.take().is_some() {
            self.refresh_agent();
        }
        f.group("Network", "Applied to connections that inherit their jump host", |f| {
            f.pick(
                "Global Jump Host",
                "Gateway, bastion or proxy host that every inheriting connection goes through",
                &mut s.network.jump_host_id,
                &self.jump_hosts,
            );
            f.opt_entry_hint(
                "Global ProxyJump",
                "OpenSSH syntax, for example user@bastion. Chained after the Global Jump Host when both are set",
                &mut s.network.proxy_jump,
                "",
            );
        });
        f.group("File Transfer", "", |f| {
            f.switch("SFTP via mc", "Open SFTP in Midnight Commander (local shell tab)", &mut s.terminal.sftp_use_mc);
        });
        self.browser(f, s);
        self.agent(f, s);
        self.programs(f);
        self.codecs(f);
    }
    fn browser(&mut self, f: &mut Form, s: &mut AppSettings) {
        let ui = &mut s.ui;
        f.group("Tunnelled Browser", "", |f| {
            f.switch(
                "Open tunnelled browser in the embedded browser",
                "‘Open Browser via Tunnel’ uses the in-app browser; turn off to launch an external Chromium browser in incognito mode instead",
                &mut ui.open_tunnelled_browser_in_embedded,
            );
            let known = START_PAGES.iter().position(|p| p.1 == ui.tunnel_browser_start_url.trim());
            let mut at = known.filter(|_| !self.custom_page).unwrap_or(START_PAGES.len());
            let mut names: Vec<_> = START_PAGES.iter().map(|p| i18n(p.0)).collect();
            names.push(i18n("Custom"));
            if f.combo("Tunnelled browser start page", "Fill in a common start page, or Custom to type your own", &mut at, &names) {
                self.custom_page = at == START_PAGES.len();
                if let Some(p) = START_PAGES.get(at) {
                    ui.tunnel_browser_start_url = p.1.to_string();
                }
            }
            if at == START_PAGES.len() {
                f.entry("Start page address", &mut ui.tunnel_browser_start_url);
            }
            f.entry_hint(
                "External browser command (tunnelled)",
                "Command or path to a Chromium-based browser for the external tunnelled browser (e.g. chromium, brave-browser). Leave empty to auto-detect.",
                &mut ui.tunnel_browser_command,
                "",
            );
        });
    }
    fn agent(&mut self, f: &mut Form, s: &mut AppSettings) {
        let running = matches!(&self.status, Some(Ok(a)) if a.running);
        f.group("Agent Status", "", |f| {
            let t = match &self.status {
                None => "Checking…",
                Some(Err(_)) => "Error",
                Some(Ok(_)) if running => "Running",
                Some(Ok(_)) => "Not running",
            };
            f.info("Status", &i18n(t));
            f.info("Socket", self.socket.as_deref().unwrap_or(&i18n("Not available")));
            if !running && f.enabled(self.status.is_some(), |f| f.row_button("Controls", "", "Start Agent")) {
                match SshAgentManager::start_agent() {
                    Ok(p) => {
                        self.socket = Some(p);
                        self.refresh_agent();
                    }
                    Err(e) => fail(&i18n("Could Not Start the SSH Agent"), &e.to_string()),
                }
            }
            if f.action("refresh-cw", "Refresh status", "") {
                self.refresh_agent();
            }
        });
        f.group("Custom Socket", "Used by every SSH, SFTP, tunnel and ssh-add launch. A connection's own socket takes precedence. Leave empty to use SSH_AUTH_SOCK.", |f| {
            f.opt_entry("Custom SSH Agent Socket Path", &mut s.ssh_agent_socket);
            let path = s.ssh_agent_socket.as_deref().unwrap_or_default();
            if let Some(m) = socket_validation_message(rustconn_core::sftp::validate_socket_path(path)) {
                f.status(&m, true);
            }
        });
        let mut remove = None;
        let mut add = false;
        f.group("Loaded Keys", "Keys currently loaded in the SSH agent", |f| {
            match &self.status {
                None => f.info("Loading keys…", ""),
                Some(Ok(a)) if a.running => {
                    if a.keys.is_empty() {
                        f.action("info", "No keys loaded", "Add keys using ssh-add or the button above");
                    }
                    for (i, k) in a.keys.iter().enumerate() {
                        let title = format!("{} ({} bits)", k.key_type, k.bits);
                        let mut sub = format!("SHA256:{}", k.fingerprint);
                        if !k.comment.is_empty() {
                            sub = format!("{} • {sub}", k.comment);
                        }
                        if f.item(i, "key-round", &title, &sub, &[], &[("trash-2", "Remove from agent")], false).button.is_some() {
                            remove = Some(k.clone());
                        }
                    }
                }
                _ => {
                    f.action("info", "Agent not running", "Start the agent to manage keys");
                }
            }
            add = f.row_button("Add SSH Key", "Load a private key (and its certificate, if present) from a file", "Add Key");
        });
        if let Some(k) = remove {
            self.remove(&k);
        }
        if add {
            f.choose_files("key", false, false);
        }
        if let Some(p) = f.chosen("key").and_then(|v| v.into_iter().next()) {
            self.ask_key(p);
        }
        let mut load = None;
        f.group("Available Key Files", "Key files found in ~/.ssh/", |f| match &self.files {
            None => f.info("Scanning ~/.ssh/…", ""),
            Some(Err(())) => f.info("Failed to scan ~/.ssh/ directory", ""),
            Some(Ok(v)) => {
                if v.is_empty() {
                    f.action("info", "No SSH key files found", "Generate keys with ssh-keygen");
                }
                for p in v {
                    let name = p.file_name().map_or_else(|| "Unknown".into(), |n| n.to_string_lossy().into_owned());
                    let hit = f.item(p, "key-round", &name, &p.display().to_string(), &[], &[("plus", "Load this key")], true);
                    if hit.clicked || hit.button.is_some() {
                        load = Some(p.clone());
                    }
                }
            }
        });
        if let Some(p) = load {
            self.ask_key(p);
        }
    }
    fn ask_key(&self, path: PathBuf) {
        crate::ui::open(AddKey {
            path,
            passphrase: String::new(),
            socket: self.socket.clone(),
            job: Job::default(),
            done: self.reload.clone(),
        });
    }
    fn remove(&mut self, k: &AgentKey) {
        let title = i18n("Could Not Remove the Key");
        let path = if k.comment.contains('/') {
            Some(PathBuf::from(&k.comment))
        } else {
            SshAgentManager::find_key_file_by_fingerprint(&k.fingerprint)
        };
        let Some(path) = path else {
            return fail(&title, &i18n("Could not find the key file for this entry, so it was not removed from the agent."));
        };
        match SshAgentManager::new(self.socket.clone()).remove_key(&path) {
            Ok(()) => self.refresh_agent(),
            Err(e) => fail(&title, &i18n_f("ssh-add could not remove the key: {}", &[&e.to_string()])),
        }
    }
    fn programs(&mut self, f: &mut Form) {
        let host = self.host;
        let mut again = false;
        let list = |f: &mut Form, all: Option<&Vec<ClientInfo>>| match all {
            None => f.info("Checking…", ""),
            Some(v) => {
                for c in v {
                    client_row(f, c, host);
                }
            }
        };
        let c = self.clients.as_ref();
        if f.group_with("Core Clients", "Essential connection clients", Some(("refresh-cw", "Refresh client detection")), |f| {
            list(f, c.map(|c| &c.0));
        }) {
            again = true;
        }
        f.scope("zt", |f| {
            f.group("Zero Trust Clients", "Cloud provider CLI tools", |f| list(f, c.map(|c| &c.1)));
        });
        f.scope("k8s", |f| {
            f.group("Container Orchestration", "Kubernetes CLI tools", |f| list(f, c.map(|c| &c.2)));
        });
        if again && !self.clients_job.busy {
            self.clients = None;
            self.clients_job.start(|| detect_all_clients(true));
        }
    }
    fn codecs(&mut self, f: &mut Form) {
        if self.codec_start.take().is_some() {
            self.codec_error.clear();
            self.codec.start(|| {
                crate::async_utils::with_runtime(|rt| rt.block_on(h264::download_openh264(true)))
                    .map_err(|e| e.to_string())?
                    .map(drop)
                    .map_err(|e| e.to_string())
            });
        }
        match self.codec.done() {
            Some(Ok(())) => h264::invalidate_loader_cache(),
            Some(Err(e)) => self.codec_error = i18n_f("Download failed: {}", &[&e]),
            None => {}
        }
        f.group("Media Codecs", "OpenH264 Video Codec provided by Cisco Systems, Inc. — optional H.264 decoder for RDP graphics (GFX) sessions.", |f| {
            let mut on = super::read(|s| s.settings().connection.use_openh264).unwrap_or(false);
            if f.switch("Use OpenH264", "Decode H.264 in RDP GFX sessions with the Cisco codec when it is installed.", &mut on)
                && let Some(w) = win()
            {
                crate::ui::actions::change_settings(&w, |s| s.connection.use_openh264 = on);
                h264::set_openh264_enabled(on);
            }
            let there = h264::cached_openh264_path().is_some();
            let about = i18n("Enables H.264 in RDP graphics (GFX) sessions. Fetched on demand from openh264.org under Cisco's binary licence.");
            let sub = if self.codec_error.is_empty() { about } else { self.codec_error.clone() };
            let label = if self.codec.busy {
                "Downloading…"
            } else if there {
                "Remove"
            } else {
                "Download"
            };
            if f.enabled(!self.codec.busy, |f| f.row_button("H.264 codec (Cisco OpenH264)", &sub, label)) {
                if there {
                    match h264::remove_openh264() {
                        Ok(_) => h264::invalidate_loader_cache(),
                        Err(e) => self.codec_error = format!("{}: {e}", i18n("Remove failed")),
                    }
                } else {
                    self.ask_codec();
                }
            }
        });
    }
    fn ask_codec(&self) {
        let url = h264::download_url().unwrap_or_default();
        let to = h264::cache_path().map(|p| p.display().to_string()).unwrap_or_default();
        let start = self.codec_start.clone();
        crate::ui::alert(
            &i18n("Download H.264 codec?"),
            &i18n_f(
                "This downloads the OpenH264 Video Codec provided by Cisco Systems, Inc. from:\n{}\n\nand installs it to:\n{}\n\nCisco — not RustConn — provides this binary and holds the MPEG-LA patent licence for it. By downloading you accept Cisco's binary licence:\n{}\n\nDownload it?",
                &[&url, &to, "https://www.openh264.org/BINARY_LICENSE.txt"],
            ),
            vec![("cancel", i18n("Cancel"), Look::Default), ("download", i18n("Download"), Look::Suggested)],
            move |r| {
                if r == "download" {
                    start.put(());
                }
            },
        );
    }
}
fn client_row(f: &mut Form, c: &ClientInfo, host: HostInfo) {
    let place = c.path.clone().unwrap_or_else(|| c.name.clone());
    let sub = if c.installed {
        place
    } else if c.has_embedded {
        i18n_f("Using embedded {} (external not found)", &[c.embedded_name.as_deref().unwrap_or("client")])
    } else if !c.install_hint.is_empty() {
        c.install_hint.translated()
    } else {
        i18n("Not installed")
    };
    let mut marks = vec![];
    if c.installed {
        marks.extend(c.version.clone());
        if let Some(p) = &c.path {
            let own = rustconn_core::cli_download::is_managed_path(Path::new(p));
            marks.push(i18n(if own { "RustConn" } else { "System" }));
        }
    } else if c.has_embedded {
        marks.push(i18n("Embedded"));
    }
    let id = c.component_id.filter(|id| !c.installed && !c.has_embedded && install_plan(id, &host).is_some());
    let install = format!("{}…", i18n("Install"));
    let buttons = [("download", install.as_str())];
    let buttons = if id.is_some() { &buttons[..] } else { &[] };
    let icon = if c.installed || c.has_embedded { "circle-check" } else { "circle-x" };
    if f.item(&c.title, icon, &i18n(&c.title), &sub, &marks, buttons, false).button.is_some()
        && let Some(id) = id
    {
        if install_plan(id, &host).is_some_and(|p| p.in_app_download) {
            super::super::components::open();
        } else {
            crate::dialogs::present_missing_client(&Widget, id);
        }
    }
}

struct AddKey {
    path: PathBuf,
    passphrase: String,
    socket: Option<String>,
    job: Job<Result<(), String>>,
    done: Slot<()>,
}
impl Dialog for AddKey {
    fn size(&self) -> (f32, f32) {
        (400., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        let name = self.path.file_name().map_or("key".into(), |n| n.to_string_lossy().into_owned());
        f.title(i18n_f("Add Key: {}", &[&name]));
        f.cancel_button();
        if let Some(r) = self.job.done() {
            f.close = true;
            match r {
                Ok(()) => self.done.put(()),
                Err(e) => fail(&i18n("Could Not Add Key"), &i18n_f("The key could not be added: {}", &[&e])),
            }
            return;
        }
        f.text(i18n("Enter passphrase (leave empty if key has no passphrase)"));
        let mut go = false;
        f.group("", "", |f| go = f.password_enter("Passphrase (optional)", &mut self.passphrase));
        go |= f.header_end("Add Key", !self.job.busy);
        if go && !self.job.busy {
            let (path, socket) = (self.path.clone(), self.socket.clone());
            let pass = (!self.passphrase.is_empty()).then(|| secrecy::SecretString::from(self.passphrase.clone()));
            self.job.start(move || {
                SshAgentManager::new(socket).add_key(&path, pass.as_ref()).map_err(|e| e.to_string())
            });
        }
    }
}
