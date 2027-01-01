//! The "Protocol" page of the connection editor.
use std::path::PathBuf;

use rustconn_core::dialog_utils::{format_args, format_custom_options, parse_args, parse_custom_options};
use rustconn_core::models::*;
use rustconn_core::rdp_client::graphics::GraphicsMode;
use rustconn_core::ssh_agent::{AgentKey, SshAgentManager};
use uuid::Uuid;

use super::super::parts::*;
use super::super::{fail, read};
use crate::i18n::{i18n, i18n_f};
use crate::ui::Look;
use crate::ui::form::Form;

const KLIDS: [(u32, &str); 33] = [
    (0x0000, "Auto (detect)"),
    (0x0409, "US English"),
    (0x0407, "German (de)"),
    (0x040C, "French (fr)"),
    (0x040A, "Spanish (es)"),
    (0x0410, "Italian (it)"),
    (0x0816, "Portuguese (pt)"),
    (0x0416, "Portuguese - Brazil (br)"),
    (0x0809, "English - UK (gb)"),
    (0x0807, "German - Switzerland (ch)"),
    (0x0C07, "German - Austria (at)"),
    (0x080C, "French - Belgium (be)"),
    (0x0413, "Dutch (nl)"),
    (0x041D, "Swedish (se)"),
    (0x0414, "Norwegian (no)"),
    (0x0406, "Danish (dk)"),
    (0x040B, "Finnish (fi)"),
    (0x0415, "Polish (pl)"),
    (0x0405, "Czech (cz)"),
    (0x041B, "Slovak (sk)"),
    (0x040E, "Hungarian (hu)"),
    (0x0418, "Romanian (ro)"),
    (0x041A, "Croatian (hr)"),
    (0x0424, "Slovenian (si)"),
    (0x081A, "Serbian (rs)"),
    (0x0402, "Bulgarian (bg)"),
    (0x0419, "Russian (ru)"),
    (0x0422, "Ukrainian (ua)"),
    (0x041F, "Turkish (tr)"),
    (0x0408, "Greek (gr)"),
    (0x0411, "Japanese (jp)"),
    (0x0412, "Korean (kr)"),
    (0x0001_0409, "United States - Dvorak"),
];
const SHELLS: [&str; 4] = ["/bin/sh", "/bin/bash", "/bin/ash", "/bin/zsh"];
const PROVIDERS: [(ZeroTrustProvider, &str); 11] = [
    (ZeroTrustProvider::AwsSsm, "AWS Session Manager"),
    (ZeroTrustProvider::GcpIap, "GCP IAP Tunnel"),
    (ZeroTrustProvider::AzureBastion, "Azure Bastion"),
    (ZeroTrustProvider::AzureSsh, "Azure SSH (AAD)"),
    (ZeroTrustProvider::OciBastion, "OCI Bastion"),
    (ZeroTrustProvider::CloudflareAccess, "Cloudflare Access"),
    (ZeroTrustProvider::Teleport, "Teleport"),
    (ZeroTrustProvider::TailscaleSsh, "Tailscale SSH"),
    (ZeroTrustProvider::Boundary, "HashiCorp Boundary"),
    (ZeroTrustProvider::HoopDev, "Hoop.dev"),
    (ZeroTrustProvider::Generic, "Generic Command"),
];

/// The settings a protocol has when none are made.
pub fn plain_config(p: ProtocolType) -> ProtocolConfig {
    match p {
        ProtocolType::Ssh => ProtocolConfig::Ssh(SshConfig::default()),
        ProtocolType::Sftp => ProtocolConfig::Sftp(SshConfig::default()),
        ProtocolType::Rdp => ProtocolConfig::Rdp(RdpConfig::default()),
        ProtocolType::Vnc => ProtocolConfig::Vnc(VncConfig::default()),
        ProtocolType::Spice => ProtocolConfig::Spice(SpiceConfig::default()),
        ProtocolType::Telnet => ProtocolConfig::Telnet(TelnetConfig::default()),
        ProtocolType::ZeroTrust => ProtocolConfig::ZeroTrust(ZeroTrustConfig {
            provider: ZeroTrustProvider::AwsSsm,
            provider_config: provider_config(ZeroTrustProvider::AwsSsm),
            custom_args: vec![],
        }),
        ProtocolType::Serial => ProtocolConfig::Serial(SerialConfig::default()),
        ProtocolType::Kubernetes => ProtocolConfig::Kubernetes(KubernetesConfig::default()),
        ProtocolType::Mosh => ProtocolConfig::Mosh(MoshConfig::default()),
        ProtocolType::Web => ProtocolConfig::Web(WebConfig::default()),
        ProtocolType::WinRm => ProtocolConfig::WinRm(WinRmConfig::default()),
    }
}
fn provider_config(p: ZeroTrustProvider) -> ZeroTrustProviderConfig {
    use ZeroTrustProviderConfig as C;
    let e = String::new;
    match p {
        ZeroTrustProvider::AwsSsm => {
            C::AwsSsm(AwsSsmConfig { target: e(), profile: "default".into(), region: None })
        }
        ZeroTrustProvider::GcpIap => C::GcpIap(GcpIapConfig { instance: e(), zone: e(), project: None }),
        ZeroTrustProvider::AzureBastion => C::AzureBastion(AzureBastionConfig {
            target_resource_id: e(),
            resource_group: e(),
            bastion_name: e(),
        }),
        ZeroTrustProvider::AzureSsh => C::AzureSsh(AzureSshConfig { vm_name: e(), resource_group: e() }),
        ZeroTrustProvider::OciBastion => C::OciBastion(OciBastionConfig {
            bastion_id: e(),
            target_resource_id: e(),
            target_private_ip: e(),
            ssh_public_key_file: default_public_key(),
            session_ttl: 1800,
        }),
        ZeroTrustProvider::CloudflareAccess => {
            C::CloudflareAccess(CloudflareAccessConfig { hostname: e(), username: None })
        }
        ZeroTrustProvider::Teleport => {
            C::Teleport(TeleportConfig { host: e(), username: None, cluster: None })
        }
        ZeroTrustProvider::TailscaleSsh => C::TailscaleSsh(TailscaleSshConfig { host: e(), username: None }),
        ZeroTrustProvider::Boundary => C::Boundary(BoundaryConfig { target: e(), addr: None }),
        ZeroTrustProvider::HoopDev => {
            C::HoopDev(HoopDevConfig { connection_name: e(), gateway_url: None, grpc_url: None })
        }
        ZeroTrustProvider::Generic => {
            C::Generic(GenericZeroTrustConfig { command_template: e(), keep_shell_open: false })
        }
    }
}
fn default_public_key() -> PathBuf {
    dirs::home_dir().unwrap_or_default().join(".ssh/id_rsa.pub")
}

/// Where the SSH key comes from, in the order of the choice.
const KEY_FILE: usize = 1;
const KEY_AGENT: usize = 2;

pub struct Protocols {
    ssh: SshConfig,
    /// Backspace and Delete of MOSH and SFTP are kept with their own settings.
    sftp_keys: (BackspaceSends, DeleteSends),
    pub rdp: RdpConfig,
    vnc: VncConfig,
    spice: SpiceConfig,
    telnet: TelnetConfig,
    serial: SerialConfig,
    k8s: KubernetesConfig,
    mosh: MoshConfig,
    web: WebConfig,
    winrm: WinRmConfig,
    provider: ZeroTrustProvider,
    providers: Vec<ZeroTrustProviderConfig>,
    zt_args: String,

    key_source: usize,
    key_file: String,
    agent_keys: Job<Vec<AgentKey>>,
    keys: Option<Vec<AgentKey>>,
    keep_alive: u32,
    keep_count: u32,
    options: String,
    elevated: bool,
    elevated_delay: u32,
    elevated_prompts: String,
    forward: PortForward,
    forward_error: String,

    monitors: String,
    size: (u32, u32),
    vnc_size: (u32, u32),
    tls_level: u8,
    gateway: String,
    gateway_port: u16,
    gateway_user: String,
    pub kdc: String,
    args: [String; 6],
    freerdp: Vec<String>,
    viewers: Vec<String>,
    socket: bool,
    socket_path: String,
    socks: String,
    devices: Option<Vec<String>>,
}
const A_TELNET: usize = 0;
const A_SERIAL: usize = 1;
const A_K8S: usize = 2;
const A_WINRM: usize = 3;
const A_RDP: usize = 4;
const A_VNC: usize = 5;

