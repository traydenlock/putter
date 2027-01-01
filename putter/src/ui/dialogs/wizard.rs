//! "New Connection": the wizard with the connection type, its details and the
//! authentication, and the page that makes a Proxmox VE folder.
use rustconn_core::models::*;
use rustconn_core::terminal_themes::TerminalTheme;
use secrecy::SecretString;
use uuid::Uuid;

use super::partial::*;
use super::parts::{expand, group_choices, jump_hosts, named, some_text};
use super::{editor, fail, read, win, write};
use crate::i18n::{i18n, i18n_f};
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Plain,
    Custom,
    Proxmox,
}
struct Card {
    protocol: ProtocolType,
    title: &'static str,
    subtitle: &'static str,
    icon: &'static str,
    column: usize,
    kind: Kind,
    provider: Option<ZeroTrustProvider>,
    words: &'static str,
}
const fn card(protocol: ProtocolType, title: &'static str, subtitle: &'static str, icon: &'static str, column: usize) -> Card {
    Card { protocol, title, subtitle, icon, column, kind: Kind::Plain, provider: None, words: "" }
}
const fn cloud(p: ZeroTrustProvider, title: &'static str, subtitle: &'static str, icon: &'static str, words: &'static str) -> Card {
    Card { protocol: ProtocolType::ZeroTrust, title, subtitle, icon, column: 3, kind: Kind::Plain, provider: Some(p), words }
}
static CARDS: &[Card] = &[
    card(ProtocolType::Ssh, "SSH", "Secure remote shell", "utilities-terminal-symbolic", 0),
    card(ProtocolType::Sftp, "SFTP", "File transfer", "folder-remote-symbolic", 0),
    card(ProtocolType::Mosh, "MOSH", "Mobile shell", "network-cellular-signal-excellent-symbolic", 0),
    card(ProtocolType::Rdp, "RDP", "Windows desktop", "computer-symbolic", 1),
    card(ProtocolType::Vnc, "VNC", "Screen sharing", "preferences-desktop-remote-desktop-symbolic", 1),
    card(ProtocolType::Spice, "SPICE", "VM display", "video-display-symbolic", 1),
    card(ProtocolType::WinRm, "WinRM", "Windows PowerShell", "utilities-terminal-symbolic", 1),
    card(ProtocolType::Telnet, "Telnet", "Unencrypted", "network-wired-symbolic", 2),
    card(ProtocolType::Serial, "Serial", "Console port", "media-removable-symbolic", 2),
    Card {
        kind: Kind::Custom,
        ..card(ProtocolType::ZeroTrust, "Custom Command", "Run any CLI tool", "system-run-symbolic", 2)
    },
    cloud(ZeroTrustProvider::AwsSsm, "AWS SSM", "Session Manager", "fa-brands-aws-symbolic", "amazon aws ssm"),
    cloud(ZeroTrustProvider::GcpIap, "Google Cloud IAP", "IAP tunnel", "fa-brands-google-symbolic", "gcp google cloud iap"),
    cloud(ZeroTrustProvider::AzureBastion, "Azure", "Bastion or SSH", "fa-brands-microsoft-symbolic", "microsoft azure bastion ssh"),
    Card {
        words: "cloudflare access teleport tailscale boundary hoop.dev",
        ..card(ProtocolType::ZeroTrust, "Zero Trust", "Other providers", "channel-secure-symbolic", 3)
    },
    card(ProtocolType::Kubernetes, "Kubernetes", "Pod shell", "ship-wheel", 4),
    Card { kind: Kind::Proxmox, ..card(ProtocolType::Ssh, "Proxmox VE", "VMs and containers", "server", 4) },
    card(ProtocolType::Web, "Web", "Browser URL", "web-browser-symbolic", 4),
];
const COLUMNS: [&str; 5] = ["Secure Shell", "Remote Desktop", "Terminal", "Cloud", "Infrastructure"];
const PROVIDERS: [&str; 10] = [
    "Custom Command",
    "AWS SSM",
    "GCP IAP",
    "Azure Bastion",
    "Azure SSH",
    "Cloudflare Access",
    "Teleport",
    "Tailscale SSH",
    "Boundary",
    "Hoop.dev",
];
/// The fields of each provider.
const FIELDS: [[&str; 3]; 10] = [
    ["", "", ""],
    ["Target ID", "Region", "Profile"],
    ["Instance", "Zone", "Project"],
    ["Resource ID", "Resource Group", "Bastion Name"],
    ["VM Name", "Resource Group", ""],
    ["Hostname", "", ""],
    ["Host", "Cluster", ""],
    ["Host", "", ""],
    ["Target ID", "Address", ""],
    ["Connection Name", "Gateway URL", ""],
];
const BAUDS: [u32; 6] = [9600, 19200, 38400, 57600, 115_200, 230_400];
const METHODS: [&str; 4] = ["Password", "Key File", "SSH Agent", "Security Key (FIDO2)"];
const GRID: usize = 8;

