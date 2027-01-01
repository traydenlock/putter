//! Finds the programs that the Clients page lists.
use std::path::PathBuf;

use rustconn_core::protocol::ClientDetectionResult;

use crate::i18n::{i18n, i18n_f};

/// Client detection info for async loading
#[derive(Clone)]
pub struct ClientInfo {
    pub title: String,
    pub name: String,
    pub installed: bool,
    pub version: Option<String>,
    pub path: Option<String>,
    pub install_hint: InstallHint,
    /// For protocols with embedded support, show as available even without external client
    pub has_embedded: bool,
    /// Name of the embedded implementation
    pub embedded_name: Option<String>,
    /// Registry id for the Install... action, when the row has one.
    pub component_id: Option<&'static str>,
}

/// What a row says when its client is missing, kept in English until the row
/// is drawn: detection runs on a worker thread, translation on the GTK one.
#[derive(Clone)]
pub enum InstallHint {
    /// A sentence, translated with `i18n()` when shown. Each one shown has a
    /// marker in [`_install_hint_markers`] so `xgettext` sees it. Rows that
    /// have an Install... button leave it empty: the dialog carries the advice.
    Text(String),
}

impl InstallHint {
    fn text(hint: &str) -> Self {
        Self::Text(hint.to_owned())
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Self::Text(text) => text.is_empty(),
        }
    }

    pub fn translated(&self) -> String {
        match self {
            Self::Text(text) if text.is_empty() => String::new(),
            Self::Text(text) => i18n(text),
        }
    }
}

/// Detects all clients in a background thread with parallelized CLI checks
pub fn detect_all_clients(refresh: bool) -> (Vec<ClientInfo>, Vec<ClientInfo>, Vec<ClientInfo>) {
    // Run core and zero trust detection in parallel
    std::thread::scope(|s| {
        let core_handle = s.spawn(move || detect_core_clients(refresh));
        let zt_handle = s.spawn(detect_zerotrust_clients);
        let k8s_handle = s.spawn(detect_k8s_clients);

        let core_clients = core_handle.join().unwrap_or_default();
        let zerotrust_clients = zt_handle.join().unwrap_or_default();
        let k8s_clients = k8s_handle.join().unwrap_or_default();
        (core_clients, zerotrust_clients, k8s_clients)
    })
}