impl Protocols {
    pub fn new(c: &Connection) -> Self {
        let mut p = Protocols {
            ssh: SshConfig {
                keep_alive_interval: Some(60),
                keep_alive_count_max: Some(3),
                ..SshConfig::default()
            },
            sftp_keys: (BackspaceSends::default(), DeleteSends::default()),
            rdp: RdpConfig::default(),
            vnc: VncConfig::default(),
            spice: SpiceConfig::default(),
            telnet: TelnetConfig::default(),
            serial: SerialConfig::default(),
            k8s: KubernetesConfig::default(),
            mosh: MoshConfig::default(),
            web: WebConfig::default(),
            winrm: WinRmConfig::default(),
            provider: ZeroTrustProvider::AwsSsm,
            providers: PROVIDERS.iter().map(|p| provider_config(p.0)).collect(),
            zt_args: String::new(),
            key_source: 0,
            key_file: String::new(),
            agent_keys: Job::default(),
            keys: None,
            keep_alive: 60,
            keep_count: 3,
            options: String::new(),
            elevated: false,
            elevated_delay: 100,
            elevated_prompts: String::new(),
            forward: PortForward {
                direction: PortForwardDirection::Local,
                local_port: 0,
                remote_host: String::new(),
                remote_port: 0,
            },
            forward_error: String::new(),
            monitors: String::new(),
            size: (1920, 1080),
            vnc_size: (1920, 1080),
            tls_level: 2,
            gateway: String::new(),
            gateway_port: 443,
            gateway_user: String::new(),
            kdc: String::new(),
            args: Default::default(),
            freerdp: crate::embedded_rdp::detect::available_freerdp_clients(),
            viewers: rustconn_core::protocol::available_vnc_viewers(),
            socket: false,
            socket_path: String::new(),
            socks: String::new(),
            devices: None,
        };
        // A connection made just now has the plain settings: keep the defaults above.
        if c.name.is_empty() && c.host.is_empty() && c.protocol == ProtocolType::Ssh {
            return p;
        }
        match c.protocol_config.clone() {
            ProtocolConfig::Ssh(s) => p.load_ssh(s),
            ProtocolConfig::Sftp(s) => {
                p.sftp_keys = (s.backspace_sends, s.delete_sends);
                p.load_ssh(s);
            }
            ProtocolConfig::Rdp(r) => {
                p.monitors = r.monitor_ids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
                if let Some(s) = &r.resolution {
                    p.size = (s.width, s.height);
                }
                p.tls_level = r.tls_security_level.unwrap_or(2);
                if let Some(g) = &r.gateway {
                    p.gateway.clone_from(&g.hostname);
                    p.gateway_port = g.port;
                    p.gateway_user = g.username.clone().unwrap_or_default();
                }
                p.kdc = r.kdc_proxy_url.clone().unwrap_or_default();
                p.args[A_RDP] = format_args(&r.custom_args);
                p.rdp = r;
            }
            ProtocolConfig::Vnc(v) => {
                if let Some(s) = &v.resolution {
                    p.vnc_size = (s.width, s.height);
                }
                p.args[A_VNC] = format_args(&v.custom_args);
                p.vnc = v;
            }
            ProtocolConfig::Spice(s) => {
                p.socket = s.unix_socket_path.is_some();
                p.socket_path = s.unix_socket_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
                p.spice = s;
            }
            ProtocolConfig::Telnet(t) => {
                p.args[A_TELNET] = format_args(&t.custom_args);
                p.telnet = t;
            }
            ProtocolConfig::Serial(s) => {
                p.args[A_SERIAL] = format_args(&s.custom_args);
                p.serial = s;
            }
            ProtocolConfig::Kubernetes(k) => {
                p.args[A_K8S] = format_args(&k.custom_args);
                p.k8s = k;
            }
            ProtocolConfig::Mosh(m) => p.mosh = m,
            ProtocolConfig::Web(w) => {
                p.socks = w.socks_proxy.clone().unwrap_or_default();
                p.web = w;
            }
            ProtocolConfig::WinRm(w) => {
                p.args[A_WINRM] = format_args(&w.custom_args);
                p.winrm = w;
            }
            ProtocolConfig::ZeroTrust(z) => {
                p.zt_args = format_args(&z.custom_args);
                p.provider = z.provider;
                if let Some(i) = PROVIDERS.iter().position(|p| p.0 == z.provider) {
                    p.providers[i] = z.provider_config;
                }
            }
        }
        p
    }
    fn load_ssh(&mut self, s: SshConfig) {
        (self.key_source, self.key_file) = match &s.key_source {
            SshKeySource::File { path } => (KEY_FILE, path.display().to_string()),
            SshKeySource::Agent { .. } => (KEY_AGENT, String::new()),
            SshKeySource::Inherit => (3, String::new()),
            SshKeySource::Default => match &s.key_path {
                Some(p) => (KEY_FILE, p.display().to_string()),
                None => (0, String::new()),
            },
        };
        self.keep_alive = s.keep_alive_interval.unwrap_or(0);
        self.keep_count = s.keep_alive_count_max.unwrap_or(3);
        self.options = format_custom_options(&s.custom_options);
        if let Some(e) = &s.elevated {
            self.elevated = e.enabled;
            self.elevated_delay = e.delay_ms;
            self.elevated_prompts = e.custom_prompts.join("\n");
        }
        self.ssh = s;
    }
    pub fn is_generic(&self) -> bool {
        self.provider == ZeroTrustProvider::Generic
    }
    pub fn use_key(&mut self, p: PathBuf) {
        self.ssh.auth_method = SshAuthMethod::PublicKey;
        self.key_source = KEY_FILE;
        self.key_file = p.display().to_string();
    }
    pub fn spice_socket(&self) -> Option<PathBuf> {
        some_text(&self.socket_path).filter(|_| self.socket).map(PathBuf::from)
    }
    pub fn jump_host(&self, p: ProtocolType) -> Option<Uuid> {
        match p {
            ProtocolType::Ssh | ProtocolType::Sftp => self.ssh.jump_host_id,
            ProtocolType::Rdp => self.rdp.jump_host_id,
            ProtocolType::Vnc => self.vnc.jump_host_id,
            ProtocolType::Spice if self.spice_socket().is_none() => self.spice.jump_host_id,
            ProtocolType::Web => self.web.tunnel_via,
            ProtocolType::WinRm => self.winrm.jump_host_id,
            _ => None,
        }
    }

    // ---- checks and result --------------------------------------------------------------