#[derive(PartialEq, Clone, Copy)]
enum Page {
    Type,
    Details,
    Templates,
    Finish,
    Proxmox,
}
struct Wizard {
    page: Page,
    query: String,
    protocol: ProtocolType,
    custom: bool,
    name: String,
    host: String,
    port: u16,
    /// The port that the command asked for, so that it can be replaced.
    auto_port: u16,
    username: String,
    domain: String,
    jump: Option<Uuid>,
    socket: String,
    group: Option<Uuid>,
    device: String,
    baud: u32,
    context: String,
    namespace: String,
    pod: String,
    container: String,
    provider: usize,
    command: String,
    keep: bool,
    fields: [String; 3],
    url: String,
    method: usize,
    password: String,
    key: String,
    theme: usize,
    /// The colors of the copied connection when they are no known theme.
    own_theme: Option<ConnectionThemeOverride>,
    icon: String,
    template_icon: String,
    busy: bool,
    px_name: String,
    px_host: String,
    px_port: u16,
    px_user: String,
    px_key: String,
    px_password: String,
}

fn user() -> String {
    std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).unwrap_or_default()
}
fn web_ok(url: &str) -> bool {
    let u = url.trim();
    u.strip_prefix("https://").or_else(|| u.strip_prefix("http://")).is_some_and(|rest| !rest.is_empty())
}
impl Wizard {
    fn new(group: Option<Uuid>) -> Self {
        Wizard {
            page: Page::Type,
            query: String::new(),
            protocol: ProtocolType::Ssh,
            custom: false,
            name: String::new(),
            host: String::new(),
            port: 22,
            auto_port: 0,
            username: String::new(),
            domain: String::new(),
            jump: None,
            socket: String::new(),
            group,
            device: if cfg!(windows) { "COM3" } else { "/dev/ttyUSB0" }.into(),
            baud: 115_200,
            context: String::new(),
            namespace: "default".into(),
            pod: String::new(),
            container: String::new(),
            provider: 1,
            command: String::new(),
            keep: false,
            fields: Default::default(),
            url: "https://".into(),
            method: 0,
            password: String::new(),
            key: String::new(),
            theme: 0,
            own_theme: None,
            icon: String::new(),
            template_icon: String::new(),
            busy: false,
            px_name: "Proxmox".into(),
            px_host: String::new(),
            px_port: 22,
            px_user: "root".into(),
            px_key: String::new(),
            px_password: String::new(),
        }
    }
    /// Shows the details page of a protocol.
    fn choose(&mut self, p: ProtocolType) {
        self.protocol = p;
        self.custom = false;
        self.keep = false;
        self.port = if p == ProtocolType::WinRm { 5985 } else { editor::default_port(p) };
        self.page = Page::Details;
    }
    fn restore(&mut self, p: PartialConnection) {
        let text = |v: Option<String>| v.unwrap_or_default();
        self.choose(p.protocol.unwrap_or(ProtocolType::Ssh));
        self.name = text(p.name);
        self.host = text(p.host);
        self.port = p.port.unwrap_or(self.port);
        self.username = text(p.username);
        self.domain = text(p.domain);
        self.jump = p.jump_host_id;
        self.socket = p.spice_unix_socket_path.map(|s| s.display().to_string()).unwrap_or_default();
        self.group = p.group_id;
        self.device = p.serial_device.unwrap_or(std::mem::take(&mut self.device));
        self.baud = p.serial_baud.unwrap_or(self.baud);
        self.context = text(p.k8s_context);
        self.namespace = text(p.k8s_namespace);
        self.pod = text(p.k8s_pod);
        self.container = text(p.k8s_container);
        self.command = text(p.zt_command);
        self.keep = p.zt_keep_shell;
        self.fields = [text(p.zt_field1), text(p.zt_field2), text(p.zt_field3)];
        self.url = p.url.unwrap_or(std::mem::take(&mut self.url));
        self.key = p.key_path.map(|k| k.display().to_string()).unwrap_or_default();
        self.method = match p.auth_method {
            Some(SshAuthMethod::PublicKey) => 1,
            Some(SshAuthMethod::Agent) => 2,
            Some(SshAuthMethod::SecurityKey) => 3,
            _ => 0,
        };
        self.icon = text(p.icon);
        self.own_theme = p.theme_override;
        if let Some(z) = p.zt_provider {
            self.provider = zt_wizard_index(z).unwrap_or(0) as usize;
            self.custom = z == ZeroTrustProvider::Generic;
        }
    }
    fn is_ssh(&self) -> bool {
        matches!(self.protocol, ProtocolType::Ssh | ProtocolType::Mosh | ProtocolType::Sftp)
    }
    fn has_auth(&self) -> bool {
        use ProtocolType::*;
        self.is_ssh() || matches!(self.protocol, Rdp | Vnc | Spice | WinRm)
    }
    fn uses(&self, name: &str) -> bool {
        self.custom && rustconn_core::dialog_utils::command_uses_placeholder(&self.command, name)
    }
    fn partial(&self) -> PartialConnection {
        use ProtocolType::*;
        let p = self.protocol;
        let zt = p == ZeroTrust;
        let only = |on: bool, v: &str| if on { some_text(v) } else { None };
        let auth = match self.method {
            0 => SshAuthMethod::Password,
            1 => SshAuthMethod::PublicKey,
            2 => SshAuthMethod::Agent,
            _ => SshAuthMethod::SecurityKey,
        };
        let theme = if self.theme == 0 {
            self.own_theme.clone()
        } else {
            TerminalTheme::all_themes().get(self.theme - 1).map(|t| ConnectionThemeOverride {
                background: Some(t.background.to_hex()),
                foreground: Some(t.foreground.to_hex()),
                cursor: Some(t.cursor.to_hex()),
            })
        };
        let socket = if p == Spice { socket_path_from_text(&self.socket) } else { None };
        let plain = !matches!(p, Serial | Kubernetes | Web | ZeroTrust);
        PartialConnection {
            protocol: Some(p),
            name: some_text(&self.name),
            host: only(plain || self.uses("host"), &self.host),
            port: (plain || self.uses("port")).then_some(self.port),
            username: only(self.is_ssh() || matches!(p, Rdp | WinRm) || self.uses("username"), &self.username),
            password: (self.has_auth() && self.method == 0 && !self.password.is_empty())
                .then(|| SecretString::from(self.password.clone())),
            domain: only(matches!(p, Rdp | WinRm), &self.domain),
            auth_method: self.is_ssh().then_some(auth),
            key_path: (self.is_ssh() && matches!(self.method, 1 | 3) && !self.key.trim().is_empty())
                .then(|| expand(&self.key)),
            jump_host_id: self.jump.filter(|_| self.has_auth() && socket.is_none()),
            group_id: self.group,
            theme_override: theme,
            icon: some_text(&self.icon).or_else(|| only(self.custom, &self.template_icon)).or_else(|| {
                zt.then(|| ZT_WIZARD_PROVIDERS.get(self.provider).copied().and_then(zt_provider_icon).map(String::from))
                    .flatten()
                    .filter(|_| !self.custom)
            }),
            zt_provider: zt.then(|| ZT_WIZARD_PROVIDERS.get(self.provider).copied()).flatten(),
            zt_command: only(zt, &self.command),
            zt_keep_shell: self.keep,
            zt_field1: only(zt, &self.fields[0]),
            zt_field2: only(zt, &self.fields[1]),
            zt_field3: only(zt, &self.fields[2]),
            serial_device: only(p == Serial, &self.device),
            serial_baud: Some(self.baud),
            k8s_context: only(p == Kubernetes, &self.context),
            k8s_namespace: only(p == Kubernetes, &self.namespace),
            k8s_pod: only(p == Kubernetes, &self.pod),
            k8s_container: only(p == Kubernetes, &self.container),
            url: only(p == Web, &self.url),
            spice_unix_socket_path: socket,
        }
    }
    fn advanced(&mut self, f: &mut Form) {
        let p = self.partial();
        let password = p.storable_password();
        f.close = true;
        editor::open_with("New Connection (Advanced)", p.to_connection(), password);
    }
    fn save(&mut self, f: &mut Form, connect: bool) {
        let p = self.partial();
        let password = p.storable_password();
        let c = p.to_connection();
        let (id, name) = (c.id, c.name.clone());
        let (user, domain) = (c.username.clone().unwrap_or_default(), c.domain.clone().unwrap_or_default());
        if !editor::save::create(c, password.as_ref()) {
            return;
        }
        f.close = true;
        if !connect {
            crate::toast::show_success(&i18n_f("Connection “{}” created", &[&name]));
            return;
        }
        if let Some(p) = &password {
            use secrecy::ExposeSecret as _;
            write(|s| s.cache_credentials(id, &user, p.expose_secret(), &domain));
        }
        crate::ui::run_action(&format!("connect-to::{id}"));
    }