/// Detects core protocol clients (SSH, RDP, VNC, SPICE, Waypipe, WinRM, SFTP)
fn detect_core_clients(refresh: bool) -> Vec<ClientInfo> {
    let detection_result = if refresh {
        ClientDetectionResult::refresh_cached()
    } else {
        ClientDetectionResult::detect_cached()
    };

    let mut core_clients = Vec::with_capacity(7);

    // SSH - always embedded via VTE terminal
    core_clients.push(ClientInfo {
        title: "SSH Client".to_string(),
        name: detection_result.ssh.name.clone(),
        installed: detection_result.ssh.installed,
        version: detection_result.ssh.version.clone(),
        path: detection_result
            .ssh
            .path
            .as_ref()
            .map(|p| p.display().to_string()),
        install_hint: InstallHint::Text(
            detection_result
                .ssh
                .install_hint
                .clone()
                .unwrap_or_default(),
        ),
        has_embedded: true,
        embedded_name: Some("VTE Terminal".to_string()),
        component_id: Some("ssh"),
    });

    // RDP - embedded via IronRDP, external fallback to xfreerdp
    core_clients.push(ClientInfo {
        title: "RDP Client".to_string(),
        name: detection_result.rdp.name.clone(),
        installed: detection_result.rdp.installed,
        version: detection_result.rdp.version.clone(),
        path: detection_result
            .rdp
            .path
            .as_ref()
            .map(|p| p.display().to_string()),
        // The core probe knows the platform: `brew install freerdp` on macOS.
        install_hint: InstallHint::Text(
            detection_result
                .rdp
                .install_hint
                .clone()
                .unwrap_or_default(),
        ),
        has_embedded: true,
        embedded_name: Some("IronRDP".to_string()),
        component_id: Some("freerdp"),
    });

    // VNC - embedded via vnc-rs, external fallback to vncviewer
    core_clients.push(ClientInfo {
        title: "VNC Client".to_string(),
        name: detection_result.vnc.name.clone(),
        installed: detection_result.vnc.installed,
        version: detection_result.vnc.version.clone(),
        path: detection_result
            .vnc
            .path
            .as_ref()
            .map(|p| p.display().to_string()),
        install_hint: InstallHint::text("Optional: Install tigervnc-viewer (tigervnc) package"),
        has_embedded: true,
        embedded_name: Some("vnc-rs".to_string()),
        component_id: Some("vnc-viewer"),
    });

    // SPICE — external viewer only; the embedded spice-gtk client was removed in
    // 0.18.0. This used to run its own `which remote-viewer`, a third copy of the
    // probe that disagreed with the launcher's whenever `which` was missing and
    // said "not installed" for a viewer the session would have found (#303). It
    // now asks the same detector the launch does, host fallback included.
    let spice_viewer = rustconn_core::spice_client::detect_spice_viewer();
    // A host viewer carries a marker the user has no reason to read; show the
    // binary name and resolve its path on the host so the row is not blank.
    let spice_on_host = spice_viewer
        .as_deref()
        .and_then(|v| v.strip_prefix(rustconn_core::spice_client::HOST_VIEWER_PREFIX));
    let spice_name = spice_on_host
        .map(str::to_owned)
        .or_else(|| spice_viewer.clone())
        .unwrap_or_else(|| "remote-viewer".to_string());
    let spice_path = match spice_on_host {
        Some(binary) => rustconn_core::which::find_on_host(binary),
        None => spice_viewer
            .as_deref()
            .and_then(rustconn_core::which::find_in_path),
    };
    // Not probed for a host viewer: every `--version` run would be a
    // `flatpak-spawn` round trip, and the whole row set waits for the slowest
    // probe (detection runs on a worker thread, not the GTK main thread).
    let spice_version = if spice_on_host.is_some() {
        None
    } else {
        spice_path
            .as_deref()
            .and_then(|p| get_version(p, &["--version"]))
    };

    core_clients.push(ClientInfo {
        title: "SPICE Client".to_string(),
        name: spice_name,
        installed: spice_viewer.is_some(),
        version: spice_version,
        path: spice_path.map(|p| p.display().to_string()),
        install_hint: InstallHint::text(""),
        has_embedded: false,
        embedded_name: None,
        component_id: Some("spice"),
    });

    // Waypipe - Wayland application forwarding for SSH
    core_clients.push(ClientInfo {
        title: "Waypipe".to_string(),
        name: detection_result.waypipe.name.clone(),
        installed: detection_result.waypipe.installed,
        version: detection_result.waypipe.version.clone(),
        path: detection_result
            .waypipe
            .path
            .as_ref()
            .map(|p| p.display().to_string()),
        install_hint: InstallHint::text(""),
        has_embedded: false,
        embedded_name: None,
        component_id: Some("waypipe"),
    });

    // WinRM - external `evil-winrm` only. Looked up the way the launcher does it
    // (PATH, then the Flatpak host), so the row agrees with what a session finds.
    // The version is not probed: `evil-winrm` is a Ruby script and a host copy
    // would cost a `flatpak-spawn` round trip.
    let winrm = rustconn_core::protocol::locate_winrm_client();
    core_clients.push(ClientInfo {
        title: "WinRM Client".to_string(),
        name: rustconn_core::protocol::WINRM_CLIENT.to_string(),
        installed: winrm.is_some(),
        version: None,
        path: winrm.map(|client| match client {
            rustconn_core::protocol::WinRmClient::Local(path)
            | rustconn_core::protocol::WinRmClient::Host(path) => path.display().to_string(),
        }),
        install_hint: InstallHint::text(""),
        has_embedded: false,
        embedded_name: None,
        component_id: Some("evil-winrm"),
    });

    // SFTP - the app "Open SFTP" starts, found by the same lookup as the action.
    // No version: FileZilla and the file managers are GUI apps, so the suffix
    // label says where the choice came from instead.
    let sftp = sftp_client();
    core_clients.push(ClientInfo {
        title: "SFTP Client".to_string(),
        name: sftp
            .as_ref()
            .map_or_else(|| "FileZilla".to_string(), |(name, _, _)| name.clone()),
        installed: sftp.is_some(),
        version: sftp.as_ref().and_then(|(_, _, label)| label.clone()),
        path: sftp.map(|(_, path, _)| path.display().to_string()),
        install_hint: InstallHint::text("Install FileZilla to open SFTP in a file-transfer app"),
        has_embedded: false,
        embedded_name: None,
        component_id: None,
    });

    core_clients
}

