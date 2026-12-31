//! What the New Connection wizard has collected, and the connection it makes.
use std::path::PathBuf;

use rustconn_core::models::{
    Connection, ConnectionThemeOverride, ProtocolType, SshAuthMethod, ZeroTrustProvider,
};
use secrecy::SecretString;
use uuid::Uuid;

/// Partial connection data collected across wizard steps.
/// Used to transfer state between pages and to the full dialog.
#[derive(Debug, Clone, Default)]
pub struct PartialConnection {
    pub protocol: Option<ProtocolType>,
    pub name: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub username: Option<String>,
    pub password: Option<SecretString>,
    pub domain: Option<String>,
    pub auth_method: Option<SshAuthMethod>,
    pub key_path: Option<PathBuf>,
    pub jump_host_id: Option<Uuid>,
    /// Destination group from the Group row; `None` is the root.
    pub group_id: Option<Uuid>,
    pub theme_override: Option<ConnectionThemeOverride>,
    /// Emoji or icon name entered on the wizard's Authentication page, or
    /// inherited from the selected template.
    ///
    /// Carried here so it survives the hand-off to the full editor: without it
    /// "Advanced…" silently dropped an icon the user had already typed, while
    /// Save and Save & Connect kept it.
    pub icon: Option<String>,
    // Zero Trust
    pub zt_provider: Option<ZeroTrustProvider>,
    pub zt_command: Option<String>,
    /// Custom Command: keep a local shell open after the command ends.
    pub zt_keep_shell: bool,
    pub zt_field1: Option<String>,
    pub zt_field2: Option<String>,
    pub zt_field3: Option<String>,
    // Serial
    pub serial_device: Option<String>,
    pub serial_baud: Option<u32>,
    // Kubernetes
    pub k8s_context: Option<String>,
    pub k8s_namespace: Option<String>,
    pub k8s_pod: Option<String>,
    pub k8s_container: Option<String>,
    // Web
    pub url: Option<String>,
    // SPICE unix socket
    pub spice_unix_socket_path: Option<PathBuf>,
}

impl PartialConnection {
    /// Create a `PartialConnection` from an existing `Connection`.
    ///
    /// Extracts wizard-relevant fields from the full connection for
    /// "clone & modify" / "Duplicate via Wizard…" workflows.
    #[must_use]
    pub fn from_connection(conn: &Connection) -> Self {
        use rustconn_core::models::ProtocolConfig;

        let protocol = Some(conn.protocol);
        let name = Some(conn.name.clone());
        let host = Some(conn.host.clone());
        let port = Some(conn.port);
        let username = conn.username.clone();
        let domain = conn.domain.clone();
        let theme_override = conn.theme_override.clone();
        let icon = conn.icon.clone();

        let mut partial = Self {
            protocol,
            name,
            host,
            port,
            username,
            domain,
            group_id: conn.group_id,
            theme_override,
            icon,
            ..Default::default()
        };

        match &conn.protocol_config {
            ProtocolConfig::Ssh(cfg) | ProtocolConfig::Sftp(cfg) => {
                partial.auth_method = Some(cfg.auth_method.clone());
                partial.key_path = cfg.key_path.clone();
                partial.jump_host_id = cfg.jump_host_id;
            }
            ProtocolConfig::Mosh(cfg) => {
                partial.port = cfg.ssh_port.or(partial.port);
            }
            ProtocolConfig::Rdp(cfg) => {
                partial.jump_host_id = cfg.jump_host_id;
            }
            ProtocolConfig::Vnc(cfg) => {
                partial.jump_host_id = cfg.jump_host_id;
            }
            ProtocolConfig::Spice(cfg) => {
                partial.jump_host_id = cfg.jump_host_id;
                partial.spice_unix_socket_path = cfg.unix_socket_path.clone();
            }
            ProtocolConfig::Serial(cfg) => {
                partial.serial_device = Some(cfg.device.clone());
                partial.serial_baud = Some(cfg.baud_rate.value());
            }
            ProtocolConfig::Kubernetes(cfg) => {
                partial.k8s_context = cfg.context.clone();
                partial.k8s_namespace = cfg.namespace.clone();
                partial.k8s_pod = cfg.pod.clone();
                partial.k8s_container = cfg.container.clone();
            }
            ProtocolConfig::ZeroTrust(cfg) => {
                partial.zt_provider = Some(cfg.provider);
                match &cfg.provider_config {
                    rustconn_core::models::ZeroTrustProviderConfig::Generic(g) => {
                        partial.zt_command = Some(g.command_template.clone());
                        partial.zt_keep_shell = g.keep_shell_open;
                    }
                    rustconn_core::models::ZeroTrustProviderConfig::AwsSsm(c) => {
                        partial.zt_field1 = Some(c.target.clone());
                        partial.zt_field2 = c.region.clone();
                        partial.zt_field3 = Some(c.profile.clone());
                    }
                    rustconn_core::models::ZeroTrustProviderConfig::GcpIap(c) => {
                        partial.zt_field1 = Some(c.instance.clone());
                        partial.zt_field2 = Some(c.zone.clone());
                        partial.zt_field3 = c.project.clone();
                    }
                    rustconn_core::models::ZeroTrustProviderConfig::AzureBastion(c) => {
                        partial.zt_field1 = Some(c.target_resource_id.clone());
                        partial.zt_field2 = Some(c.resource_group.clone());
                        partial.zt_field3 = Some(c.bastion_name.clone());
                    }
                    rustconn_core::models::ZeroTrustProviderConfig::AzureSsh(c) => {
                        partial.zt_field1 = Some(c.vm_name.clone());
                        partial.zt_field2 = Some(c.resource_group.clone());
                    }
                    rustconn_core::models::ZeroTrustProviderConfig::CloudflareAccess(c) => {
                        partial.zt_field1 = Some(c.hostname.clone());
                    }
                    rustconn_core::models::ZeroTrustProviderConfig::Teleport(c) => {
                        partial.zt_field1 = Some(c.host.clone());
                        partial.zt_field2 = c.cluster.clone();
                    }
                    rustconn_core::models::ZeroTrustProviderConfig::TailscaleSsh(c) => {
                        partial.zt_field1 = Some(c.host.clone());
                    }
                    rustconn_core::models::ZeroTrustProviderConfig::Boundary(c) => {
                        partial.zt_field1 = Some(c.target.clone());
                        partial.zt_field2 = c.addr.clone();
                    }
                    rustconn_core::models::ZeroTrustProviderConfig::HoopDev(c) => {
                        partial.zt_field1 = Some(c.connection_name.clone());
                        partial.zt_field2 = c.gateway_url.clone();
                    }
                    rustconn_core::models::ZeroTrustProviderConfig::OciBastion(_) => {
                        // OCI Bastion has too many fields for wizard
                    }
                }
            }
            ProtocolConfig::Web(_) => {
                partial.url = Some(conn.host.clone());
            }
            ProtocolConfig::WinRm(cfg) => {
                partial.jump_host_id = cfg.jump_host_id;
            }
            ProtocolConfig::Telnet(_) => {}
        }

        partial
    }

