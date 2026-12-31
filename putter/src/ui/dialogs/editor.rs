//! The connection editor: "New Connection (Advanced)" and "Edit Connection".
use std::path::PathBuf;

use gpui_kit::Keystroke;
use rustconn_core::config::SecretSettings;
use rustconn_core::models::*;
use rustconn_core::variables::Variable;
use secrecy::{ExposeSecret, SecretString};
use uuid::Uuid;

use super::parts::*;
use super::{fail, read, win};
use crate::alert;
use crate::gtk4::Widget;
use crate::i18n::{i18n, i18n_f};
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};

#[path = "editor_protocols.rs"]
mod protocols;
#[path = "editor_save.rs"]
pub mod save;
#[path = "editor_tabs.rs"]
pub mod tabs;
use protocols::Protocols;

/// The protocols in the order of the choice.
pub const ORDER: [(ProtocolType, &str); 12] = [
    (ProtocolType::Ssh, "SSH"),
    (ProtocolType::Rdp, "RDP"),
    (ProtocolType::Vnc, "VNC"),
    (ProtocolType::Spice, "SPICE"),
    (ProtocolType::ZeroTrust, "Zero Trust"),
    (ProtocolType::Telnet, "Telnet"),
    (ProtocolType::Serial, "Serial"),
    (ProtocolType::Sftp, "SFTP"),
    (ProtocolType::Kubernetes, "Kubernetes"),
    (ProtocolType::Mosh, "MOSH"),
    (ProtocolType::Web, "Web"),
    (ProtocolType::WinRm, "WinRM"),
];
pub fn default_port(p: ProtocolType) -> u16 {
    match p {
        ProtocolType::Rdp => 3389,
        ProtocolType::Vnc | ProtocolType::Spice => 5900,
        ProtocolType::ZeroTrust | ProtocolType::Serial | ProtocolType::Kubernetes => 0,
        ProtocolType::Telnet => 23,
        ProtocolType::WinRm => 5985,
        _ => 22,
    }
}
fn port_description(port: u16) -> String {
    let name = match port {
        22 => "SSH",
        23 => "Telnet",
        25 => "SMTP",
        53 => "DNS",
        80 => "HTTP",
        110 => "POP3",
        143 => "IMAP",
        443 => "HTTPS",
        445 => "SMB",
        993 => "IMAPS",
        995 => "POP3S",
        3306 => "MySQL",
        3389 => "RDP",
        5432 => "PostgreSQL",
        5900..=5909 => "VNC",
        5985 => "WinRM HTTP",
        5986 => "WinRM HTTPS",
        6379 => "Redis",
        8080 => "HTTP Alt",
        8443 => "HTTPS Alt",
        27017 => "MongoDB",
        _ => "",
    };
    let range = i18n(match port {
        0..=1023 => "Well-Known",
        1024..=49151 => "Registered",
        _ => "Dynamic",
    });
    if name.is_empty() { range } else { format!("{name}, {range}") }
}

const PROMPT: usize = 0;
const VAULT: usize = 1;
const VARIABLE: usize = 2;
const NONE: usize = 4;
const SCRIPT: usize = 5;

type VaultLookup = (bool, String, Result<Option<Credentials>, String>);

pub struct Editor {
    heading: String,
    /// Set when a template is made or changed instead of a connection.
    template: Option<Box<ConnectionTemplate>>,
    /// The connection as it is saved, when one is edited.
    old: Option<Connection>,
    c: Connection,
    p: Protocols,
    /// Managed by cloud sync: only local fields can change.
    managed: bool,
    tab: usize,
    searching: bool,
    query: String,
    groups: Vec<ConnectionGroup>,
    group_names: Vec<(Option<Uuid>, String)>,
    // General
    username: String,
    domain: String,
    tags: String,
    description: String,
    icon: String,
    source: usize,
    password: String,
    saved: Option<String>,
    checked: Job<Result<Option<bool>, String>>,
    lookup: Job<VaultLookup>,
    backend: BackendPicker,
    entry: VaultRow,
    variable: String,
    script: String,
    script_test: Job<Result<String, String>>,
    test: Job<rustconn_core::testing::TestResult>,
    key_path: Slot<PathBuf>,
    from_vault: Slot<rustconn_core::secret::VaultEntrySummary>,
    from_vault_settings: Option<SecretSettings>,
    hint: Job<(rustconn_core::secret::VaultEntrySummary, rustconn_core::secret::ConnectionHint, Option<String>)>,
    add_jump: usize,
    t: tabs::Tabs,
}