/// The app "Open SFTP" would start: its name, its path and the suffix label.
/// The label is `Default: <app>` for the system's `sftp://` handler and the
/// app's name for a fallback, which tells the two apart without a new string.
fn sftp_client() -> Option<(String, std::path::PathBuf, Option<String>)> {
    #[cfg(not(target_os = "linux"))]
    {
        let client = crate::sftp_opener::installed_client()?;
        let name = client.name.to_string();
        Some((name.clone(), client.path, Some(name)))
    }
    #[cfg(target_os = "linux")]
    {
        use rustconn_core::sftp::SftpClientSource;
        let client = crate::sftp_linux::linux_client()?;
        let label = match client.source {
            SftpClientSource::SystemDefault => i18n_f("Default: {}", &[&client.name]),
            SftpClientSource::Fallback | SftpClientSource::XdgOpen => client.name.clone(),
        };
        Some((client.name, client.program, Some(label)))
    }
}

/// Detects zero trust CLI clients in parallel
fn detect_zerotrust_clients() -> Vec<ClientInfo> {
    // Titles and hints stay here (they are translated); the program name and its
    // version arguments come from the component registry by id.
    let zerotrust_configs: [(&str, &str, InstallHint); 10] = [
        ("AWS CLI", "aws", InstallHint::text("")),
        (
            "AWS SSM Plugin",
            "session-manager-plugin",
            InstallHint::text("Required for AWS SSM sessions"),
        ),
        ("Google Cloud CLI", "gcloud", InstallHint::text("")),
        ("Azure CLI", "az", InstallHint::text("")),
        ("OCI CLI", "oci", InstallHint::text("")),
        ("Cloudflare CLI", "cloudflared", InstallHint::text("")),
        ("Teleport CLI", "tsh", InstallHint::text("")),
        ("Tailscale CLI", "tailscale", InstallHint::text("")),
        ("Boundary CLI", "boundary", InstallHint::text("")),
        ("Hoop.dev CLI", "hoop", InstallHint::text("")),
    ];

    // Run all zero trust detections in parallel.
    // We must collect handles first to spawn all threads before joining.
    #[expect(
        clippy::needless_collect,
        reason = "intermediate Vec is required because the following loop borrows the source mutably"
    )]
    std::thread::scope(|s| {
        let handles: Vec<_> = zerotrust_configs
            .iter()
            .map(|(title, id, install_hint)| {
                s.spawn(move || {
                    let Some(binary) = registry_binary(id) else {
                        return ClientInfo {
                            title: (*title).to_string(),
                            name: (*id).to_string(),
                            installed: false,
                            version: None,
                            path: None,
                            install_hint: install_hint.clone(),
                            has_embedded: false,
                            embedded_name: None,
                            component_id: Some(*id),
                        };
                    };
                    let (command, version_arg) = (binary.name, binary.version_args);
                    let mut command_path = find_command(command);
                    let version = command_path
                        .as_ref()
                        .and_then(|p| get_version_with_env(p, version_arg, command));
                    // No version may just mean unparseable output; only then pay
                    // for a second run to tell that apart from a dead wrapper.
                    if version.is_none()
                        && command_path
                            .as_ref()
                            .is_some_and(|p| !is_runnable(p, version_arg))
                    {
                        command_path = None;
                    }
                    let installed = command_path.is_some();
                    let path_str = command_path.as_ref().map(|p| p.display().to_string());

                    ClientInfo {
                        title: (*title).to_string(),
                        name: command.to_string(),
                        installed,
                        version,
                        path: path_str,
                        install_hint: install_hint.clone(),
                        has_embedded: false,
                        embedded_name: None,
                        component_id: Some(*id),
                    }
                })
            })
            .collect();

        handles
            .into_iter()
            .map(|h| {
                h.join().unwrap_or_else(|_| ClientInfo {
                    title: String::new(),
                    name: String::new(),
                    installed: false,
                    version: None,
                    path: None,
                    install_hint: InstallHint::text(""),
                    has_embedded: false,
                    embedded_name: None,
                    component_id: None,
                })
            })
            .collect()
    })
}