    pub fn check(&self, p: ProtocolType, no_password: bool) -> Result<(), String> {
        let e = |t: &str| Err(i18n(t));
        match p {
            ProtocolType::Serial if self.serial.device.trim().is_empty() => {
                e("Device path is required for serial connections")
            }
            ProtocolType::Ssh
                if self.ssh.auth_method == SshAuthMethod::PublicKey
                    && self.key_source == KEY_FILE
                    && self.key_file.trim().is_empty() =>
            {
                e("SSH key path is required for public key authentication")
            }
            ProtocolType::Ssh if self.ssh.auth_method == SshAuthMethod::Password && no_password => {
                e("Password source is 'None' but auth method is Password. Set source to Prompt or Vault.")
            }
            ProtocolType::Kubernetes
                if !self.k8s.use_busybox
                    && self.k8s.pod.as_deref().is_none_or(|p| p.trim().is_empty()) =>
            {
                e("Pod name is required when Busybox mode is disabled")
            }
            ProtocolType::Rdp if parse_monitor_ids(&self.monitors).is_err() => {
                e("The monitor numbers are not valid. Enter whole numbers separated by commas, for example 0,1.")
            }
            ProtocolType::Web => {
                let set = |v: &Option<String>| v.as_deref().is_some_and(|s| !s.trim().is_empty());
                let proxy = !self.socks.trim().is_empty();
                if proxy && rustconn_core::protocol::normalize_socks_proxy(&self.socks).is_err() {
                    return e("Enter the SOCKS5 proxy as host:port, with any login in its own fields");
                }
                if proxy && self.web.tunnel_via.is_some() {
                    return e("Choose either an SSH tunnel or a SOCKS proxy, not both");
                }
                let user = set(&self.web.socks_proxy_username);
                if user != set(&self.web.socks_proxy_password_variable) || (user && !proxy) {
                    return e("A SOCKS5 login needs a proxy, a username and a password variable");
                }
                if self.web.browser_mode == WebBrowserMode::Custom && !set(&self.web.browser) {
                    return e("Browser command is required when Custom mode is selected");
                }
                Ok(())
            }
            ProtocolType::ZeroTrust => self.check_provider(),
            _ => Ok(()),
        }
    }
    fn check_provider(&self) -> Result<(), String> {
        use ZeroTrustProviderConfig as C;
        let bad = |fields: &[&str]| fields.iter().any(|f| f.trim().is_empty());
        let (missing, text) = match self.zt() {
            C::AwsSsm(c) => (bad(&[&c.target]), "AWS SSM target instance ID is required"),
            C::GcpIap(c) => (bad(&[&c.instance, &c.zone]), "GCP instance name and zone are required"),
            C::AzureBastion(c) => (
                bad(&[&c.target_resource_id, &c.resource_group, &c.bastion_name]),
                "Azure Bastion resource ID, resource group, and bastion name are required",
            ),
            C::AzureSsh(c) => {
                (bad(&[&c.vm_name, &c.resource_group]), "Azure VM name and resource group are required")
            }
            C::OciBastion(c) => (
                bad(&[&c.bastion_id, &c.target_resource_id, &c.target_private_ip]),
                "OCI bastion OCID, target OCID, and target private IP are required",
            ),
            C::CloudflareAccess(c) => (bad(&[&c.hostname]), "Cloudflare Access hostname is required"),
            C::Teleport(c) => (bad(&[&c.host]), "Teleport host is required"),
            C::TailscaleSsh(c) => (bad(&[&c.host]), "Tailscale host is required"),
            C::Boundary(c) => (bad(&[&c.target]), "Boundary target is required"),
            C::HoopDev(c) => (bad(&[&c.connection_name]), "Hoop.dev connection name is required"),
            C::Generic(c) => {
                (bad(&[&c.command_template]), "Command template is required for the Generic provider")
            }
        };
        if missing { Err(i18n(text)) } else { Ok(()) }
    }
    fn zt(&self) -> &ZeroTrustProviderConfig {
        let i = PROVIDERS.iter().position(|p| p.0 == self.provider).unwrap_or(0);
        &self.providers[i]
    }
    fn build_ssh(&self) -> SshConfig {
        let mut s = self.ssh.clone();
        let file = || match some_text(&self.key_file) {
            Some(p) => {
                let p = PathBuf::from(p);
                (SshKeySource::File { path: p.clone() }, Some(p), None)
            }
            None => (SshKeySource::Default, None, None),
        };
        // The agent key that is chosen is already in the settings.
        let agent = || match &s.key_source {
            SshKeySource::Agent { fingerprint, .. } => {
                (s.key_source.clone(), None, Some(fingerprint.clone()))
            }
            _ => (SshKeySource::Default, None, None),
        };
        (s.key_source, s.key_path, s.agent_key_fingerprint) = match s.auth_method {
            SshAuthMethod::Agent => agent(),
            SshAuthMethod::SecurityKey => file(),
            _ => match self.key_source {
                KEY_FILE => file(),
                KEY_AGENT => agent(),
                3 => (SshKeySource::Inherit, None, None),
                _ => (SshKeySource::Default, None, None),
            },
        };
        for v in [
            &mut s.startup_command,
            &mut s.proxy_jump,
            &mut s.proxy_command,
            &mut s.pkcs11_provider,
            &mut s.remote_path,
            &mut s.ssh_agent_socket,
        ] {
            trimmed(v);
        }
        s.custom_options = parse_custom_options(&self.options);
        s.keep_alive_interval = Some(self.keep_alive).filter(|v| *v > 0);
        s.keep_alive_count_max = s.keep_alive_interval.map(|_| self.keep_count);
        s.elevated = self.elevated.then(|| ElevatedCredentials {
            enabled: true,
            custom_prompts: self.elevated_prompts.lines().filter_map(some_text).collect(),
            delay_ms: self.elevated_delay,
        });
        s
    }
    pub fn build(&self, p: ProtocolType, port: u16) -> ProtocolConfig {
        match p {
            ProtocolType::Ssh => ProtocolConfig::Ssh(self.build_ssh()),
            ProtocolType::Sftp => ProtocolConfig::Sftp(SshConfig {
                backspace_sends: self.sftp_keys.0,
                delete_sends: self.sftp_keys.1,
                ..self.build_ssh()
            }),
            ProtocolType::Rdp => ProtocolConfig::Rdp(self.build_rdp()),
            ProtocolType::Vnc => {
                let mut v = self.vnc.clone();
                v.custom_args = parse_args(&self.args[A_VNC]);
                v.compression = v.compression.or(Some(6));
                v.quality = v.quality.or(Some(6));
                v.resolution = v
                    .desktop_size
                    .uses_stored_resolution()
                    .then(|| Resolution::new(self.vnc_size.0, self.vnc_size.1));
                ProtocolConfig::Vnc(v)
            }
            ProtocolType::Spice => {
                let mut s = self.spice.clone();
                s.unix_socket_path = self.spice_socket();
                if s.unix_socket_path.is_some() {
                    s.jump_host_id = None;
                }
                trimmed(&mut s.proxy);
                ProtocolConfig::Spice(s)
            }
            ProtocolType::Telnet => {
                let mut t = self.telnet.clone();
                t.custom_args = parse_args(&self.args[A_TELNET]);
                ProtocolConfig::Telnet(t)
            }
            ProtocolType::Serial => {
                let mut s = self.serial.clone();
                s.device = s.device.trim().to_string();
                s.custom_args = parse_args(&self.args[A_SERIAL]);
                ProtocolConfig::Serial(s)
            }
            ProtocolType::Kubernetes => {
                let mut k = self.k8s.clone();
                k.custom_args = parse_args(&self.args[A_K8S]);
                for v in [&mut k.context, &mut k.namespace, &mut k.pod, &mut k.container] {
                    trimmed(v);
                }
                k.busybox_image = some_text(&k.busybox_image).unwrap_or_else(|| "busybox:latest".into());
                ProtocolConfig::Kubernetes(k)
            }
            ProtocolType::Mosh => {
                let mut m = self.mosh.clone();
                m.ssh_port = Some(port).filter(|p| *p != 22);
                trimmed(&mut m.port_range);
                trimmed(&mut m.server_binary);
                ProtocolConfig::Mosh(m)
            }
            ProtocolType::Web => {
                let mut w = self.web.clone();
                for v in
                    [&mut w.browser, &mut w.user_agent, &mut w.socks_proxy_username, &mut w.socks_proxy_password_variable]
                {
                    trimmed(v);
                }
                w.socks_proxy = rustconn_core::protocol::normalize_socks_proxy(&self.socks).ok();
                ProtocolConfig::Web(w)
            }
            ProtocolType::WinRm => {
                let mut w = self.winrm.clone();
                w.custom_args = parse_args(&self.args[A_WINRM]);
                ProtocolConfig::WinRm(w)
            }
            ProtocolType::ZeroTrust => ProtocolConfig::ZeroTrust(ZeroTrustConfig {
                provider: self.provider,
                provider_config: tidy(self.zt().clone()),
                custom_args: parse_args(&self.zt_args),
            }),
        }
    }
    fn build_rdp(&self) -> RdpConfig {
        let mut r = self.rdp.clone();
        r.monitor_ids = parse_monitor_ids(&self.monitors).unwrap_or_default();
        r.resolution = r
            .external_display_mode
            .uses_stored_resolution()
            .then(|| Resolution::new(self.size.0, self.size.1));
        r.gateway = some_text(&self.gateway).map(|hostname| RdpGateway {
            hostname,
            port: self.gateway_port,
            username: some_text(&self.gateway_user),
        });
        let audio = r.audio_mode.unwrap_or(audio_of(&r));
        r.audio_redirect = audio.is_local_playback();
        r.audio_mode = Some(audio);
        let clip = r.clipboard_direction.unwrap_or(clipboard_of(&r));
        r.clipboard_enabled = clip.enabled();
        r.clipboard_direction = Some(clip);
        r.tls_security_level = Some(self.tls_level).filter(|l| *l != 2);
        r.kdc_proxy_url = rustconn_core::rdp_client::normalize_kdc_url(&self.kdc).ok().flatten();
        r.custom_args = parse_args(&self.args[A_RDP]);
        for v in [
            &mut r.load_balance_info,
            &mut r.remote_app_program,
            &mut r.remote_app_args,
            &mut r.remote_app_name,
        ] {
            trimmed(v);
        }
        r
    }

    // ---- pages --------------------------------------------------------------------------