impl Editor {
    fn new(heading: &str, c: Connection, old: Option<Connection>) -> Self {
        let mut groups = read(|s| s.list_groups_owned()).unwrap_or_default();
        groups.sort_by_key(|g| g.name.to_lowercase());
        let (source, variable, script) = match &c.password_source {
            PasswordSource::Prompt => (PROMPT, String::new(), String::new()),
            PasswordSource::Vault => (VAULT, String::new(), String::new()),
            PasswordSource::Variable(v) => (VARIABLE, v.clone(), String::new()),
            PasswordSource::Inherit => (3, String::new(), String::new()),
            PasswordSource::None => (NONE, String::new(), String::new()),
            PasswordSource::Script(s) => (SCRIPT, String::new(), s.clone()),
        };
        let mut e = Editor {
            heading: heading.to_string(),
            template: None,
            p: Protocols::new(&c),
            managed: false,
            tab: 0,
            searching: false,
            query: String::new(),
            group_names: group_choices(&groups),
            groups,
            username: c.username.clone().unwrap_or_default(),
            domain: c.domain.clone().unwrap_or_default(),
            tags: c.tags.iter().filter(|t| !t.starts_with("desc:")).cloned().collect::<Vec<_>>().join(", "),
            description: c.description.clone().unwrap_or_default(),
            icon: c.icon.clone().unwrap_or_default(),
            source,
            password: String::new(),
            saved: None,
            checked: Job::default(),
            lookup: Job::default(),
            backend: BackendPicker::new(c.secret_backend, c.secret_backend_off, c.kdbx_path_override.clone()),
            entry: VaultRow::new(c.vault_entry.clone(), c.vault_entry_off),
            variable,
            script,
            script_test: Job::default(),
            test: Job::default(),
            key_path: Slot::default(),
            from_vault: Slot::default(),
            from_vault_settings: None,
            hint: Job::default(),
            add_jump: 0,
            t: tabs::Tabs::new(&c),
            old,
            c,
        };
        if e.source == VAULT && e.old.is_some() {
            e.check_saved();
        }
        e
    }
    fn proto(&self) -> ProtocolType {
        self.c.protocol
    }
    fn group(&self) -> Option<&ConnectionGroup> {
        let id = self.c.group_id?;
        self.groups.iter().find(|g| g.id == id)
    }
    fn effective(&self) -> SecretSettings {
        let all = read(|s| s.settings().secrets.clone()).unwrap_or_default();
        self.backend.effective(&all, &self.groups, self.c.group_id)
    }
    fn custom_zt(&self) -> bool {
        self.proto() == ProtocolType::ZeroTrust && self.p.is_generic()
    }
    fn uses_password(&self) -> bool {
        use ProtocolType::*;
        self.custom_zt() || matches!(self.proto(), Ssh | Sftp | Rdp | Vnc | Spice | Web | Telnet | WinRm)
    }
    fn set_protocol(&mut self, p: ProtocolType) {
        if [0, 22, 23, 3389, 5900, 5985].contains(&self.c.port) {
            self.c.port = default_port(p);
        }
        self.c.protocol = p;
        self.saved = None;
    }
    fn label(settings: &SecretSettings) -> String {
        crate::state::backend_display_name(crate::state::select_backend_for_load(settings))
    }
    fn keys(&self, settings: &SecretSettings) -> (String, String, String) {
        let suffix = self.proto().as_str();
        let backend = crate::state::select_backend_for_load(settings);
        let base = if self.c.name.trim().is_empty() { &self.c.host } else { &self.c.name };
        let path = self
            .c
            .group_id
            .map(|g| rustconn_core::secret::KeePassHierarchy::resolve_group_path(g, &self.groups))
            .unwrap_or_default();
        let hierarchical = if path.is_empty() {
            format!("{base} ({suffix})")
        } else {
            format!("{}/{base} ({suffix})", path.join("/"))
        };
        (
            hierarchical,
            crate::state::generate_store_key_for_connection(
                &self.c.name,
                &self.c.host,
                suffix,
                backend,
                self.c.group_id,
                &self.groups,
            ),
            crate::state::generate_store_key(&self.c.name, &self.c.host, suffix, backend),
        )
    }
    fn check_saved(&mut self) {
        let settings = self.effective();
        let (_, key, legacy) = self.keys(&settings);
        self.checked.start(move || crate::state::saved_password_state(&settings, &key, &legacy));
    }
    fn show_saved(&mut self, saved: bool) {
        let label = Self::label(&self.effective());
        self.saved = Some(if saved {
            i18n_f("Saved in {}", &[&label])
        } else {
            i18n_f("None saved in {}", &[&label])
        });
    }
    /// Reads the password from the vault, to show it or only to test.
    fn look_up(&mut self, test: bool) {
        let (heading, what) = if test {
            ("Cannot Test", "Enter a connection name or host first.")
        } else {
            ("Cannot Load Password", "Enter a connection name or host first.")
        };
        if self.c.name.trim().is_empty() && self.c.host.trim().is_empty() {
            fail(heading, &i18n(what));
            return;
        }
        if !test && self.fill_from_cache() {
            return;
        }
        let settings = self.effective();
        let (path_key, key, legacy) = self.keys(&settings);
        let (name, host) = (self.c.name.clone(), self.c.host.clone());
        let entry = self.entry.entry.clone().filter(|_| self.entry.on);
        let keepass = settings.kdbx_enabled && is_keepass(&settings);
        if keepass && settings.kdbx_path.is_none() {
            fail("Vault Not Configured", &i18n("Configure a secret backend in Settings → Secrets."));
            return;
        }
        self.lookup.start(move || {
            if let Some(e) = entry {
                let r = crate::vault_ops::retrieve_vault_entry(&settings, &e.id);
                return (test, e.name, r);
            }
            if keepass && let Some(db) = &settings.kdbx_path {
                let r = rustconn_core::secret::KeePassStatus::get_password_from_kdbx_scoped_then_root(
                    db,
                    settings.kdbx_password.as_ref(),
                    settings.kdbx_key_file.as_deref(),
                    &path_key,
                    &[host.as_str(), name.as_str()],
                    settings.kdbx_root_search,
                    settings.kdbx_yubikey_slot.as_deref(),
                )
                .map(|p| p.map(|p| Credentials { username: None, password: Some(p), domain: None }))
                .map_err(|e| e.to_string());
                return (test, path_key, r);
            }
            let r = crate::state::retrieve_with_legacy_key(&settings, &key, &legacy, &name, &host);
            (test, key, r)
        });
    }
    fn matches_saved(&self) -> Option<&Connection> {
        let s = self.old.as_ref()?;
        (s.password_source == PasswordSource::Vault
            && !self.entry.on
            && s.chosen_vault_entry().is_none()
            && s.secret_backend.filter(|_| !s.secret_backend_off) == self.backend.selected()
            && s.kdbx_path_override == self.backend.database(&self.groups, self.c.group_id)
            && s.name == self.c.name
            && s.host == self.c.host
            && s.protocol == self.c.protocol
            && s.group_id == self.c.group_id
            && s.username.as_deref().unwrap_or_default() == self.username
            && s.domain.as_deref().unwrap_or_default() == self.domain)
            .then_some(s)
    }
    fn fill_from_cache(&mut self) -> bool {
        let Some(id) = self.matches_saved().map(|c| c.id) else {
            return false;
        };
        let Some(c) = read(|s| s.get_cached_credentials(id)).flatten() else {
            return false;
        };
        if c.password.expose_secret().is_empty() {
            return false;
        }
        self.password = c.password.expose_secret().to_string();
        self.take_identity(Some(&c.username), Some(&c.domain));
        true
    }
    fn take_identity(&mut self, user: Option<&str>, domain: Option<&str>) {
        let id = rustconn_core::secret::merge_vault_identity(Some(&self.username), Some(&self.domain), user, domain);
        if let Some(u) = id.username {
            self.username = u;
        }
        if let Some(d) = id.domain {
            self.domain = d;
        }
    }
    fn looked_up(&mut self, (test, key, r): VaultLookup) {
        let found = r.as_ref().ok().map(|c| c.as_ref().is_some_and(|c| c.expose_password().is_some()));
        if let Some(found) = found {
            self.show_saved(found);
        }
        if test {
            let (good, text) = match &r {
                Ok(Some(_)) if found == Some(true) => (true, "Password found in vault.\nLookup key: {}"),
                Ok(Some(_)) => (false, "Entry found but contains no password.\nLookup key: {}"),
                Ok(None) => (false, "No entry found in vault.\nLookup key: {}"),
                Err(_) => (false, "Backend error. Check your vault configuration.\nLookup key: {}"),
            };
            if good {
                alert::show_success(&Widget, &i18n("Credential Test Passed"), &i18n_f(text, &[&key]));
            } else {
                fail("Credential Test Failed", &i18n_f(text, &[&key]));
            }
            return;
        }
        match r {
            Ok(Some(c)) if found == Some(true) => {
                self.password = c.expose_password().unwrap_or_default().to_string();
                let target = self.matches_saved().map(|s| (s.id, s.protocol));
                self.take_identity(c.username.as_deref(), c.domain.as_deref());
                if let (Some((id, protocol)), Some(w)) = (target, win()) {
                    crate::state::cache_resolved_credentials(
                        &w.state,
                        id,
                        protocol,
                        &Credentials {
                            username: some_text(&self.username),
                            password: c.password.clone(),
                            domain: some_text(&self.domain),
                        },
                    );
                }
            }
            Ok(_) => fail("Password Not Found", &i18n("No password found in vault for this connection.")),
            Err(_) => fail("Failed to Load Password", &i18n("Could not load password from vault.")),
        }
    }
    fn start_test(&mut self) {
        if self.proto() == ProtocolType::ZeroTrust {
            alert::show_alert(
                &Widget,
                &i18n("Zero Trust Connection Test"),
                &i18n("Zero Trust connections require provider-specific authentication.\n\nTo test the connection:\n1. Save the connection first\n2. Use the Connect button to initiate the connection\n3. The provider CLI will handle authentication"),
            );
            return;
        }
        if self.c.name.trim().is_empty() || self.c.host.trim().is_empty() {
            fail("Connection Test Failed", &i18n("Fill in the required fields (name and host)"));
            return;
        }
        let mut c = Connection::new(
            self.c.name.trim().into(),
            self.c.host.trim().into(),
            self.c.port,
            protocols::plain_config(self.proto()),
        );
        c.id = self.c.id;
        self.test.start(move || {
            let tester = rustconn_core::testing::ConnectionTester::new();
            let limit = std::time::Duration::from_secs(15);
            let r = crate::async_utils::with_runtime(|rt| {
                rt.block_on(async { tokio::time::timeout(limit, tester.test_connection(&c)).await })
            });
            match r {
                Ok(Ok(r)) => r,
                Ok(Err(_)) => rustconn_core::testing::TestResult::failure(c.id, c.name, i18n("Test timed out")),
                Err(e) => rustconn_core::testing::TestResult::failure(c.id, c.name, format!("Runtime error: {e}")),
            }
        });
    }
    fn poll(&mut self) {
        if let Some(r) = self.test.done() {
            if r.is_success() {
                let ms = r.latency_ms.unwrap_or(0).to_string();
                alert::show_success(
                    &Widget,
                    &i18n("Connection Test Successful"),
                    &i18n_f("Connection successful. Latency: {} ms", &[&ms]),
                );
            } else if r.is_skipped() {
                alert::show_alert(&Widget, &i18n("Skipped"), r.skip_reason().unwrap_or_default());
            } else {
                let e = r.error.unwrap_or_else(|| {
                    i18n("The test failed without a specific error. Check the host address and port, then try again.")
                });
                fail("Connection Test Failed", &e);
            }
        }
        if let Some(Ok(Some(saved))) = self.checked.done() {
            self.show_saved(saved);
        }
        if let Some(r) = self.lookup.done() {
            self.looked_up(r);
        }
        if let Some(r) = self.script_test.done() {
            match r {
                Ok(t) => alert::show_success(
                    &Widget,
                    &i18n("Script Test Successful"),
                    &format!("{}: {t}", i18n("Output")),
                ),
                Err(e) => fail("Script Test Failed", &e),
            }
        }
        if let Some(p) = self.key_path.take() {
            self.p.use_key(p);
        }
        if let (Some(e), Some(settings)) = (self.from_vault.take(), self.from_vault_settings.take()) {
            self.hint.start(move || {
                let details = crate::vault_ops::vault_entry_details(&settings, &e).unwrap_or_else(|_| e.details());
                let hint = rustconn_core::secret::ConnectionHint::new(&e, &details);
                (e, hint, details.url)
            });
        }
        if let Some((e, h, url)) = self.hint.done() {
            if !h.name.is_empty() {
                self.c.name = h.name;
            }
            if let Some(p) = h.protocol {
                self.set_protocol(p);
            }
            if h.protocol == Some(ProtocolType::Web) {
                if let Some(u) = url.as_deref().and_then(some_text) {
                    self.c.host = u;
                }
            } else if let Some(host) = h.host {
                self.c.host = host;
                self.c.port = h.port.unwrap_or(self.c.port);
            }
            if let Some(u) = h.username {
                self.username = u;
            }
            self.source = VAULT;
            self.entry = VaultRow::new(Some(VaultEntryRef { id: e.id, name: e.name }), false);
        }
    }