/// Detects Kubernetes / container orchestration CLI clients
fn detect_k8s_clients() -> Vec<ClientInfo> {
    let Some(binary) = registry_binary("kubectl") else {
        return Vec::new();
    };
    let command_path = find_command(binary.name);
    let installed = command_path.is_some();
    let version = command_path.as_ref().and_then(|p| {
        let extended_path = rustconn_core::cli_download::get_extended_path();
        // The registry's arguments: `version --client` (`--short` was removed
        // in kubectl v1.28). Output format: "Client Version: v1.36.0"
        let output = std::process::Command::new(p)
            .args(binary.version_args)
            .env("PATH", &extended_path)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .output()
            .ok()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        // Extract version from "Client Version: vX.Y.Z"
        stdout.lines().find_map(|line| {
            line.strip_prefix("Client Version:")
                .map(|v| v.trim().to_string())
                .filter(|s| !s.is_empty())
        })
    });
    let path_str = command_path.as_ref().map(|p| p.display().to_string());

    vec![ClientInfo {
        title: "kubectl".to_string(),
        name: binary.name.to_string(),
        installed,
        version,
        path: path_str,
        install_hint: InstallHint::text(""),
        has_embedded: false,
        embedded_name: None,
        component_id: Some("kubectl"),
    }]
}

/// The registry's first binary for component `id`.
fn registry_binary(id: &str) -> Option<&'static rustconn_core::protocol::Binary> {
    rustconn_core::protocol::component_spec(id)?
        .binaries
        .first()
}

/// Finds a command in the managed CLI directory or the shared resolver's
/// search path, which ends with `~/bin`, `~/.local/bin` and `~/.cargo/bin`.
///
/// A sandbox has no system copy, so the managed dir stays first there.
/// Natively the shared resolver is system-first and falls back to the managed
/// dir only when the system has no such tool.
fn find_command(command: &str) -> Option<PathBuf> {
    if rustconn_core::is_sandboxed()
        && let Some(path) = find_in_flatpak_cli_dir(command)
    {
        return Some(path);
    }

    // PATH, plus the sandbox and Homebrew directories the shared resolver knows
    // about. Resolved in process rather than by spawning `which` (#303).
    if let Some(path) = rustconn_core::which::find_in_path(command) {
        return Some(path);
    }

    // Component-specific layouts (custom installers) that are not on the
    // managed search path.
    find_in_flatpak_cli_dir(command)
}