    /// Generate an auto-name based on protocol and host/device/pod
    #[must_use]
    pub fn auto_name(&self) -> String {
        let proto_str = self.protocol.map(|p| p.to_string()).unwrap_or_default();

        if let Some(ref host) = self.host
            && !host.is_empty()
        {
            return format!("{proto_str}: {host}");
        }
        if let Some(ref device) = self.serial_device
            && !device.is_empty()
        {
            return format!("Serial: {device}");
        }
        if let Some(ref pod) = self.k8s_pod
            && !pod.is_empty()
        {
            let ns = self.k8s_namespace.as_deref().unwrap_or("default");
            return format!("k8s: {ns}/{pod}");
        }
        if let Some(ref url) = self.url
            && !url.is_empty()
        {
            let domain = url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"))
                .unwrap_or(url)
                .split('/')
                .next()
                .unwrap_or(url);
            return format!("Web: {domain}");
        }
        proto_str
    }

    /// Convert to a full `Connection` for pre-filling the Advanced dialog.
    ///
    /// Uses default values for fields not set in the partial data.
    #[must_use]
    pub fn to_connection(&self) -> Connection {
        use rustconn_core::models::ProtocolConfig;

        let protocol = self.protocol.unwrap_or(ProtocolType::Ssh);
        let host = self.host.clone().unwrap_or_default();
        let port = self.port.unwrap_or_else(|| protocol.default_port());
        let name = self
            .name
            .clone()
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| self.auto_name());