    // ---- Basic ------------------------------------------------------------------------

    fn basic(&mut self, f: &mut Form) {
        use ProtocolType::*;
        let open = !self.managed;
        f.group("Identity", "", |f| {
            f.enabled(open, |f| {
                f.entry_hint("Name", "", &mut self.c.name, &i18n("Connection name"));
                let sub = match rustconn_core::dialog_utils::validate_icon(self.icon.trim()) {
                    Ok(()) => String::new(),
                    Err(e) => i18n(&e.to_string()),
                };
                f.icon_field("Icon (Optional)", &sub, &mut self.icon, &i18n("Emoji or icon name"));
                let mut at = ORDER.iter().position(|o| o.0 == self.c.protocol).unwrap_or(0);
                if f.combo("Protocol", "", &mut at, &ORDER.map(|o| i18n(o.1))) {
                    self.set_protocol(ORDER[at].0);
                }
            });
        });
        let p = self.proto();
        let network = !(p == ZeroTrust && !self.custom_zt() || matches!(p, Serial | Kubernetes));
        let jump = self.p.jump_host(p);
        f.group("Connection", "", |f| {
            let mut touched = false;
            f.enabled(open, |f| {
                if network || p == Web {
                    let (title, hint) =
                        if p == Web { ("URL", "https://example.com") } else { ("Host", "hostname or IP") };
                    touched |= f.entry_hint(title, "", &mut self.c.host, &i18n(hint));
                }
                if network && p != Web {
                    let d = port_description(self.c.port);
                    f.number("Port", &d, &mut self.c.port, (0, 65535), 1);
                }
            });
            if touched {
                self.saved = None;
            }
            let mut direct = usize::from(self.c.network_mode == NetworkMode::Direct);
            f.combo(
                "Network Mode",
                "Direct ignores a jump host inherited from a group or globally",
                &mut direct,
                &["Inherit", "Direct"].map(i18n),
            );
            self.c.network_mode = if direct == 1 { NetworkMode::Direct } else { NetworkMode::Inherit };
            if p == Ssh {
                f.switch(
                    "Offer as Jump Host",
                    "List this connection when choosing a jump host for other connections",
                    &mut self.c.offer_as_jump_host,
                );
            }
            environment(f, "Inherit takes the environment of the group", &mut self.c.environment);
            if jump.is_some() {
                fallbacks(f, self.old.as_ref().map(|c| c.id), &mut self.c.fallback_jump_host_ids, &mut self.add_jump);
            }
        });
        if network || self.uses_password() {
            f.group("Authentication", "", |f| self.authentication(f, network, open));
        }
        f.group("Organization", "", |f| {
            f.enabled(open, |f| {
                f.entry_hint("Tags", "", &mut self.tags, &i18n("tag1, tag2, ..."));
                let mut at =
                    self.group_names.iter().position(|g| g.0 == self.c.group_id).unwrap_or(0);
                let names: Vec<&str> = self.group_names.iter().map(|g| g.1.as_str()).collect();
                if f.combo("Group", "", &mut at, &names) {
                    self.c.group_id = self.group_names[at].0;
                    self.saved = None;
                    if let Some(g) = self.group().cloned() {
                        if self.username.is_empty() {
                            self.username = g.username.unwrap_or_default();
                        }
                        if self.domain.is_empty() {
                            self.domain = g.domain.unwrap_or_default();
                        }
                    }
                }
                f.area("Description", &mut self.description, 3);
            });
        });
    }
    fn authentication(&mut self, f: &mut Form, network: bool, open: bool) {
        let group = self.group().map(|g| (g.username.clone(), g.domain.clone()));
        let p = self.proto();
        let load = |f: &mut Form, domain: bool, value: &mut String| {
            let Some(g) = &group else { return };
            let (label, v, done, text, none, why) = if domain {
                ("Load domain from group", &g.1, "Domain Loaded", "Domain loaded from group", "No Domain", "Group has no domain defined")
            } else {
                ("Load username from group", &g.0, "Username Loaded", "Username loaded from group", "No Username", "Group has no username defined")
            };
            if f.row_button(label, "", "Load") {
                match v.as_ref().filter(|v| !v.is_empty()) {
                    Some(v) => {
                        value.clone_from(v);
                        alert::show_alert(&Widget, &i18n(done), &i18n(text));
                    }
                    None => alert::show_alert(&Widget, &i18n(none), &i18n(why)),
                }
            }
        };
        if network {
            let me = i18n_f("(default: {})", &[&std::env::var("USER").unwrap_or_default()]);
            f.enabled(open, |f| {
                f.entry_hint("Username", "", &mut self.username, &me);
                load(f, false, &mut self.username);
                if matches!(p, ProtocolType::Rdp | ProtocolType::WinRm) {
                    f.entry_hint(
                        "Domain",
                        "Windows authentication",
                        &mut self.domain,
                        &i18n("Optional (e.g., WORKGROUP)"),
                    );
                    load(f, true, &mut self.domain);
                }
            });
        }
        if !self.uses_password() {
            return;
        }
        let sources = ["Prompt", "Vault", "Variable", "Inherit", "None", "Script"].map(i18n);
        let saved = self.saved.clone().filter(|_| self.source == VAULT).unwrap_or_default();
        if f.combo("Password Source", &saved, &mut self.source, &sources) {
            self.saved = None;
        }
        match self.source {
            VAULT => {
                if self.backend.draw(f, &self.groups, self.c.group_id) {
                    self.entry.entry = None;
                    self.saved = None;
                }
                let settings = self.effective();
                if let Some(e) = self.entry.draw(f, &settings) {
                    self.password.clear();
                    if self.username.trim().is_empty() {
                        self.username = e.username.unwrap_or_default();
                    }
                }
                if !self.entry.on {
                    f.password("Password", &mut self.password);
                }
                let busy = self.lookup.busy;
                f.enabled(!busy, |f| {
                    if !self.entry.on && f.row_button("Load credentials from vault", "", "Load") {
                        self.look_up(false);
                    }
                    if f.row_button("Test credential resolution", "", "Test") {
                        self.look_up(true);
                    }
                });
            }
            VARIABLE => {
                let mut names: Vec<String> = read(|s| {
                    let v = &s.settings().global_variables;
                    v.iter().filter(|v| v.is_secret).map(|v: &Variable| v.name.clone()).collect()
                })
                .unwrap_or_default();
                if !self.variable.is_empty() && !names.contains(&self.variable) {
                    names.push(self.variable.clone());
                }
                if names.is_empty() {
                    f.info("Variable", &i18n("(no secret variables)"));
                } else {
                    let mut at = names.iter().position(|n| *n == self.variable).unwrap_or(0);
                    f.combo("Variable", "Create secret variables in Tools → Variables", &mut at, &names);
                    self.variable = names.swap_remove(at);
                }
                if f.row_button("Manage Variables", "", "Open") {
                    super::variables::manage();
                }
            }
            SCRIPT => {
                f.entry_hint(
                    "Command",
                    "",
                    &mut self.script,
                    &i18n("e.g. vault kv get -field=password secret/myapp"),
                );
                let busy = self.script_test.busy;
                f.enabled(!busy, |f| {
                    if f.row_button("Test the script", "", "Test") {
                        self.test_script();
                    }
                });
            }
            _ => {}
        }
    }
    fn test_script(&mut self) {
        let args = match shell_words::split(self.script.trim()) {
            Ok(a) if !a.is_empty() => a,
            Ok(_) => return fail("Script Test Failed", &i18n("Script command is empty")),
            Err(e) => return fail("Script Test Failed", &e.to_string()),
        };
        self.script_test.start(move || {
            crate::async_utils::with_runtime(|rt| {
                rt.block_on(async {
                    let mut cmd = tokio::process::Command::new(&args[0]);
                    cmd.args(&args[1..]).stdin(std::process::Stdio::null()).kill_on_drop(true);
                    match tokio::time::timeout(std::time::Duration::from_secs(30), cmd.output()).await {
                        Err(_) => Err(i18n("Script timed out after 30 seconds")),
                        Ok(Err(e)) => Err(e.to_string()),
                        Ok(Ok(o)) if o.status.success() => {
                            let n = String::from_utf8_lossy(&o.stdout).trim().chars().count();
                            Ok(if n == 0 { i18n("(empty output)") } else { "●".repeat(n.min(40)) })
                        }
                        Ok(Ok(o)) => {
                            let e: String = String::from_utf8_lossy(&o.stderr).trim().chars().take(120).collect();
                            let code = o.status.code().map(|c| format!(" (exit {c})")).unwrap_or_default();
                            Err(if e.is_empty() { i18n("Command failed") + &code } else { e + &code })
                        }
                    }
                })
            })
            .and_then(|r| r)
        });
    }
}