/// Finds a command in Flatpak CLI installation directory
fn find_in_flatpak_cli_dir(command: &str) -> Option<PathBuf> {
    // Get CLI install directory from rustconn_core
    let cli_dir = rustconn_core::cli_download::get_cli_install_dir()?;

    // Check if the component is registered and find its binary
    if let Some(component) = rustconn_core::cli_download::get_component(command)
        && let Some(path) = component.find_installed_binary()
    {
        return Some(path);
    }

    // Also search common subdirectories in CLI dir
    // pip-installed CLIs (az, oci) are in python/bin
    // AWS CLI v2 is in aws-cli/bin or aws-cli/v2/current/bin
    // SSM Plugin is in ssm-plugin/usr/local/sessionmanagerplugin/bin
    let search_dirs = [
        cli_dir.join("python/bin"),
        cli_dir.join("aws-cli/bin"),
        cli_dir.join("aws-cli/v2/current/bin"),
        cli_dir.join("ssm-plugin/usr/local/sessionmanagerplugin/bin"),
        cli_dir.join("google-cloud-sdk/bin"),
        cli_dir.join("teleport"),
        cli_dir.join("tailscale"),
        cli_dir.join("cloudflared"),
        cli_dir.join("boundary"),
        cli_dir.join("bitwarden"),
        cli_dir.join("1password"),
        cli_dir.join("proton-pass"),
        cli_dir.join("tigervnc"),
        cli_dir.join("tigervnc/usr/bin"),
        cli_dir.join("kubectl"),
        cli_dir.join("hoop"),
    ];

    for dir in &search_dirs {
        let path = dir.join(command);
        if path.exists() {
            return Some(path);
        }
    }

    // Recursive search in CLI dir (limited depth)
    rustconn_core::cli_download::find_binary_recursive(&cli_dir, command, 5)
}

/// Gets version output from a command and parses it
fn get_version(command_path: &std::path::Path, version_args: &[&str]) -> Option<String> {
    get_version_with_env(command_path, version_args, "")
}

/// CLI version check timeout (6 seconds)
///
/// Some CLIs (gcloud, az, oci) load Python runtimes and can take 3-5 seconds.
/// This timeout prevents a single slow CLI from blocking the entire detection.
const VERSION_CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6);