    pub fn draw(&mut self, f: &mut Form, p: ProtocolType, own: Option<Uuid>, key: &Slot<PathBuf>, port: u16) {
        match p {
            ProtocolType::Ssh | ProtocolType::Sftp | ProtocolType::Mosh => self.ssh_page(f, p, own, key),
            ProtocolType::Rdp => self.rdp_page(f, own),
            ProtocolType::Vnc => self.vnc_page(f, own),
            ProtocolType::Spice => self.spice_page(f, own),
            ProtocolType::Telnet => {
                f.group("Connection", "⚠ Telnet transmits data in plain text. Use SSH for secure connections.", |f| {
                    f.entry_hint(
                        "Custom Arguments",
                        "Additional command-line arguments",
                        &mut self.args[A_TELNET],
                        "-e ^] -l user",
                    );
                });
                keyboard(f, &mut self.telnet.backspace_sends, &mut self.telnet.delete_sends);
            }
            ProtocolType::Serial => self.serial_page(f),
            ProtocolType::Kubernetes => self.k8s_page(f),
            ProtocolType::Web => self.web_page(f, own),
            ProtocolType::WinRm => {
                f.group("Connection", "Opens a PowerShell session using the evil-winrm client, which must be installed. Your password is answered at its prompt and never appears on a command line.", |f| {
                    f.switch("Use HTTPS", "Encrypts the connection. WinRM over HTTPS usually listens on port 5986", &mut self.winrm.use_ssl);
                    f.switch("Accept Invalid Certificates", "Needed for a self-signed certificate or a jump host when running scripts. Terminal sessions never verify it", &mut self.winrm.accept_invalid_certs);
                    jump(f, "Jump Host", "Tunnel WinRM through an SSH connection", own, &mut self.winrm.jump_host_id);
                    f.entry_hint("Custom Arguments", "Additional command-line arguments", &mut self.args[A_WINRM], "-s /path/to/scripts");
                });
            }
            ProtocolType::ZeroTrust => self.zt_page(f),
        }
        let _ = port;
    }
    fn ssh_page(&mut self, f: &mut Form, p: ProtocolType, own: Option<Uuid>, key: &Slot<PathBuf>) {
        if let Some(k) = self.agent_keys.done() {
            self.keys = Some(k);
        }
        let (ssh, mosh) = (p == ProtocolType::Ssh, p == ProtocolType::Mosh);
        if mosh {
            f.group("MOSH Settings", "Configure UDP port range and prediction behavior.", |f| {
                f.opt_entry_hint("Port Range", "UDP port range for MOSH (start:end)", &mut self.mosh.port_range, "60000:60010");
                let modes = [
                    (MoshPredictMode::Adaptive, i18n("Adaptive")),
                    (MoshPredictMode::Always, i18n("Always")),
                    (MoshPredictMode::Never, i18n("Never")),
                ];
                f.pick("Predict Mode", "Controls speculative local echo of keystrokes", &mut self.mosh.predict_mode, &modes);
                f.opt_entry_hint("Server Binary", "Path to mosh-server on the remote host (optional)", &mut self.mosh.server_binary, "/usr/bin/mosh-server");
            });
        }
        f.group("Authentication", "", |f| {
            let methods = [
                (SshAuthMethod::Password, i18n("Password")),
                (SshAuthMethod::PublicKey, i18n("Public Key")),
                (SshAuthMethod::KeyboardInteractive, i18n("Keyboard Interactive")),
                (SshAuthMethod::Agent, i18n("SSH Agent")),
                (SshAuthMethod::SecurityKey, i18n("Security Key (FIDO2)")),
            ];
            f.pick("Method", "How to authenticate with the server", &mut self.ssh.auth_method, &methods);
            let m = self.ssh.auth_method.clone();
            if matches!(m, SshAuthMethod::PublicKey | SshAuthMethod::KeyboardInteractive) {
                let sources = ["Default", "File", "Agent", "Inherit from group"].map(i18n);
                f.combo("Key Source", "Default tries ~/.ssh/id_rsa, id_ed25519, id_ecdsa automatically", &mut self.key_source, &sources);
            }
            let source = !matches!(m, SshAuthMethod::Password | SshAuthMethod::Agent | SshAuthMethod::SecurityKey);
            if m == SshAuthMethod::SecurityKey || source && self.key_source == KEY_FILE {
                let path = self.key_file.trim();
                let full = expand(path);
                let sub = if path.is_empty() || full.exists() {
                    i18n("Path to private key file")
                } else {
                    i18n("Key file not found")
                };
                f.path("Key File", &sub, &mut self.key_file, false);
            }
            if m == SshAuthMethod::Agent || source && self.key_source == KEY_AGENT {
                self.agent_row(f);
            }
            if ssh {
                f.enabled(own.is_some(), |f| {
                    let sub = if own.is_some() { "" } else { "Available after the connection is saved" };
                    if f.action("chevron-right", "Set Up Key Authentication…", sub)
                        && let Some(id) = own
                    {
                        super::super::key_setup::open_for_editor(id, key.clone());
                    }
                });
            }
        });
        f.group("Connection", "", |f| {
            jump(f, "Jump Host", "Connect via another SSH connection", own, &mut self.ssh.jump_host_id);
            f.opt_entry_hint("ProxyJump", "Jump host for tunneling (-J)", &mut self.ssh.proxy_jump, "user@jumphost");
            f.opt_entry_hint("ProxyCommand", "Custom proxy command (e.g., for .onion hosts)", &mut self.ssh.proxy_command, "ncat --proxy 127.0.0.1:9050 --proxy-type socks5 %h %p");
            let quic = rustconn_core::ssh_tunnel::QUIC_SSH_PROXY_COMMAND;
            if f.row_button(
                "Fill ProxyCommand with the QUIC (quicssh) preset",
                &i18n_f("QUIC (quicssh) preset: fills the ProxyCommand with “{}”", &[quic]),
                "Fill",
            ) {
                self.ssh.proxy_command = Some(quic.to_string());
                f.changed = true;
            }
            f.switch("Use Only Specified Key", "Prevents trying other keys (IdentitiesOnly)", &mut self.ssh.identities_only);
            f.switch("Connection Multiplexing", "Reuse connections (ControlMaster)", &mut self.ssh.use_control_master);
            f.number("Keep-Alive Interval", "Seconds between keep-alive packets (0 = disabled)", &mut self.keep_alive, (0, 3600), 1);
            f.number("Keep-Alive Count", "Disconnect after this many unanswered packets", &mut self.keep_count, (0, 100), 1);
        });
        f.group("Session", "", |f| {
            f.switch("Agent Forwarding", "Forward SSH agent to remote host (-A)", &mut self.ssh.agent_forwarding);
            if self.ssh.agent_forwarding {
                f.action("triangle-alert", "While connected, the remote host can use the keys in your SSH agent, including keys RustConn unlocked.", "");
            }
            f.switch("Waypipe", "Wayland application forwarding via waypipe", &mut self.ssh.waypipe);
            f.switch("X11 Forwarding", "Forward X11 display to local host (-X)", &mut self.ssh.x11_forwarding);
            f.switch("Compression", "Enable compression for slow connections (-C)", &mut self.ssh.compression);
            f.switch("Verbose", "Show SSH debug output for troubleshooting (-v)", &mut self.ssh.verbose);
            let kernel = rustconn_core::connection::mptcp::is_mptcp_available();
            let tool = rustconn_core::connection::mptcp::is_mptcpize_available();
            let sub = match (kernel, tool) {
                (true, true) => "Use multiple network paths for mobility and aggregation (mptcpize run)",
                (true, false) => "Use multiple network paths for mobility and aggregation. Install mptcpize (mptcpd) to enable",
                _ => "Use multiple network paths (mptcpize run). Not available: kernel MPTCP is disabled",
            };
            f.enabled(kernel && tool || self.ssh.mptcp, |f| {
                f.switch("Multipath TCP", sub, &mut self.ssh.mptcp);
            });
            f.opt_entry_hint("Startup Command", "Execute after connection established", &mut self.ssh.startup_command, &i18n("Command to run on connect"));
            f.entry_hint("Custom Options", "Key=Value, comma-separated (-o flags)", &mut self.options, "ServerAliveInterval=60, Compression=yes");
            let problem = self
                .ssh
                .ssh_agent_socket
                .as_deref()
                .and_then(|s| {
                    crate::dialogs::settings::socket_validation_message(rustconn_core::sftp::validate_socket_path(s))
                })
                .unwrap_or_else(|| i18n("Overrides global setting and auto-detected socket for this connection"));
            f.opt_entry_hint("SSH Agent Socket", &problem, &mut self.ssh.ssh_agent_socket, "");
            f.opt_entry_hint("PKCS#11 Provider", "Path to a PKCS#11 library for hardware-token login (e.g. /usr/lib64/libykcs11.so.2)", &mut self.ssh.pkcs11_provider, "");
            f.opt_entry_hint("SFTP Remote Directory", "Directory the SFTP file browser opens in. Leave empty to detect the home directory automatically.", &mut self.ssh.remote_path, "");
        });
        if ssh {
            f.group("Elevated Credentials", "Answer sudo, su and doas password prompts with this connection's password", |f| {
                f.switch("Inject Password at Escalation Prompts", "Only the active prompt line is answered, never a prompt left on screen", &mut self.elevated);
                f.enabled(self.elevated, |f| {
                    f.number("Delay Before Sending", "Milliseconds to wait after the prompt appears — raise it for network equipment", &mut self.elevated_delay, (0, 5000), 10);
                    f.area("Custom Prompt Patterns", &mut self.elevated_prompts, 3);
                });
            });
        }
        match p {
            ProtocolType::Mosh => keyboard(f, &mut self.mosh.backspace_sends, &mut self.mosh.delete_sends),
            ProtocolType::Ssh => keyboard(f, &mut self.ssh.backspace_sends, &mut self.ssh.delete_sends),
            _ => {}
        }
        if !mosh {
            self.forwards(f);
        }
    }
    fn agent_row(&mut self, f: &mut Form) {
        if self.keys.is_none() && !self.agent_keys.busy {
            let m = SshAgentManager::from_env();
            self.agent_keys.start(move || match m.get_status_timeout(std::time::Duration::from_secs(5)) {
                Ok(s) if s.running => s.keys,
                _ => vec![],
            });
        }
        let Some(keys) = &self.keys else {
            f.info("Key", &i18n("Loading agent keys…"));
            return;
        };
        if keys.is_empty() {
            let saved = match &self.ssh.key_source {
                SshKeySource::Agent { comment, .. } => comment.clone(),
                _ => i18n("No keys loaded"),
            };
            f.info("Key", &saved);
            return;
        }
        let mut at = match &self.ssh.key_source {
            SshKeySource::Agent { fingerprint, comment } => keys
                .iter()
                .position(|k| k.fingerprint == *fingerprint || k.comment == *comment)
                .unwrap_or(0),
            _ => 0,
        };
        let names: Vec<String> = keys.iter().map(key_label).collect();
        f.combo("Key", "Select from SSH agent", &mut at, &names);
        let k = &keys[at];
        self.ssh.key_source = SshKeySource::Agent { fingerprint: k.fingerprint.clone(), comment: k.comment.clone() };
    }
    fn forwards(&mut self, f: &mut Form) {
        f.group("Port Forwarding", "Forward ports through the SSH tunnel", |f| {
            let mut gone = None;
            for (i, pf) in self.ssh.port_forwards.iter().enumerate() {
                let b = [("trash-2", "Remove this port forward")];
                if f.item(("pf", i), "arrow-up-down", &pf.display_summary(), "", &[], &b, false).button.is_some() {
                    gone = Some(i);
                }
            }
            if let Some(i) = gone {
                self.ssh.port_forwards.remove(i);
                f.changed = true;
            }
            let n = &mut self.forward;
            let kinds = [
                (PortForwardDirection::Local, i18n("Local (-L)")),
                (PortForwardDirection::Remote, i18n("Remote (-R)")),
                (PortForwardDirection::Dynamic, i18n("Dynamic (-D)")),
            ];
            f.pick("Direction", "Type of port forwarding", &mut n.direction, &kinds);
            f.number("Local Port", "Port to bind locally", &mut n.local_port, (0, 65535), 1);
            let dynamic = n.direction == PortForwardDirection::Dynamic;
            if !dynamic {
                f.entry_hint("Remote Host", "Destination host on the remote side", &mut n.remote_host, "localhost");
                f.number("Remote Port", "Destination port on the remote side", &mut n.remote_port, (0, 65535), 1);
            }
            let ready = n.local_port > 0 && (dynamic || n.remote_port > 0);
            let taken = self.ssh.port_forwards.iter().any(|p| p.local_port == n.local_port);
            self.forward_error = if taken && ready { i18n("Port already in use") } else { String::new() };
            f.enabled(ready && !taken, |f| {
                if f.row_button("Add Forward", &self.forward_error, "Add") {
                    let mut pf = n.clone();
                    if dynamic {
                        (pf.remote_host, pf.remote_port) = (String::new(), 0);
                    } else if pf.remote_host.trim().is_empty() {
                        pf.remote_host = "localhost".into();
                    }
                    self.ssh.port_forwards.push(pf);
                    (n.local_port, n.remote_port) = (0, 0);
                    n.remote_host.clear();
                    f.changed = true;
                }
            });
        });
    }
    fn rdp_page(&mut self, f: &mut Form, own: Option<Uuid>) {
        let r = &mut self.rdp;
        let embedded = r.client_mode == RdpClientMode::Embedded;
        f.group("Display", "", |f| {
            f.pick("Client Mode", "Embedded renders in tab, External opens separate window", &mut r.client_mode, &named_ref(RdpClientMode::all(), |v| v.display_name()));
            f.pick("Performance Mode", "Quality/speed tradeoff for image rendering and visual effects", &mut r.performance_mode, &named(RdpPerformanceMode::all(), RdpPerformanceMode::display_name));
            if embedded {
                let modes = [
                    (GraphicsMode::Auto, i18n("Automatic")),
                    (GraphicsMode::Legacy, i18n("Legacy (Compatible)")),
                    (GraphicsMode::RemoteFx, i18n("RemoteFX")),
                ];
                f.pick("Graphics Pipeline", "Automatic uses GFX/H.264 when available. Legacy for older servers.", &mut r.graphics_mode, &modes);
            }
            f.pick("External Window", "Size of the separate window, also used when embedded mode falls back", &mut r.external_display_mode, &named(RdpDisplayMode::all(), RdpDisplayMode::display_name));
            f.entry_hint("Monitors", "Numbers for the external client, comma-separated; empty uses the current monitor", &mut self.monitors, &i18n("e.g. 0,1"));
            if r.external_display_mode.uses_stored_resolution() {
                f.number("Resolution: Width", "Width × Height in pixels", &mut self.size.0, (640, 7680), 1);
                f.number("Resolution: Height", "Width × Height in pixels", &mut self.size.1, (480, 4320), 1);
            }
            let depths = [
                (None, i18n("Negotiate (server default)")),
                (Some(32), i18n("32-bit (True Color)")),
                (Some(24), i18n("24-bit")),
                (Some(16), i18n("16-bit (High Color)")),
                (Some(15), i18n("15-bit")),
                (Some(8), i18n("8-bit")),
            ];
            f.pick("Color Depth", "Higher values provide better quality", &mut r.color_depth, &depths);
            f.pick("Display Scale", "HiDPI scaling for the session", &mut r.scale_override, &named(ScaleOverride::all(), ScaleOverride::display_name));
            if embedded {
                f.action("info", "Dynamic Resolution", "Embedded mode automatically matches window size");
            }
        });
        f.group("Features", "", |f| {
            let mut audio = r.audio_mode.unwrap_or(audio_of(r));
            f.pick("Audio", "Where the remote sound is played", &mut audio, &named(RdpAudioMode::all(), RdpAudioMode::display_name));
            r.audio_mode = Some(audio);
            f.pick("Server OS", "On Linux, hide the Windows admin tools and reconnect to resize. Auto reconnects once the server ignores a resize", &mut r.server_os, &named(RdpServerOs::all(), RdpServerOs::display_name));
            f.switch("Printer Redirection", "Share your local printer with the remote session", &mut r.printer_enabled);
            f.switch("Microphone", "Send the local microphone to the remote session", &mut r.microphone_enabled);
            f.switch(
                "Smart Cards",
                if embedded {
                    "Not used in Embedded mode. Set Client Mode to External RDP client."
                } else {
                    "Use local smart card readers in the remote session (External client, needs PC/SC)"
                },
                &mut r.smartcard_enabled,
            );
            let mut at = RdpKeyboardHook::index_of(r.keyboard_hook) as usize;
            let mut names = vec![i18n("Follow the app setting")];
            names.extend(["On this computer", "On the remote computer", "Only in full screen"].map(i18n));
            if f.combo("Windows Key Combinations", "Where shortcuts such as Alt+Tab and Super apply while the session has focus (Embedded client)", &mut at, &names) {
                r.keyboard_hook = RdpKeyboardHook::from_index(at as u32);
            }
            let max = rustconn_core::rdp_client::AUTO_RECONNECT_MAX_ATTEMPTS.to_string();
            f.switch("Reconnect Automatically", &i18n_f("Reconnect when the connection drops, up to {} attempts (Embedded client)", &[&max]), &mut r.auto_reconnect);
            let mut clip = r.clipboard_direction.unwrap_or(clipboard_of(r));
            f.pick("Clipboard Sharing", "Which way the clipboard synchronises with the remote", &mut clip, &named(RdpClipboardDirection::all(), RdpClipboardDirection::display_name));
            r.clipboard_direction = Some(clip);
            f.switch("Show Local Cursor", "Hide to avoid double cursor in embedded mode", &mut r.show_local_cursor);
            toolbar(f, &mut r.hide_floating_toolbar);
            f.switch("Mouse Jiggler", "Prevent idle disconnect by simulating mouse movement", &mut r.jiggler_enabled);
            f.enabled(r.jiggler_enabled, |f| {
                f.number("Jiggler Interval", "Seconds between mouse movements", &mut r.jiggler_interval_secs, (10, 600), 10);
            });
            f.number("Autotype Delay", "Milliseconds between keystrokes (increase for Citrix)", &mut r.autotype_delay_ms, (5, 200), 5);
            f.number("Autotype Initial Delay", "Milliseconds to wait before typing starts", &mut r.autotype_initial_delay_ms, (0, 5000), 100);
            f.enabled(!r.smart_sizing, |f| {
                f.switch("Dynamic resolution", "Resize the remote desktop to match the window (External client). Turn off for legacy servers", &mut r.dynamic_resolution);
            });
            f.switch("Smart sizing", "Scale the remote screen to fit the window (External client). For servers that do not resize dynamically, such as KDE KRdp, or legacy servers on HiDPI displays. Overrides dynamic resolution", &mut r.smart_sizing);
            f.switch("Reconnect on Resize", "Full reconnect instead of dynamic resize (Embedded client). For legacy servers or fixed resolution", &mut r.reconnect_on_resize);
            mptcp(f, &mut r.mptcp);
            f.switch("FIDO2 Passkey Redirection", "Use local security keys in the remote session (External client, FreeRDP 3.x)", &mut r.fido2_enabled);
            f.switch("Admin/console session (/admin)", "Connect to the console/admin session (External client). Bypasses RDS CAL licensing", &mut r.admin_session);
            f.switch("View Only", "Start with keyboard and mouse input disabled. Embedded client only", &mut r.view_only);
            f.switch("Kerberos Authentication", "Required for AD \"Protected Users\"; Host must be the server's DNS name. Embedded client: Kerberos only, with the saved password. External client: FreeRDP tries Kerberos itself, and RemoteApp is no longer limited to NTLM", &mut r.kerberos_enabled);
            f.enabled(r.kerberos_enabled, |f| {
                f.entry_hint("KDC Address", "Optional. A domain controller name or IP address, a tcp:// or udp:// address, or an https:// KDC proxy URL. Leave empty to find it automatically. The External client uses only an https://…/KdcProxy proxy and otherwise follows the system Kerberos configuration.", &mut self.kdc, "");
            });
            f.switch("Disable NLA", "Skip Network Level Authentication (less secure)", &mut r.disable_nla);
            f.pick("Security Layer", "RDP/TLS for legacy servers (forces external FreeRDP)", &mut r.security_layer, &named(RdpSecurityLayer::all(), RdpSecurityLayer::display_name));
            viewer(f, "FreeRDP client", "External client binary. Automatic picks the best available", &self.freerdp, &mut r.freerdp_client_override);
            if matches!(r.security_layer, RdpSecurityLayer::Rdp | RdpSecurityLayer::Tls) {
                f.number("TLS Security Level", "0 = legacy (Win7/2012), 2 = default, 5 = strict", &mut self.tls_level, (0, 5), 1);
            }
            f.switch("Accept Certificate", "Accept changed/self-signed certificates (removes stored fingerprint)", &mut r.ignore_certificate);
            f.entry_hint("RDP Gateway", "Remote Desktop Gateway server", &mut self.gateway, &i18n("gateway.example.com"));
            if !self.gateway.trim().is_empty() {
                f.number("Gateway Port", "Default: 443", &mut self.gateway_port, (1, 65535), 1);
                f.entry_hint("Gateway Username", "If different from connection username", &mut self.gateway_user, &i18n("Same as connection username"));
            }
        });
        f.group("Connection", "", |f| {
            jump(f, "Jump Host", "Tunnel RDP through an SSH connection", own, &mut r.jump_host_id);
            f.opt_entry_hint("Broker Routing Value", "Connection broker routing value (loadbalanceinfo) from an .rdp file", &mut r.load_balance_info, "");
        });
        folders(f, &mut r.shared_folders);
        f.group("RemoteApp", "Launch a single application instead of full desktop (requires FreeRDP)", |f| {
            f.opt_entry_hint("Program", "Application alias (||name) or full path", &mut r.remote_app_program, &i18n("||notepad or C:\\Program Files\\app.exe"));
            if r.remote_app_program.as_deref().is_some_and(|p| !p.trim().is_empty()) {
                f.opt_entry_hint("Arguments", "Arguments passed to the remote application", &mut r.remote_app_args, &i18n("Command-line arguments"));
                f.opt_entry_hint("Display Name", "Shown in taskbar and window title", &mut r.remote_app_name, &i18n("Display name (optional)"));
                if self.freerdp.is_empty() {
                    f.action("triangle-alert", "⚠ FreeRDP not found", "RemoteApp requires FreeRDP. Install sdl-freerdp3, xfreerdp, or wlfreerdp.");
                }
            }
        });
        f.group("Advanced", "", |f| {
            let mut at = r.keyboard_layout.and_then(|k| KLIDS.iter().position(|l| l.0 == k)).unwrap_or(0);
            let names: Vec<String> = KLIDS.iter().map(|k| i18n(k.1)).collect();
            if f.combo("Keyboard Layout", "Layout sent to RDP server (Auto uses system setting)", &mut at, &names) {
                r.keyboard_layout = (at > 0).then(|| KLIDS[at].0);
            }
            f.entry_hint("Custom Arguments", "Extra FreeRDP command-line options", &mut self.args[A_RDP], &i18n("Additional command-line arguments"));
        });
    }
    fn vnc_page(&mut self, f: &mut Form, own: Option<Uuid>) {
        let v = &mut self.vnc;
        let embedded = v.client_mode == VncClientMode::Embedded;
        f.group("Display", "", |f| {
            f.pick("Client Mode", "Embedded renders in tab, External opens separate window", &mut v.client_mode, &named_ref(VncClientMode::all(), |m| m.display_name()));
            viewer(f, "VNC viewer", "External viewer binary. Automatic picks the best available", &self.viewers, &mut v.vnc_viewer_override);
            if f.pick("Performance Mode", "Quality/speed tradeoff for image rendering", &mut v.performance_mode, &named(VncPerformanceMode::all(), VncPerformanceMode::display_name)) {
                (v.compression, v.quality) = match v.performance_mode {
                    VncPerformanceMode::Quality => (Some(0), Some(9)),
                    VncPerformanceMode::Balanced => (Some(5), Some(5)),
                    VncPerformanceMode::Speed => (Some(9), Some(0)),
                };
            }
            let e = |s: &str| Some(s.to_string());
            let encodings = [
                (None, i18n("Auto")),
                (e("tight"), "Tight".into()),
                (e("zrle"), "ZRLE".into()),
                (e("hextile"), "Hextile".into()),
                (e("raw"), "Raw".into()),
                (e("copyrect"), "CopyRect".into()),
            ];
            f.pick("Encoding", "Preferred encoding method (overrides Performance Mode)", &mut v.encoding, &encodings);
            if embedded {
                f.pick("Desktop Size", "Fit to window resizes the server's desktop; Server size leaves it alone (embedded client only)", &mut v.desktop_size, &named(VncDesktopSize::all(), VncDesktopSize::display_name));
                if v.desktop_size.uses_stored_resolution() {
                    f.number("Resolution: Width", "Width × Height in pixels", &mut self.vnc_size.0, (320, 8192), 1);
                    f.number("Resolution: Height", "Width × Height in pixels", &mut self.vnc_size.1, (240, 8192), 1);
                }
                f.pick("Display Scale", "Override HiDPI scaling for embedded viewer", &mut v.scale_override, &named(ScaleOverride::all(), ScaleOverride::display_name));
            }
        });
        f.group("Quality", "", |f| {
            let (mut c, mut q) = (v.compression.unwrap_or(6), v.quality.unwrap_or(6));
            if f.number("Compression", "0 (none) to 9 (maximum)", &mut c, (0, 9), 1) {
                v.compression = Some(c);
            }
            if f.number("Quality", "0 (lowest) to 9 (highest)", &mut q, (0, 9), 1) {
                v.quality = Some(q);
            }
        });
        f.group("Features", "", |f| {
            f.switch("View-Only Mode", "Disable keyboard and mouse input", &mut v.view_only);
            f.switch("Scale Display", "Fit remote desktop to window size", &mut v.scaling);
            f.switch("Clipboard Sharing", "Synchronize clipboard with remote", &mut v.clipboard_enabled);
            f.switch("Show Local Cursor", "Hide to avoid double cursor in embedded mode", &mut v.show_local_cursor);
            toolbar(f, &mut v.hide_floating_toolbar);
            f.switch("Accept Certificate", "Accept self-signed or untrusted TLS certificates from VNC server", &mut v.accept_certificate);
            mptcp(f, &mut v.mptcp);
            f.action("info", "Authentication", "VNC uses the connection password for authentication");
        });
        f.group("Connection", "", |f| {
            jump(f, "Jump Host", "Tunnel VNC through an SSH connection", own, &mut v.jump_host_id);
        });
        f.group("Advanced", "", |f| {
            f.entry_hint("Custom Arguments", "Extra command-line options for vncviewer", &mut self.args[A_VNC], &i18n("Additional arguments for external client"));
        });
    }
    fn spice_page(&mut self, f: &mut Form, own: Option<Uuid>) {
        let s = &mut self.spice;
        f.group("Security", "", |f| {
            f.switch("TLS Encryption", "Encrypt connection with TLS", &mut s.tls_enabled);
            f.enabled(s.tls_enabled, |f| {
                let sub = match &s.ca_cert_path {
                    Some(p) if !p.exists() => "File not found",
                    _ => "Certificate authority for TLS verification",
                };
                f.opt_path("CA Certificate", sub, &mut s.ca_cert_path, false);
                f.switch("Skip Verification", "Disable certificate verification (insecure)", &mut s.skip_cert_verify);
            });
        });
        f.group("Features", "", |f| {
            const UNUSED: &str = "Not used by the external viewer (remote-viewer)";
            f.switch("USB Redirection", "Forward USB devices to remote", &mut s.usb_redirection);
            f.switch("Clipboard Sharing", UNUSED, &mut s.clipboard_enabled);
            let kinds = [
                (Some(SpiceImageCompression::Auto), i18n("Auto")),
                (Some(SpiceImageCompression::Off), i18n("Off")),
                (Some(SpiceImageCompression::Glz), "GLZ".into()),
                (Some(SpiceImageCompression::Lz), "LZ".into()),
                (Some(SpiceImageCompression::Quic), "QUIC".into()),
            ];
            s.image_compression = s.image_compression.or(Some(SpiceImageCompression::Auto));
            f.pick("Image Compression", UNUSED, &mut s.image_compression, &kinds);
            f.opt_entry_hint("SPICE Proxy", "Proxy URL for tunnelled connections (e.g. Proxmox VE)", &mut s.proxy, &i18n("http://proxy:3128"));
            f.switch("Show Local Cursor", UNUSED, &mut s.show_local_cursor);
        });
        folders(f, &mut s.shared_folders);
        f.group("Connection", "", |f| {
            f.switch("Unix Socket", "Connect via local unix socket instead of network", &mut self.socket);
            f.enabled(self.socket, |f| {
                f.path("Socket Path", "Path to SPICE unix socket file", &mut self.socket_path, false);
            });
            f.enabled(!self.socket, |f| {
                jump(f, "Jump Host", "Tunnel SPICE through an SSH connection", own, &mut s.jump_host_id);
            });
        });
    }
    fn serial_page(&mut self, f: &mut Form) {
        let s = &mut self.serial;
        let (about, example, arguments) = if cfg!(windows) {
            ("Serial uses PuTTY's plink as the terminal client.", "COM3", "-v")
        } else {
            (
                "Serial uses picocom as the terminal client. Ensure your user is in the 'dialout' group for device access.",
                "/dev/ttyUSB0",
                "--noreset --imap lfcrlf",
            )
        };
        f.group("Device", about, |f| {
            f.entry_hint("Device Path", "Path to the serial device", &mut s.device, example);
            let sub = match &self.devices {
                None if cfg!(windows) => i18n("Scan for COM ports"),
                None => i18n("Scan for ttyUSB, ttyACM, cu.* (macOS), and ttyS devices"),
                Some(d) if d.is_empty() => i18n("No serial devices found"),
                Some(d) => i18n_f("Found: {}", &[&d.join(", ")]),
            };
            if f.row_button("Auto-Detect", &sub, "Detect Devices") {
                let found = serial_devices();
                if let Some(d) = found.first() {
                    s.device.clone_from(d);
                }
                self.devices = Some(found);
            }
            f.entry_hint("Custom Arguments", "Additional picocom command-line arguments", &mut self.args[A_SERIAL], arguments);
        });
        f.group("Line Parameters", "Standard serial line configuration (default: 115200 8N1)", |f| {
            f.pick("Baud Rate", "Communication speed in bits per second", &mut s.baud_rate, &named(SerialBaudRate::all(), SerialBaudRate::display_name));
            f.pick("Data Bits", "Number of data bits per character", &mut s.data_bits, &named(SerialDataBits::all(), SerialDataBits::display_name));
            f.pick("Stop Bits", "Number of stop bits", &mut s.stop_bits, &named(SerialStopBits::all(), SerialStopBits::display_name));
            f.pick("Parity", "Error detection scheme", &mut s.parity, &named(SerialParity::all(), SerialParity::display_name));
            f.pick("Flow Control", "Data flow management method", &mut s.flow_control, &named(SerialFlowControl::all(), SerialFlowControl::display_name));
        });
        keyboard(f, &mut s.backspace_sends, &mut s.delete_sends);
    }
    fn k8s_page(&mut self, f: &mut Form) {
        let k = &mut self.k8s;
        f.group("Kubernetes", "Connect to pod shell via kubectl exec", |f| {
            let mut path = k.kubeconfig.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
            if f.path("Kubeconfig", "Path to kubeconfig file (default if empty)", &mut path, false) {
                k.kubeconfig = some_text(&path).map(PathBuf::from);
            }
            f.opt_entry_hint("Context", "Kubernetes context (current-context if empty)", &mut k.context, "my-cluster");
            let file = k
                .kubeconfig
                .as_ref()
                .map(|p| expand(&p.display().to_string()));
            let found = rustconn_core::protocol::read_kubeconfig_contexts(file.as_deref());
            if !found.names.is_empty() {
                let mut at = k
                    .context
                    .as_ref()
                    .and_then(|c| found.names.iter().position(|n| n == c))
                    .map_or(0, |i| i + 1);
                let mut names = vec![i18n("Current context")];
                if let Some(c) = &found.current {
                    names[0] = format!("{} ({c})", names[0]);
                }
                names.extend(found.names.iter().cloned());
                if f.combo("Choose a context from the kubeconfig", "", &mut at, &names) {
                    k.context = at.checked_sub(1).map(|i| found.names[i].clone());
                }
            }
            f.opt_entry_hint("Namespace", "Target namespace (default if empty)", &mut k.namespace, "default");
            f.enabled(!k.use_busybox, |f| {
                f.opt_entry_hint("Pod", "Pod name to exec into", &mut k.pod, "my-pod-abc123");
                f.opt_entry_hint("Container", "Container name (optional for single-container)", &mut k.container, "app");
            });
            let mut at = SHELLS.iter().position(|s| *s == k.shell).unwrap_or(0);
            if f.combo("Shell", "Shell to use inside the container", &mut at, &SHELLS) {
                k.shell = SHELLS[at].to_string();
            }
        });
        f.group("Temporary Pod", "Run a temporary pod instead of exec into existing", |f| {
            f.switch("Busybox Mode", "Creates a temporary pod with kubectl run", &mut k.use_busybox);
            f.enabled(k.use_busybox, |f| {
                f.entry_hint("Image", "Container image for temporary pod", &mut k.busybox_image, "busybox:latest");
            });
        });
        f.group("Advanced", "", |f| {
            f.entry_hint("Custom Arguments", "Additional kubectl arguments", &mut self.args[A_K8S], "--request-timeout=30s");
        });
    }
    fn web_page(&mut self, f: &mut Form, own: Option<Uuid>) {
        let w = &mut self.web;
        if w.browser_mode == WebBrowserMode::Embedded {
            // Embedded pages need WebKitGTK, which this build does not have.
            w.browser_mode = WebBrowserMode::System;
        }
        f.group("Browser Mode", "Choose how the URL is opened", |f| {
            let modes = [(WebBrowserMode::System, i18n("System")), (WebBrowserMode::Custom, i18n("Custom"))];
            f.pick("Mode", "How the URL is opened", &mut w.browser_mode, &modes);
        });
        if w.browser_mode == WebBrowserMode::Custom {
            f.group("Custom Browser", "Specify a browser command when Custom mode is selected.", |f| {
                f.opt_entry_hint("Browser Command", "Command or path to browser binary (e.g. firefox, chromium)", &mut w.browser, &i18n("Required for Custom mode"));
            });
        }
        f.group("SOCKS5 Proxy", "Browse through a SOCKS5 proxy: one RustConn opens over an SSH connection, or an existing one, not both. Enter an existing proxy's address as host:port. If it needs a login, enter a username and the secret variable that holds the password.", |f| {
            jump(f, "Tunnel Through SSH", "Browse via a SOCKS proxy over the chosen SSH connection", own, &mut w.tunnel_via);
            f.entry("Address", &mut self.socks);
            f.opt_entry("Username", &mut w.socks_proxy_username);
            f.opt_entry("Password Variable", &mut w.socks_proxy_password_variable);
        });
        f.group("General", "", |f| {
            f.switch("Private / Incognito Mode", "Open URL in a private browsing window (Firefox, Chrome, Brave)", &mut w.private_mode);
        });
    }
    fn zt_page(&mut self, f: &mut Form) {
        use ZeroTrustProviderConfig as C;
        let mut at = PROVIDERS.iter().position(|p| p.0 == self.provider).unwrap_or(0);
        f.group("Provider", "", |f| {
            if f.combo("Zero Trust Provider", "Select your identity-aware proxy service", &mut at, &PROVIDERS.map(|p| i18n(p.1))) {
                self.provider = PROVIDERS[at].0;
            }
        });
        let title = PROVIDERS[at].1;
        let text = match self.provider {
            ZeroTrustProvider::AwsSsm => "Connect via AWS Systems Manager",
            ZeroTrustProvider::GcpIap => "Connect via Identity-Aware Proxy",
            ZeroTrustProvider::AzureBastion => "Connect via Azure Bastion service",
            ZeroTrustProvider::AzureSsh => "Connect via Azure AD authentication",
            ZeroTrustProvider::OciBastion => "Connect via Oracle Cloud Bastion",
            ZeroTrustProvider::CloudflareAccess => "Connect via Cloudflare Zero Trust",
            ZeroTrustProvider::Teleport => "Connect via Gravitational Teleport",
            ZeroTrustProvider::TailscaleSsh => "Connect via Tailscale network",
            ZeroTrustProvider::Boundary => "Connect via Boundary proxy",
            ZeroTrustProvider::HoopDev => "Connect via Hoop.dev zero-trust gateway",
            ZeroTrustProvider::Generic => "Custom command for unsupported providers",
        };
        let c = &mut self.providers[at];
        f.group(title, text, |f| match c {
            C::AwsSsm(c) => {
                f.entry("Instance ID", &mut c.target);
                f.entry("AWS Profile", &mut c.profile);
                f.opt_entry("Region", &mut c.region);
            }
            C::GcpIap(c) => {
                f.entry("Instance Name", &mut c.instance);
                f.entry("Zone", &mut c.zone);
                f.opt_entry("Project", &mut c.project);
            }
            C::AzureBastion(c) => {
                f.entry("Target Resource ID", &mut c.target_resource_id);
                f.entry("Resource Group", &mut c.resource_group);
                f.entry("Bastion Name", &mut c.bastion_name);
            }
            C::AzureSsh(c) => {
                f.entry("VM Name", &mut c.vm_name);
                f.entry("Resource Group", &mut c.resource_group);
            }
            C::OciBastion(c) => {
                f.entry("Bastion OCID", &mut c.bastion_id);
                f.entry("Target OCID", &mut c.target_resource_id);
                f.entry("Target IP", &mut c.target_private_ip);
                let mut path = c.ssh_public_key_file.display().to_string();
                if f.path("SSH Public Key", "", &mut path, false) {
                    c.ssh_public_key_file = path.into();
                }
                f.number("Session TTL", "Session duration in seconds (default: 1800)", &mut c.session_ttl, (300, 10800), 300);
            }
            C::CloudflareAccess(c) => {
                f.entry("Hostname", &mut c.hostname);
            }
            C::Teleport(c) => {
                f.entry("Node Name", &mut c.host);
                f.opt_entry("Cluster", &mut c.cluster);
            }
            C::TailscaleSsh(c) => {
                f.entry("Tailscale Host", &mut c.host);
            }
            C::Boundary(c) => {
                f.entry("Target ID", &mut c.target);
                f.opt_entry("Controller Address", &mut c.addr);
            }
            C::HoopDev(c) => {
                f.entry("Connection Name", &mut c.connection_name);
                f.opt_entry("Gateway URL", &mut c.gateway_url);
                f.opt_entry("gRPC URL", &mut c.grpc_url);
            }
            C::Generic(c) => {
                f.entry_hint("Command Template", "Placeholders such as ${id} are taken from the local variables on the Data tab; ${host}, ${port}, ${username} and ${name} come from the connection itself", &mut c.command_template, "");
                f.switch("Keep Shell Open", "Run the command in a local shell that stays open afterwards", &mut c.keep_shell_open);
            }
        });
        f.group("Advanced", "", |f| {
            f.entry_hint("Custom Arguments", "Extra CLI options for the provider command", &mut self.zt_args, &i18n("Additional command-line arguments"));
        });
    }
}
fn tidy(c: ZeroTrustProviderConfig) -> ZeroTrustProviderConfig {
    use ZeroTrustProviderConfig as C;
    let mut c = c;
    let t = |v: &mut String| *v = v.trim().to_string();
    match &mut c {
        C::AwsSsm(c) => {
            t(&mut c.target);
            t(&mut c.profile);
            if c.profile.is_empty() {
                c.profile = "default".into();
            }
            trimmed(&mut c.region);
        }
        C::GcpIap(c) => {
            t(&mut c.instance);
            t(&mut c.zone);
            trimmed(&mut c.project);
        }
        C::AzureBastion(c) => {
            t(&mut c.target_resource_id);
            t(&mut c.resource_group);
            t(&mut c.bastion_name);
        }
        C::AzureSsh(c) => {
            t(&mut c.vm_name);
            t(&mut c.resource_group);
        }
        C::OciBastion(c) => {
            t(&mut c.bastion_id);
            t(&mut c.target_resource_id);
            t(&mut c.target_private_ip);
            if c.ssh_public_key_file.as_os_str().is_empty() {
                c.ssh_public_key_file = default_public_key();
            }
        }
        C::CloudflareAccess(c) => t(&mut c.hostname),
        C::Teleport(c) => {
            t(&mut c.host);
            trimmed(&mut c.cluster);
        }
        C::TailscaleSsh(c) => t(&mut c.host),
        C::Boundary(c) => {
            t(&mut c.target);
            trimmed(&mut c.addr);
        }
        C::HoopDev(c) => {
            t(&mut c.connection_name);
            trimmed(&mut c.gateway_url);
            trimmed(&mut c.grpc_url);
        }
        C::Generic(c) => t(&mut c.command_template),
    }
    c
}