        let protocol_config = match protocol {
            ProtocolType::Ssh => {
                let mut cfg = rustconn_core::models::SshConfig::default();
                if let Some(ref method) = self.auth_method {
                    cfg.auth_method = method.clone();
                }
                if let Some(ref key) = self.key_path {
                    cfg.key_path = Some(key.clone());
                }
                if let Some(jump_id) = self.jump_host_id {
                    cfg.jump_host_id = Some(jump_id);
                }
                ProtocolConfig::Ssh(cfg)
            }
            ProtocolType::Mosh => {
                let cfg = rustconn_core::models::MoshConfig {
                    ssh_port: Some(port),
                    ..Default::default()
                };
                ProtocolConfig::Mosh(cfg)
            }
            ProtocolType::Sftp => {
                let mut cfg = rustconn_core::models::SshConfig::default();
                if let Some(ref method) = self.auth_method {
                    cfg.auth_method = method.clone();
                }
                if let Some(ref key) = self.key_path {
                    cfg.key_path = Some(key.clone());
                }
                if let Some(jump_id) = self.jump_host_id {
                    cfg.jump_host_id = Some(jump_id);
                }
                ProtocolConfig::Sftp(cfg)
            }
            ProtocolType::Rdp => {
                let mut cfg = rustconn_core::models::RdpConfig::default();
                if let Some(jump_id) = self.jump_host_id {
                    cfg.jump_host_id = Some(jump_id);
                }
                ProtocolConfig::Rdp(cfg)
            }
            ProtocolType::Vnc => {
                let mut cfg = rustconn_core::models::VncConfig::default();
                if let Some(jump_id) = self.jump_host_id {
                    cfg.jump_host_id = Some(jump_id);
                }
                ProtocolConfig::Vnc(cfg)
            }
            ProtocolType::Spice => {
                let mut cfg = rustconn_core::models::SpiceConfig::default();
                if let Some(jump_id) = self.jump_host_id {
                    cfg.jump_host_id = Some(jump_id);
                }
                cfg.unix_socket_path = self.spice_unix_socket_path.clone();
                ProtocolConfig::Spice(cfg)
            }
            ProtocolType::Telnet => {
                ProtocolConfig::Telnet(rustconn_core::models::TelnetConfig::default())
            }
            ProtocolType::WinRm => ProtocolConfig::WinRm(rustconn_core::models::WinRmConfig {
                jump_host_id: self.jump_host_id,
                ..Default::default()
            }),
            ProtocolType::Serial => {
                let mut cfg = rustconn_core::models::SerialConfig {
                    device: self.serial_device.clone().unwrap_or_default(),
                    ..Default::default()
                };
                if let Some(baud) = self.serial_baud {
                    cfg.baud_rate = match baud {
                        9600 => rustconn_core::models::SerialBaudRate::B9600,
                        19200 => rustconn_core::models::SerialBaudRate::B19200,
                        38400 => rustconn_core::models::SerialBaudRate::B38400,
                        57600 => rustconn_core::models::SerialBaudRate::B57600,
                        230_400 => rustconn_core::models::SerialBaudRate::B230400,
                        460_800 => rustconn_core::models::SerialBaudRate::B460800,
                        _ => rustconn_core::models::SerialBaudRate::B115200,
                    };
                }
                ProtocolConfig::Serial(cfg)
            }
            ProtocolType::Kubernetes => {
                let cfg = rustconn_core::models::KubernetesConfig {
                    context: self.k8s_context.clone(),
                    namespace: self.k8s_namespace.clone(),
                    pod: self.k8s_pod.clone(),
                    container: self.k8s_container.clone(),
                    ..Default::default()
                };
                ProtocolConfig::Kubernetes(cfg)
            }
            ProtocolType::Web => {
                // Web protocol stores URL in Connection.host
                ProtocolConfig::Web(rustconn_core::models::WebConfig::default())
            }
            ProtocolType::ZeroTrust => {
                let provider = self.zt_provider.unwrap_or(ZeroTrustProvider::Generic);
                let provider_config = Self::build_zt_provider_config(
                    provider,
                    self.zt_command.as_deref(),
                    self.zt_field1.as_deref(),
                    self.zt_field2.as_deref(),
                    self.zt_field3.as_deref(),
                    self.zt_keep_shell,
                );
                let cfg = rustconn_core::models::ZeroTrustConfig {
                    provider,
                    provider_config,
                    custom_args: Vec::new(),
                };
                ProtocolConfig::ZeroTrust(cfg)
            }
        };

        let mut conn = Connection::new(name, host, port, protocol_config);
        conn.username = self.username.clone();
        conn.domain = self.domain.clone();
        conn.group_id = self.group_id;
        if let Some(ref theme) = self.theme_override {
            conn.theme_override = Some(theme.clone());
        }
        if let Some(ref icon) = self.icon {
            conn.icon = Some(icon.clone());
        }
        // Mark the source as Vault when a usable password was typed, so the
        // Advanced dialog opens with the correct source pre-selected. The
        // password value itself is transferred separately by the caller.
        if self.has_storable_password() {
            conn.password_source = rustconn_core::models::PasswordSource::Vault;
        }
        // For Web protocol, store URL in host field
        if protocol == ProtocolType::Web
            && let Some(ref url) = self.url
        {
            conn.host = url.clone();
        }
        conn
    }

    /// Returns the typed password if it should be stored (non-empty and the
    /// auth method is not key/agent/security-key based).
    #[must_use]
    pub fn storable_password(&self) -> Option<SecretString> {
        if matches!(
            self.auth_method,
            Some(SshAuthMethod::PublicKey | SshAuthMethod::Agent | SshAuthMethod::SecurityKey)
        ) {
            return None;
        }
        self.password.clone().filter(|p| {
            use secrecy::ExposeSecret;
            !p.expose_secret().is_empty()
        })
    }

    /// Whether a storable password is present (see [`storable_password`]).
    ///
    /// [`storable_password`]: Self::storable_password
    #[must_use]
    pub fn has_storable_password(&self) -> bool {
        self.storable_password().is_some()
    }

    /// Build a `ZeroTrustProviderConfig` from wizard fields
    ///
    /// Delegates to `ZeroTrustProviderConfig::from_wizard_fields` in rustconn-core.
    #[must_use]
    pub fn build_zt_provider_config(
        provider: ZeroTrustProvider,
        command: Option<&str>,
        field1: Option<&str>,
        field2: Option<&str>,
        field3: Option<&str>,
        keep_shell: bool,
    ) -> rustconn_core::models::ZeroTrustProviderConfig {
        let mut config = rustconn_core::models::ZeroTrustProviderConfig::from_wizard_fields(
            provider, command, field1, field2, field3,
        );
        if let rustconn_core::models::ZeroTrustProviderConfig::Generic(ref mut generic) = config {
            generic.keep_shell_open = keep_shell;
        }
        config
    }
}