/// Gets version output from a command with proper environment setup and timeout
fn get_version_with_env(
    command_path: &std::path::Path,
    version_args: &[&str],
    command_name: &str,
) -> Option<String> {
    // Build command with extended PATH for Flatpak CLI tools
    let extended_path = rustconn_core::cli_download::get_extended_path();

    let mut cmd = std::process::Command::new(command_path);
    cmd.args(version_args)
        .env("PATH", &extended_path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    // In a sandbox, pip/cloud CLIs need their config dir redirected to a
    // writable location (host dirs are read-only or absent under confinement).
    if rustconn_core::flatpak::is_flatpak() {
        match command_name {
            "az" => {
                if let Some(dir) = rustconn_core::flatpak::get_flatpak_azure_config_dir() {
                    cmd.env("AZURE_CONFIG_DIR", dir);
                }
            }
            "oci" => {
                if let Some(dir) = rustconn_core::flatpak::get_flatpak_oci_config_dir() {
                    cmd.env("OCI_CLI_CONFIG_FILE", dir.join("config"));
                }
            }
            "gcloud" => {
                if let Some(dir) = rustconn_core::flatpak::get_flatpak_gcloud_config_dir() {
                    cmd.env("CLOUDSDK_CONFIG", dir);
                }
            }
            _ => {}
        }
    } else if rustconn_core::is_snap() {
        match command_name {
            "az" => {
                if let Some(dir) = rustconn_core::snap::get_snap_azure_config_dir() {
                    cmd.env("AZURE_CONFIG_DIR", dir);
                }
            }
            "oci" => {
                if let Some(dir) = rustconn_core::snap::get_snap_oci_config_dir() {
                    cmd.env("OCI_CLI_CONFIG_FILE", dir.join("config"));
                }
            }
            "gcloud" => {
                if let Some(dir) = rustconn_core::snap::get_snap_gcloud_config_dir() {
                    cmd.env("CLOUDSDK_CONFIG", dir);
                }
            }
            _ => {}
        }
    }

    let child = cmd.spawn().ok()?;
    let output =
        match rustconn_core::proc::wait_bounded(child, VERSION_CHECK_TIMEOUT, "client --version")
            .ok()?
        {
            rustconn_core::proc::Waited::Exited(output) => output,
            rustconn_core::proc::Waited::TimedOut => {
                return Some("installed (timeout)".to_string());
            }
        };

    // 126/127 is the shell saying the command could not be run at all — a
    // wrapper script whose target is gone (`/usr/local/bin/tailscale` left
    // behind after Tailscale.app was removed). Its stderr is an error message,
    // not a version string, so it must not be shown as one.
    if is_unrunnable_exit(output.status.code()) {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    let version_str = if stdout.trim().is_empty() {
        stderr.to_string()
    } else {
        stdout.to_string()
    };

    // Use command name if provided, otherwise extract from path
    let cmd_name = if command_name.is_empty() {
        command_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
    } else {
        command_name
    };

    parse_version_output(cmd_name, &version_str)
        .or_else(|| read_installed_version_file(command_name))
}

/// Whether an exit code is the shell's "cannot execute" (126) or "not found" (127).
const fn is_unrunnable_exit(code: Option<i32>) -> bool {
    matches!(code, Some(126 | 127))
}

/// Runs a found CLI once to check it can actually execute.
///
/// A path on disk is not proof of a working install: a wrapper script can
/// outlive the program it launches. Used to mark such a client "Not found"
/// instead of installed with an error message for a version.
fn is_runnable(command_path: &std::path::Path, version_args: &[&str]) -> bool {
    let Ok(child) = std::process::Command::new(command_path)
        .args(version_args)
        .env("PATH", rustconn_core::cli_download::get_extended_path())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return false;
    };
    match rustconn_core::proc::wait_bounded(child, VERSION_CHECK_TIMEOUT, "client runnable check") {
        Ok(rustconn_core::proc::Waited::Exited(output)) => {
            !is_unrunnable_exit(output.status.code())
        }
        // Still running means it started; a slow CLI is not a broken one.
        Ok(rustconn_core::proc::Waited::TimedOut) => true,
        Err(_) => false,
    }
}

/// Reads the `.version` file written during CLI installation as a fallback
/// when the CLI command itself doesn't return parseable version output.
fn read_installed_version_file(command_name: &str) -> Option<String> {
    let component = rustconn_core::cli_download::get_component(command_name)?;
    let cli_dir = rustconn_core::cli_download::get_cli_install_dir()?;
    let version_file = cli_dir.join(component.install_subdir).join(".version");
    std::fs::read_to_string(version_file)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Parses version from command output based on command type
fn parse_version_output(command: &str, output: &str) -> Option<String> {
    match command {
        "aws" => {
            // AWS CLI v2 format: "aws-cli/2.22.35 Python/3.13.1 Linux/6.12.10-200.fc41.x86_64 exe/x86_64.fedora.41"
            // Extract version from "aws-cli/X.Y.Z"
            output.lines().next().and_then(|line| {
                for part in line.split_whitespace() {
                    if let Some(version) = part.strip_prefix("aws-cli/") {
                        return Some(version.to_string());
                    }
                }
                None
            })
        }

        "gcloud" => output.lines().find_map(|line| {
            line.strip_prefix("Google Cloud SDK ")
                .map(|v| v.trim().to_string())
        }),

        "az" => {
            // Format: "azure-cli                         2.82.0 *"
            // Find the version number (digit-starting word, not "*")
            output.lines().find_map(|line| {
                let trimmed = line.trim();
                if trimmed.starts_with("azure-cli") {
                    for part in trimmed.split_whitespace() {
                        if part != "azure-cli"
                            && part != "*"
                            && part.chars().next().is_some_and(|c| c.is_ascii_digit())
                        {
                            return Some(part.to_string());
                        }
                    }
                }
                None
            })
        }

        "cloudflared" => output.lines().next().and_then(|line| {
            line.split_whitespace()
                .nth(2)
                .map(|v| v.trim_end_matches(['(', ' ']).to_string())
        }),

        "tsh" => {
            // Format: "Teleport v18.6.5 git:v18.6.5-0-g4bc3277 go1.24.12"
            // Extract version like "v18.6.5"
            output.lines().next().and_then(|line| {
                for part in line.split_whitespace() {
                    if part.starts_with('v')
                        && part.chars().nth(1).is_some_and(|c| c.is_ascii_digit())
                    {
                        return Some(part.to_string());
                    }
                }
                None
            })
        }

        "boundary" => output.lines().find_map(|line| {
            let trimmed = line.trim();
            if trimmed.starts_with("Version Number:") {
                trimmed.split(':').nth(1).map(|s| s.trim().to_string())
            } else {
                None
            }
        }),

        "tailscale" => output
            .lines()
            .next()
            .map(|line| line.trim().to_string())
            .filter(|s| !s.is_empty()),

        "hoop" => {
            // `hoop version` outputs JSON: {"version":"1.59.3","git_commit":"...","build_date":"..."}
            // Extract the "version" field value.
            let trimmed = output.trim();
            if trimmed.starts_with('{') {
                // Simple JSON extraction without serde — find "version":"<value>"
                trimmed
                    .split("\"version\"")
                    .nth(1)
                    .and_then(|rest| {
                        // skip colon and optional whitespace, then grab quoted value
                        let after_colon = rest.trim_start().strip_prefix(':')?;
                        let after_ws = after_colon.trim_start().strip_prefix('"')?;
                        let end = after_ws.find('"')?;
                        Some(after_ws[..end].to_string())
                    })
                    .or_else(|| {
                        // Fallback: return first 30 chars to avoid blowing up the UI
                        Some(trimmed.chars().take(30).collect())
                    })
            } else {
                // Plain text output — take first line
                output
                    .lines()
                    .next()
                    .map(|line| line.trim().to_string())
                    .filter(|s| !s.is_empty())
            }
        }

        "oci" => {
            // OCI CLI prints a bare version string like "3.44.1".
            // A broken install (missing oci_cli module) emits a Python
            // traceback to stderr which we must not display as the version.
            let first_line = output.lines().next().unwrap_or("").trim();
            if first_line.is_empty()
                || first_line.starts_with("Traceback")
                || first_line.starts_with("Error")
                || first_line.contains("ModuleNotFoundError")
            {
                None
            } else {
                Some(first_line.to_string())
            }
        }

        "ssm-cli" => {
            // ssm-session-client pip package
            // Format: "ssm-cli X.Y.Z" or just version number
            output.lines().next().map(|line| {
                let trimmed = line.trim();
                // If it starts with "ssm-cli", extract version after it
                if let Some(rest) = trimmed.strip_prefix("ssm-cli") {
                    rest.trim().to_string()
                } else if trimmed.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    // If it's a version number (starts with digit), return it
                    trimmed.to_string()
                } else {
                    // Otherwise just indicate it's installed
                    "installed".to_string()
                }
            })
        }

        "session-manager-plugin" => {
            // AWS Session Manager Plugin
            // Format: "The Session Manager plugin was installed successfully. Use the AWS CLI to start a session."
            // or version output like "1.2.650.0"
            output.lines().next().map(|line| {
                let trimmed = line.trim();
                // If it's a version number (starts with digit), return it
                if trimmed.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    trimmed.to_string()
                } else if trimmed.contains("installed successfully") {
                    "installed".to_string()
                } else {
                    // Otherwise just indicate it's installed
                    "installed".to_string()
                }
            })
        }

        "remote-viewer" => {
            // Format: "remote-viewer, version 11.0" or localized "remote-viewer, версія 11.0"
            // The version number is always the last word on the first line
            output.lines().next().and_then(|line| {
                let trimmed = line.trim();
                if trimmed.starts_with("remote-viewer") {
                    // Extract the last word which should be the version number
                    trimmed.split_whitespace().last().map(String::from)
                } else {
                    Some(trimmed.to_string())
                }
            })
        }

        _ => output
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(|s| s.trim().to_string()),
    }
}