fn audio_of(r: &RdpConfig) -> RdpAudioMode {
    if r.audio_redirect { RdpAudioMode::Local } else { RdpAudioMode::None }
}
fn clipboard_of(r: &RdpConfig) -> RdpClipboardDirection {
    if r.clipboard_enabled { RdpClipboardDirection::Both } else { RdpClipboardDirection::Off }
}
fn named_ref<T: Clone>(all: &[T], name: impl Fn(&T) -> &'static str) -> Vec<(T, String)> {
    all.iter().map(|v| (v.clone(), i18n(name(v)))).collect()
}
fn toolbar(f: &mut Form, hidden: &mut bool) {
    let mut on = !*hidden;
    f.switch("Session Toolbar", "Turn off to remove the floating toolbar and its reveal arrow. Ctrl+Alt+Del and the toolbar buttons go with it.", &mut on);
    *hidden = !on;
}
fn mptcp(f: &mut Form, on: &mut bool) {
    let sub = if rustconn_core::connection::mptcp::is_mptcp_available() {
        "Use multiple network paths for seamless mobility (Linux 5.6+, embedded mode only)"
    } else {
        "Multiple network paths (embedded mode only). Not available: kernel MPTCP is disabled"
    };
    f.switch("Multipath TCP", sub, on);
}
fn viewer(f: &mut Form, title: &str, sub: &str, found: &[String], v: &mut Option<String>) {
    let mut names = vec![i18n("Automatic")];
    names.extend(found.iter().cloned());
    if let Some(v) = v
        && !found.contains(v)
    {
        names.push(v.clone());
    }
    let mut at = v.as_ref().and_then(|v| names.iter().skip(1).position(|n| n == v)).map_or(0, |i| i + 1);
    if f.combo(title, sub, &mut at, &names) {
        *v = (at > 0).then(|| names[at].clone());
    }
}
fn jump(f: &mut Form, title: &str, sub: &str, own: Option<Uuid>, v: &mut Option<Uuid>) {
    let keep: Vec<Uuid> = v.iter().copied().collect();
    let hosts = jump_hosts(own, &keep);
    let mut at = hosts.iter().position(|h| h.0 == *v).unwrap_or(0);
    let names: Vec<&str> = hosts.iter().map(|h| h.1.as_str()).collect();
    if f.combo(title, sub, &mut at, &names) {
        *v = hosts[at].0;
    }
}
fn keyboard(f: &mut Form, b: &mut BackspaceSends, d: &mut DeleteSends) {
    f.group("Keyboard", "If Backspace or Delete is not recognised, try Backspace (^H) or Delete (^?) — devices that reject one default usually reject both", |f| {
        f.pick("Backspace sends", "What the Backspace key sends to the remote", b, &named(BackspaceSends::all(), BackspaceSends::display_name));
        f.pick("Delete sends", "What the Delete key sends to the remote", d, &named(DeleteSends::all(), DeleteSends::display_name));
    });
}
fn folders(f: &mut Form, all: &mut Vec<SharedFolder>) {
    if let Some(paths) = f.chosen("shared-folder") {
        for p in paths {
            let share_name = p.file_name().map_or_else(|| "Share".to_string(), |n| n.to_string_lossy().to_string());
            all.push(SharedFolder { local_path: p, share_name });
        }
        f.changed = true;
    }
    let add = f.group_with("Shared Folders", "Local folders accessible from remote session", Some(("plus", "Add")), |f| {
        let mut gone = None;
        for (i, s) in all.iter().enumerate() {
            let b = [("minus", "Remove")];
            if f.item(("share", i), "folder", &s.local_path.display().to_string(), &format!("→ {}", s.share_name), &[], &b, false)
                .button
                .is_some()
            {
                gone = Some(i);
            }
        }
        if all.is_empty() {
            f.info("No shared folders", "");
        }
        if let Some(i) = gone {
            all.remove(i);
            f.changed = true;
        }
    });
    if add {
        f.choose_files("shared-folder", true, false);
    }
}
fn key_label(k: &AgentKey) -> String {
    let n = k.comment.chars().count();
    let short = if n > 24 {
        let a: String = k.comment.chars().take(10).collect();
        let b: String = k.comment.chars().skip(n - 10).collect();
        format!("{a}…{b}")
    } else {
        k.comment.clone()
    };
    if short.is_empty() { k.key_type.clone() } else { format!("{short} ({})", k.key_type) }
}