const TABS: [(&str, &str); 6] = [
    ("file-text", "Basic"),
    ("cable", "Protocol"),
    ("table", "Data"),
    ("scroll-text", "Logging"),
    ("play", "Automation"),
    ("settings", "Advanced"),
];

impl Dialog for Editor {
    fn guarded(&self) -> bool {
        true
    }
    fn size(&self) -> (f32, f32) {
        (640., 720.)
    }
    fn key(&mut self, k: &Keystroke) -> bool {
        if k.modifiers.control && k.key == "f" {
            self.searching = !self.searching;
            self.query.clear();
            return true;
        }
        if k.modifiers.control && k.key == "s" {
            self.save();
            return true;
        }
        false
    }
    fn draw(&mut self, f: &mut Form) {
        self.poll();
        f.title(i18n(&self.heading));
        if self.t.saved {
            f.close = true;
            return;
        }
        f.cancel_button();
        if self.template.is_some() {
            return self.draw_template(f);
        }
        if f.header_start_icon("search", "Search Settings (Ctrl+F)") {
            self.searching = !self.searching;
            self.query.clear();
        }
        let label = if self.test.busy { "Testing…" } else { "Test" };
        if f.header_end(label, !self.test.busy) {
            self.start_test();
        }
        if f.header_end("Save", true) {
            self.save();
            if self.t.saved {
                f.close = true;
            }
        }
        if self.searching {
            f.search("Search settings", &mut self.query);
        }
        if self.searching && !self.query.trim().is_empty() {
            f.filter = self.query.trim().to_string();
            for i in 0..TABS.len() {
                f.scope(("tab", i), |f| self.page(f, i));
            }
            f.filter = String::new();
            return;
        }
        f.tabs(&mut self.tab, &TABS);
        let at = self.tab;
        f.scope(("tab", at), |f| self.page(f, at));
    }
}
impl Editor {
    fn draw_template(&mut self, f: &mut Form) {
        let new = self.old.is_none();
        if f.header_end(if new { "Create" } else { "Save" }, true) {
            self.save();
            if self.t.saved {
                f.close = true;
            }
        }
        f.tabs(&mut self.tab, &[("settings-2", "Basic"), ("network", "Protocol")]);
        if self.tab == 1 {
            return f.scope(("tab", 1), |f| self.page(f, 1));
        }
        f.group("Template Info", "", |f| {
            f.entry("Name", &mut self.c.name);
            f.entry("Description", &mut self.description);
            f.icon_field("Icon", "", &mut self.icon, &i18n("Emoji or icon name"));
            // Web bookmarks have no templates.
            let kinds: Vec<_> = ORDER.iter().filter(|o| o.0 != ProtocolType::Web).collect();
            let mut at = kinds.iter().position(|o| o.0 == self.c.protocol).unwrap_or(0);
            let names: Vec<String> = kinds.iter().map(|o| i18n(o.1)).collect();
            if f.combo("Protocol", "Connection protocol type", &mut at, &names) {
                self.set_protocol(kinds[at].0);
            }
        });
        f.group(
            "Default Values",
            "Pre-filled when creating connections from this template",
            |f| {
                f.entry("Host", &mut self.c.host);
                f.number("Port", "Default connection port", &mut self.c.port, (0, 65535), 1);
                f.entry("Username", &mut self.username);
                f.entry("Domain", &mut self.domain);
                f.entry("Tags", &mut self.tags);
            },
        );
    }
    fn page(&mut self, f: &mut Form, i: usize) {
        match i {
            0 => self.basic(f),
            1 => {
                let own = self.old.as_ref().map(|c| c.id);
                self.p.draw(f, self.c.protocol, own, &self.key_path, self.c.port);
            }
            2 => self.t.data(f, &mut self.c),
            3 => self.t.logging(f, &mut self.c),
            4 => self.t.automation(f, &mut self.c),
            _ => self.t.advanced(f, &mut self.c),
        }
    }
}