    // ---- pages --------------------------------------------------------------------

    fn types(&mut self, f: &mut Form) {
        f.title(i18n("New Connection"));
        f.search("Search connection types…", &mut self.query);
        let q = self.query.trim().to_lowercase();
        let hits = |c: &Card| {
            q.is_empty()
                || [c.title, c.words, c.protocol.as_str()].iter().any(|t| t.to_lowercase().contains(&q))
                || i18n(c.subtitle).to_lowercase().contains(&q)
        };
        let mut hit = None;
        if CARDS.iter().any(&hits) {
            f.columns(COLUMNS.len(), |f, n| {
                if CARDS.iter().any(|c| c.column == n && hits(c)) {
                    f.heading(COLUMNS[n]);
                }
                for c in CARDS.iter().filter(|c| c.column == n && hits(c)) {
                    if f.tile(c.title, c.icon, &i18n(c.title), &i18n(c.subtitle)) {
                        hit = Some(c);
                    }
                }
            });
        } else {
            f.empty("search", "No Results", "No connection type matches your search.");
        }
        if let Some(c) = hit {
            if c.kind == Kind::Proxmox {
                self.page = Page::Proxmox;
            } else {
                self.choose(c.protocol);
                if c.kind == Kind::Custom {
                    self.custom = true;
                    self.provider = 0;
                } else {
                    self.provider = c.provider.and_then(zt_wizard_index).map_or(1, |i| i as usize);
                }
            }
        }
        if f.footer_button("Advanced…", Look::Default, true) {
            self.advanced(f);
        }
        if f.footer_button("Import Connections", Look::Default, true) {
            f.close = true;
            crate::ui::run_action("import");
        }
        if f.footer_button("New Dynamic Folder", Look::Default, true) {
            self.page = Page::Proxmox;
        }
    }
    fn command_error(&self) -> String {
        use rustconn_core::dialog_utils as d;
        let mut v = vec![];
        if self.uses("host") && !self.host.trim().is_empty() && d::validate_command_host(self.host.trim()).is_err() {
            v.push(i18n("The host must be a plain host name or IP address: letters, digits, dots, hyphens and colons, not starting with a hyphen."));
        }
        if self.uses("username") && !self.username.trim().is_empty() && d::validate_command_username(self.username.trim()).is_err() {
            v.push(i18n("The username may only contain letters, digits, dots, hyphens and underscores, up to 64 characters, not starting with a hyphen."));
        }
        v.join("\n")
    }
    /// Follows a changed command: the port and the user it needs.
    fn sync(&mut self, had_user: bool) {
        if self.uses("port")
            && let Some(p) = rustconn_core::dialog_utils::default_port_for_command(&self.command)
            && (self.port == self.auto_port || self.port == 22)
        {
            self.port = p;
            self.auto_port = p;
        }
        if self.uses("username") && !had_user && self.username.is_empty() {
            self.username = user();
        }
    }
    fn take_template(&mut self, name: &str, command: &str, icon: &str, keep: bool) {
        let had = self.uses("username");
        self.command = command.to_string();
        self.keep = keep;
        if self.name.is_empty() {
            self.name = name.to_string();
        }
        self.template_icon = icon.to_string();
        self.page = Page::Details;
        self.sync(had);
    }
    fn details(&mut self, f: &mut Form) {
        use ProtocolType::*;
        let p = self.protocol;
        f.title(if self.custom {
            i18n("Custom Command")
        } else {
            i18n_f("{} Connection", &[&p.to_string()])
        });
        let plain = !matches!(p, Serial | Kubernetes | Web | ZeroTrust);
        let host = plain || self.uses("host");
        let port = plain || self.uses("port");
        let name = self.is_ssh() || matches!(p, Rdp | WinRm) || self.uses("username");
        let groups = read(|s| group_choices(&s.list_groups_owned())).unwrap_or_default();
        f.group("Connection", "", |f| {
            f.entry_hint("Name", "", &mut self.name, &i18n("Optional — auto-generated if empty"));
            if host {
                f.entry("Host", &mut self.host);
            }
            if port {
                f.number("Port", "", &mut self.port, (1, 65535), 1);
            }
            if name {
                f.entry_hint("Username", "", &mut self.username, &i18n_f("Default: {}", &[&user()]));
            }
            if matches!(p, Rdp | WinRm) {
                f.entry("Domain", &mut self.domain);
            }
            if self.has_auth() {
                let mut all = jump_hosts(None, &[]);
                if let Some(none) = all.first_mut().filter(|c| c.0.is_none()) {
                    none.1 = i18n("(None)");
                }
                f.pick("Jump Host", "Connect via SSH tunnel", &mut self.jump, &all);
            }
            if p == Spice {
                f.path("Socket Path", "Path to SPICE unix socket file", &mut self.socket, false);
            }
            f.pick("Group", "", &mut self.group, &groups);
        });
        match p {
            Serial => f.group("Serial Connection", "", |f| {
                f.entry("Device", &mut self.device);
                let all: Vec<_> = BAUDS.iter().map(|b| (*b, b.to_string())).collect();
                f.pick("Baud Rate", "", &mut self.baud, &all);
            }),
            Kubernetes => f.group("Kubernetes", "", |f| {
                f.entry_hint("Context", "", &mut self.context, &i18n("Leave empty for current context"));
                f.entry("Namespace", &mut self.namespace);
                f.entry("Pod", &mut self.pod);
                f.entry_hint("Container", "", &mut self.container, &i18n("Leave empty for first container"));
            }),
            Web => f.group("Web Bookmark", "", |f| {
                f.entry("URL", &mut self.url);
            }),
            ZeroTrust => {
                let had = self.uses("username");
                let mut typed = false;
                let title = if self.custom { "Custom Command" } else { "Zero Trust" };
                f.group(title, "", |f| {
                    if !self.custom {
                        let mut all: Vec<String> = PROVIDERS.iter().map(|s| (*s).to_string()).collect();
                        all[0] = i18n("Custom Command");
                        f.combo("Provider", "", &mut self.provider, &all);
                    }
                    if self.provider == 0 {
                        typed = f.entry_hint(
                            "Command",
                            "Placeholders such as ${id} are taken from the local variables on the Data tab; ${host}, ${port}, ${username} and ${name} come from the connection itself",
                            &mut self.command,
                            "cloudflared access ssh --hostname ...",
                        );
                        f.switch("Keep Shell Open", "Run the command in a local shell that stays open afterwards", &mut self.keep);
                    }
                    for (label, v) in FIELDS[self.provider].iter().zip(&mut self.fields) {
                        if !label.is_empty() {
                            f.entry(label, v);
                        }
                    }
                });
                if typed {
                    self.sync(had);
                }
            }
            Mosh => f.status(&i18n("Uses SSH for handshake, then switches to UDP"), false),
            Sftp => f.status(&i18n("File browser over SSH connection"), false),
            _ => {}
        }
        if self.custom {
            self.template_grid(f);
        }
        let error = self.command_error();
        f.status(&error, true);
        let ok = error.is_empty()
            && details_valid(Some(p), &self.host, &self.socket)
            && (p != Web || web_ok(&self.url))
            && (!self.custom || !self.command.trim().is_empty())
            && (!self.uses("host") || !self.host.trim().is_empty());
        if f.footer_button("Advanced…", Look::Default, true) {
            self.advanced(f);
        }
        if f.footer_button("Next", Look::Suggested, ok) {
            self.page = Page::Finish;
        }
    }
    fn own_templates() -> Vec<(String, String, String, bool)> {
        read(|s| {
            s.get_all_templates()
                .into_iter()
                .filter_map(|t| match &t.protocol_config {
                    ProtocolConfig::ZeroTrust(z) => match &z.provider_config {
                        ZeroTrustProviderConfig::Generic(g) if !g.command_template.is_empty() => {
                            Some((t.name, g.command_template.clone(), t.icon.unwrap_or_default(), g.keep_shell_open))
                        }
                        _ => None,
                    },
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
    }
    fn template_grid(&mut self, f: &mut Form) {
        f.heading("Templates");
        let mut all = Self::own_templates();
        all.truncate(GRID);
        for t in rustconn_core::PREDEFINED_TEMPLATES.iter().take(GRID.saturating_sub(all.len())) {
            all.push((t.name.into(), t.command.into(), t.icon_name().into(), t.keep_shell));
        }
        if let Some(i) = tiles(f, 3, &all.iter().map(|t| (t.2.as_str(), t.0.as_str())).collect::<Vec<_>>(), true) {
            if i == all.len() {
                self.query.clear();
                self.page = Page::Templates;
            } else {
                let t = all.swap_remove(i);
                self.take_template(&t.0, &t.1, &t.2, t.3);
            }
        }
    }
    fn templates(&mut self, f: &mut Form) {
        f.title(i18n("Templates"));
        f.search("Search templates…", &mut self.query);
        let q = self.query.trim().to_lowercase();
        let mut sections = vec![(i18n("Your Templates"), Self::own_templates())];
        for c in rustconn_core::TemplateCategory::all() {
            let v = rustconn_core::templates_by_category(*c)
                .iter()
                .map(|t| (t.name.to_string(), t.command.to_string(), t.icon_name().to_string(), t.keep_shell))
                .collect();
            sections.push((i18n(c.display_name()), v));
        }
        let mut any = false;
        let mut hit = None;
        for (n, (title, mut v)) in sections.into_iter().enumerate() {
            v.retain(|t| q.is_empty() || format!("{} {title}", t.0).to_lowercase().contains(&q));
            if v.is_empty() {
                continue;
            }
            any = true;
            f.heading(&title);
            let shown: Vec<_> = v.iter().map(|t| (t.2.as_str(), t.0.as_str())).collect();
            if let Some(i) = f.scope(n, |f| tiles(f, 4, &shown, false)) {
                hit = Some(v.swap_remove(i));
            }
        }
        if !any {
            f.empty("search", "No Results", "No template matches your search.");
        }
        if let Some(t) = hit {
            self.take_template(&t.0, &t.1, &t.2, t.3);
        }
    }
    fn finish(&mut self, f: &mut Form) {
        use ProtocolType::*;
        let auth = self.has_auth();
        f.title(i18n(if auth { "Authentication" } else { "Finish" }));
        let p = self.protocol;
        if auth {
            let ssh = self.is_ssh();
            f.group("Authentication", "", |f| {
                if ssh {
                    f.combo("Method", "", &mut self.method, &METHODS.map(i18n));
                } else {
                    self.method = 0;
                }
                if self.method == 0 {
                    f.password("Password", &mut self.password);
                }
                if matches!(self.method, 1 | 3) {
                    f.path("Key File", "", &mut self.key, false);
                }
            });
        } else {
            f.group("Summary", "", |f| {
                f.info("Protocol", &p.to_string());
                let host = if p == Web { &self.url } else { &self.host };
                if !host.trim().is_empty() && (p == Web || p == Telnet || self.uses("host")) {
                    f.info("Host", host);
                }
                if p == Telnet {
                    f.info("Port", &self.port.to_string());
                }
            });
        }
        f.group("Appearance", "", |f| {
            if !matches!(p, Rdp | Vnc | Spice | Web) {
                let mut all = vec![i18n("Default")];
                all.extend(TerminalTheme::all_themes().into_iter().map(|t| t.name));
                f.combo("Terminal Theme", "", &mut self.theme, &all);
            }
            let hint = rustconn_core::protocol::icons::get_protocol_icon(p);
            f.entry_hint("Icon", "", &mut self.icon, hint);
        });
        let bad = rustconn_core::dialog_utils::validate_icon(self.icon.trim()).err();
        if let Some(e) = &bad {
            f.status(&i18n(&e.to_string()), true);
        }
        if f.footer_button("Advanced…", Look::Default, true) {
            self.advanced(f);
        }
        if f.footer_button("Save", Look::Default, bad.is_none()) {
            self.save(f, false);
        }
        if f.footer_button("Save & Connect", Look::Suggested, bad.is_none()) {
            self.save(f, true);
        }
    }
    fn proxmox(&mut self, f: &mut Form) {
        f.title(i18n("Proxmox VE"));
        f.group("Proxmox VE Host", "A folder lists the virtual machines and containers of the cluster. Containers open with pct enter; virtual machines over SSH through the host, or on their serial console. Log in as root, or as a user that may use sudo.", |f| {
            f.entry("Folder Name", &mut self.px_name);
            f.entry("Host", &mut self.px_host);
            f.number("SSH Port", "", &mut self.px_port, (1, 65535), 1);
            f.entry("SSH User", &mut self.px_user);
        });
        f.group("Authentication", "Leave both empty to use the SSH agent and your default keys. The host key must already be known: connect to the host once first.", |f| {
            f.path("SSH Key", "", &mut self.px_key, false);
            f.password("Password", &mut self.px_password);
        });
        let source = ProxmoxSource::new(self.px_host.trim(), self.px_port, some_text(&self.px_user));
        let error = source.validate().err().map(|e| proxmox_error(&e));
        if !self.px_host.trim().is_empty() {
            f.status(error.as_deref().unwrap_or(""), true);
        }
        let ok = error.is_none() && !self.px_name.trim().is_empty();
        if f.footer_button("Create Folder", Look::Suggested, ok) {
            let key = (!self.px_key.trim().is_empty()).then(|| expand(&self.px_key));
            let password = (!self.px_password.is_empty()).then(|| SecretString::from(self.px_password.clone()));
            match create_proxmox_folder(self.px_name.trim(), source, key, password) {
                Ok(()) => f.close = true,
                Err(e) => fail("Error Creating Group", &e),
            }
        }
    }
}
pub fn proxmox_error(e: &ProxmoxSourceError) -> String {
    match e {
        ProxmoxSourceError::EmptyHost => i18n("Enter the Proxmox host"),
        ProxmoxSourceError::LeadingDash("host") => i18n("The host must not start with “-”"),
        ProxmoxSourceError::LeadingDash(_) => i18n("The SSH user must not start with “-”"),
        ProxmoxSourceError::BadCharacter("host") => i18n("The host must not contain spaces or control characters"),
        ProxmoxSourceError::BadCharacter(_) => i18n("The SSH user must not contain spaces or control characters"),
    }
}
/// A grid of tiles; the index after the last one is "More…".
fn tiles(f: &mut Form, columns: usize, all: &[(&str, &str)], more: bool) -> Option<usize> {
    let more_label = i18n("More…");
    let mut all = all.to_vec();
    if more {
        all.push(("view-more-symbolic", &more_label));
    }
    let mut hit = None;
    for (row, chunk) in all.chunks(columns).enumerate() {
        f.columns(columns, |f, n| {
            if let Some((icon, name)) = chunk.get(n)
                && f.tile((row, n), if icon.is_empty() { "square-terminal" } else { icon }, name, "")
            {
                hit = Some(row * columns + n);
            }
        });
    }
    hit
}
fn create_proxmox_folder(
    name: &str,
    source: ProxmoxSource,
    key: Option<std::path::PathBuf>,
    password: Option<SecretString>,
) -> Result<(), String> {
    let Some(w) = win() else { return Ok(()) };
    let username = source.username.clone().unwrap_or_default();
    let mut s = w.state.borrow_mut();
    let id = s.create_group(name.to_string())?;
    let Some(mut group) = s.get_group(id).cloned() else {
        return Err(i18n("the application is busy"));
    };
    group.icon = Some("computer-symbolic".to_string());
    group.username.clone_from(&source.username);
    if let Some(k) = key {
        group.ssh_key_path = Some(k);
        group.ssh_auth_method = Some(SshAuthMethod::PublicKey);
    }
    if password.is_some() {
        group.password_source = Some(PasswordSource::Vault);
    }
    let mut config = rustconn_core::DynamicFolderConfig::new(String::new());
    config.proxmox = Some(source);
    group.dynamic_folder = Some(config);
    if let Err(e) = s.update_group(id, group) {
        let _ = s.delete_group(id);
        return Err(e);
    }
    if let Some(p) = &password {
        let groups = s.list_groups_owned();
        if let Some(g) = s.get_group(id) {
            let path = rustconn_core::secret::KeePassHierarchy::build_group_entry_path(g, &groups);
            crate::state::save_group_password_to_vault(
                s.settings(),
                &groups,
                id,
                &path,
                &id.to_string(),
                &username,
                p,
            );
        }
    }
    drop(s);
    super::reload();
    crate::window::MainWindow::refresh_dynamic_folder(&w.state, &w.sidebar, &w.toast_overlay, id, password);
    Ok(())
}
impl Dialog for Wizard {
    fn size(&self) -> (f32, f32) {
        (if matches!(self.page, Page::Type) { 860. } else { 600. }, 640.)
    }
    fn guarded(&self) -> bool {
        true
    }
    fn draw(&mut self, f: &mut Form) {
        if self.page != Page::Type && f.header_start_icon("chevron-left", "Back") {
            self.page = match self.page {
                Page::Finish | Page::Templates => Page::Details,
                _ => Page::Type,
            };
            self.query.clear();
        }
        let page = self.page;
        f.scope(page as u8, |f| match page {
            Page::Type => self.types(f),
            Page::Details => self.details(f),
            Page::Templates => self.templates(f),
            Page::Finish => self.finish(f),
            Page::Proxmox => self.proxmox(f),
        });
        if self.page != page {
            f.refocus();
        }
    }
}
/// Opens the wizard, filled in from the connection `copy` when it is given.
pub fn open(copy: Option<Uuid>) {
    let Some(w) = win() else { return };
    let selected = w.sidebar.get_selected_item().and_then(|i| i.id().parse().ok());
    let wizard = {
        let s = w.state.borrow();
        let mut z = Wizard::new(default_group(selected, &s.list_groups_owned(), &s.list_connections_owned()));
        if let Some(c) = copy.and_then(|id| s.get_connection(id)) {
            let mut p = PartialConnection::from_connection(c);
            p.name = Some(s.generate_unique_connection_name(&format!("{} (copy)", c.name), c.protocol));
            z.restore(p);
        }
        z
    };
    crate::ui::open(wizard);
}