/// The serial devices of this computer, best candidate first.
fn serial_devices() -> Vec<String> {
    #[cfg(windows)]
    {
        let out = std::process::Command::new("reg")
            .args(["query", r"HKLM\HARDWARE\DEVICEMAP\SERIALCOMM"])
            .output();
        com_ports(&out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default())
    }
    #[cfg(not(windows))]
    {
        let names = std::fs::read_dir("/dev")
            .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>())
            .unwrap_or_default();
        rank_serial_devices(names)
    }
}

/// The ports in the output of `reg query`, the one added last first: that is
/// the cable that was just plugged in.
#[cfg(any(windows, test))]
fn com_ports(output: &str) -> Vec<String> {
    let mut ports: Vec<(u32, String)> = output
        .lines()
        .filter_map(|l| l.split_whitespace().last())
        .filter_map(|p| Some((p.strip_prefix("COM")?.parse().ok()?, p.to_string())))
        .collect();
    ports.sort();
    ports.into_iter().rev().map(|(_, p)| p).collect()
}

/// The serial devices among `names` (entries of `/dev`), best candidate first.
///
/// USB adapters before built-in UARTs: a Linux machine typically exposes dozens
/// of `ttyS*` nodes whether or not a port exists, so a plain sort put
/// `/dev/ttyS0` ahead of the `/dev/ttyUSB0` the user just plugged in. Order:
/// `ttyUSB`, `ttyACM`, macOS `cu.usb*`, other `cu.*`, `ttyS`. macOS gets the
/// `cu.*` callout node, not `tty.*`: opening `tty.*` blocks until carrier
/// detect, which a console cable never raises. Within a class, numbered nodes
/// sort by number (`ttyUSB2` before `ttyUSB10`).
fn rank_serial_devices(names: impl IntoIterator<Item = String>) -> Vec<String> {
    const CLASSES: [&str; 5] = ["ttyUSB", "ttyACM", "cu.usb", "cu.", "ttyS"];

    let mut ranked: Vec<(usize, String, u64, String)> = names
        .into_iter()
        .filter_map(|name| {
            let class = CLASSES.iter().position(|prefix| name.starts_with(prefix))?;
            let stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
            let number = name[stem.len()..].parse().unwrap_or(0);
            Some((class, stem.to_string(), number, name))
        })
        .collect();
    ranked.sort();
    ranked
        .into_iter()
        .map(|(_, _, _, name)| format!("/dev/{name}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::prelude::v1::test;

    #[test]
    fn com_ports_are_read_from_the_registry() {
        let out = "\r\nHKEY_LOCAL_MACHINE\\HARDWARE\\DEVICEMAP\\SERIALCOMM\r\n    \\Device\\Serial0    REG_SZ    COM1\r\n    \\Device\\VCP0    REG_SZ    COM10\r\n";
        assert_eq!(super::com_ports(out), ["COM10", "COM1"]);
    }
}