#[derive(Default)]
pub struct Args {
    pub group: Option<Uuid>,
}
fn blank(group: Option<Uuid>) -> Connection {
    let mut c = Connection::new(String::new(), String::new(), 22, protocols::plain_config(ProtocolType::Ssh));
    c.group_id = group;
    if let Some(g) = group.and_then(|g| read(|s| s.get_group(g).cloned()).flatten()) {
        c.username = g.username;
        c.domain = g.domain;
    }
    c
}
pub fn open(a: Args) {
    crate::ui::open(Editor::new("New Connection", blank(a.group), None));
}
pub fn open_with(heading: &str, c: Connection, password: Option<SecretString>) {
    let mut e = Editor::new(heading, c, None);
    if let Some(p) = password {
        e.password = p.expose_secret().to_string();
    }
    crate::ui::open(e);
}
/// Makes a template, or changes one.
pub fn open_template(t: Option<ConnectionTemplate>) {
    let mut e = match &t {
        None => Editor::new("New Template", blank(None), None),
        Some(t) => {
            let mut c = t.apply(Some(t.name.clone()));
            c.description = t.description.clone();
            c.icon = t.icon.clone();
            c.password_source = PasswordSource::Prompt;
            Editor::new("Edit Template", c.clone(), Some(c))
        }
    };
    e.template = Some(Box::new(t.unwrap_or_else(|| ConnectionTemplate::new_ssh(String::new()))));
    crate::ui::open(e);
}
pub fn open_from_vault(group: Option<Uuid>) {
    let mut e = Editor::new("New Connection", blank(group), None);
    let settings = e.effective();
    if !crate::vault_ops::lists_vault_entries(&settings) {
        crate::ui::open(e);
        alert::show_alert(
            &Widget,
            &i18n("No Vault Entries to Choose From"),
            &i18n("The password backend this connection would use does not list its entries. Choose a group or a backend that does (Bitwarden, 1Password, Passbolt, Proton Pass, pass or a KeePass database), then try again."),
        );
        return;
    }
    e.from_vault_settings = Some(settings.clone());
    let slot = e.from_vault.clone();
    crate::ui::open(e);
    super::vault_entry::choose(settings, slot);
}
pub fn edit(id: Uuid) {
    let Some(c) = read(|s| s.get_connection(id).cloned()).flatten() else {
        return;
    };
    let managed = c.group_id.is_some_and(|g| read(|s| s.is_in_sync_import_subtree(g)).unwrap_or(false));
    let mut e =
        Editor::new(if managed { "Edit Connection (Synced)" } else { "Edit Connection" }, c.clone(), Some(c));
    e.managed = managed;
    crate::ui::open(e);
}