/// Zero Trust providers in the order of the wizard's provider list.
///
/// ponytail: the dialog's own list has another order and also offers OCI
/// Bastion, which the wizard cannot show; unify both behind one table if a
/// provider is added to either.
pub const ZT_WIZARD_PROVIDERS: [rustconn_core::models::ZeroTrustProvider; 10] = {
    use rustconn_core::models::ZeroTrustProvider::{
        AwsSsm, AzureBastion, AzureSsh, Boundary, CloudflareAccess, GcpIap, Generic, HoopDev,
        TailscaleSsh, Teleport,
    };
    [
        Generic,
        AwsSsm,
        GcpIap,
        AzureBastion,
        AzureSsh,
        CloudflareAccess,
        Teleport,
        TailscaleSsh,
        Boundary,
        HoopDev,
    ]
};

/// Position of `provider` in the wizard's provider list, `None` when the
/// wizard does not offer it (OCI Bastion).
pub fn zt_wizard_index(provider: rustconn_core::models::ZeroTrustProvider) -> Option<u32> {
    ZT_WIZARD_PROVIDERS
        .iter()
        .position(|p| *p == provider)
        .and_then(|index| u32::try_from(index).ok())
}

/// The Font Awesome brands icon of a Zero Trust provider, for the Icon row of
/// the Finish step. `None` for a provider Font Awesome has no mark for (and for
/// the generic Custom Command), which leaves the row as it is.
pub fn zt_provider_icon(provider: rustconn_core::models::ZeroTrustProvider) -> Option<&'static str> {
    use rustconn_core::models::ZeroTrustProvider::{
        AwsSsm, AzureBastion, AzureSsh, CloudflareAccess, GcpIap,
    };
    match provider {
        AwsSsm => Some("fa-brands-aws-symbolic"),
        GcpIap => Some("fa-brands-google-symbolic"),
        // Font Awesome has no Azure mark; the Microsoft one stands for it, as
        // on the New Connection card.
        AzureBastion | AzureSsh => Some("fa-brands-microsoft-symbolic"),
        CloudflareAccess => Some("fa-brands-cloudflare-symbolic"),
        _ => None,
    }
}

/// The group a new connection goes into by default, from the sidebar selection.
///
/// `selected` is the id of the selected sidebar item. A selected group gives
/// that group; a selected connection gives its group if that group still
/// exists; anything else, including no selection, gives the root (`None`).
#[must_use]
pub fn default_group(
    selected: Option<Uuid>,
    groups: &[rustconn_core::models::ConnectionGroup],
    connections: &[Connection],
) -> Option<Uuid> {
    let selected = selected?;
    if groups.iter().any(|g| g.id == selected) {
        return Some(selected);
    }
    connections
        .iter()
        .find(|c| c.id == selected)
        .and_then(|c| c.group_id)
        .filter(|group| groups.iter().any(|g| g.id == *group))
}

/// Whether the Connection Details page may go on. Most protocols need a
/// host; SPICE with a unix socket path connects through the socket instead.
pub fn details_valid(protocol: Option<ProtocolType>, host: &str, socket_text: &str) -> bool {
    match protocol {
        Some(
            ProtocolType::Serial
            | ProtocolType::Kubernetes
            | ProtocolType::Web
            | ProtocolType::ZeroTrust,
        ) => true,
        Some(ProtocolType::Spice) if socket_path_from_text(socket_text).is_some() => true,
        _ => !host.trim().is_empty(),
    }
}

/// Turns the wizard's SPICE socket text into a path; blank means none.
pub fn socket_path_from_text(text: &str) -> Option<PathBuf> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
}
