//! The strip below an SSH session with the load of the remote host.
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use rustconn_core::monitoring::{MonitoringSettings, RemoteMetrics, SystemInfo};
use uuid::Uuid;

use crate::glib;
use crate::gtk4::Widget;
use crate::i18n::i18n;

/// One part of the strip.
pub struct Metric {
    pub icon: &'static str,
    pub label: String,
    /// Fill of the level bar in percent.
    pub level: Option<f32>,
    pub text: String,
    pub tooltip: Option<String>,
    pub stretch: bool,
}

#[derive(Default)]
pub struct MonitoringBar {
    metrics: RefCell<Option<RemoteMetrics>>,
    info: RefCell<Option<(SystemInfo, Instant)>>,
    settings: RefCell<MonitoringSettings>,
    stopped: Cell<bool>,
}

impl MonitoringBar {
    pub fn is_stopped(&self) -> bool {
        self.stopped.get()
    }
    pub fn apply_settings(&self, s: &MonitoringSettings) {
        *self.settings.borrow_mut() = s.clone();
    }
    /// The parts to draw; empty before the first reading.
    pub fn parts(&self) -> Vec<Metric> {
        let (m, s) = (self.metrics.borrow(), self.settings.borrow());
        let Some(m) = &*m else { return Vec::new() };
        let mut v = Vec::new();
        let level = |icon, label: String, p: f32, tooltip| {
            let p = p.clamp(0.0, 100.0);
            Metric { icon, label, level: Some(p), text: format!("{p:.0}%"), tooltip, stretch: false }
        };
        if s.show_cpu {
            v.push(level("preferences-system-symbolic", i18n("CPU"), m.cpu_percent, None));
        }
        if s.show_memory {
            let swap = (m.memory.swap_total_kib > 0).then(|| {
                format!(
                    "Swap: {}/{} ({:.0}%)",
                    format_kib(m.memory.swap_used_kib),
                    format_kib(m.memory.swap_total_kib),
                    m.memory.swap_percent()
                )
            });
            v.push(level("drive-harddisk-symbolic", i18n("RAM"), m.memory.percent(), swap));
        }
        if s.show_disk {
            let mut lines: Vec<String> = m
                .disks
                .iter()
                .take(12)
                .map(|d| {
                    let (u, t) = (format_kib(d.used_kib), format_kib(d.total_kib));
                    format!("{}: {u}/{t} ({:.0}%)", d.mount_point, d.percent())
                })
                .collect();
            if m.disks.len() > 12 {
                lines.push(format!("… (+{})", m.disks.len() - 12));
            }
            let tip = (m.disks.len() > 1).then(|| lines.join("\n"));
            v.push(level("drive-harddisk-symbolic", i18n("Disk"), m.disk.percent(), tip));
        }
        let text = |icon, text, tooltip, stretch| Metric {
            icon,
            label: String::new(),
            level: None,
            text,
            tooltip,
            stretch,
        };
        if s.show_load {
            let l = &m.load_average;
            v.push(text(
                "system-run-symbolic",
                format!("{:.2} {:.2} {:.2}", l.one, l.five, l.fifteen),
                Some(format!("{}: {}/{}", i18n("Processes"), l.running_procs, l.total_procs)),
                false,
            ));
        }
        if s.show_network {
            let n = &m.network;
            let (rx, tx) = (format_throughput(n.rx_bytes_per_sec), format_throughput(n.tx_bytes_per_sec));
            v.push(text("network-transmit-receive-symbolic", format!("↓ {rx} ↑ {tx}"), None, false));
        }
        if self.stopped.get() {
            v.push(text("dialog-warning-symbolic", String::new(), Some(i18n("Monitoring stopped")), false));
        }
        if s.show_system_info
            && let Some((i, at)) = &*self.info.borrow()
        {
            v.push(text("computer-symbolic", info_line(i), Some(self.info_tooltip(i, *at)), true));
        }
        v
    }
    fn info_tooltip(&self, i: &SystemInfo, at: Instant) -> String {
        let uptime = format_uptime(i.uptime_secs + at.elapsed().as_secs());
        let mut v = vec![format!("{}: {uptime}", i18n("Uptime"))];
        if !i.hostname.is_empty() {
            v.push(format!("{}: {}", i18n("Hostname"), i.hostname));
        }
        for (name, six) in [("IPv4", false), ("IPv6", true)] {
            let ips: Vec<&str> =
                i.ip_addresses.iter().map(String::as_str).filter(|a| a.contains(':') == six).collect();
            if !ips.is_empty() {
                v.push(format!("{name}: {}", ips.join(", ")));
            }
        }
        if self.stopped.get() {
            v.push(i18n("⚠ Monitoring stopped — metrics may be stale"));
        }
        v.join("\n")
    }
}

fn info_line(i: &SystemInfo) -> String {
    let base = match (i.distro_name.is_empty(), i.kernel_version.is_empty()) {
        (true, _) => i.kernel_version.clone(),
        (false, true) => i.distro_name.clone(),
        _ => format!("{} ({})", i.distro_name, i.kernel_version),
    };
    let ram = if i.total_ram_kib > 0 { format_kib(i.total_ram_kib) } else { String::new() };
    let cpu = match (i.cpu_cores, i.cpu_threads) {
        (_, 0) => String::new(),
        (c, t) if c > 0 && c != t => format!("{c}C/{t}T"),
        (_, t) => format!("{t}C"),
    };
    let ip = i.ip_addresses.first().cloned().unwrap_or_default();
    let parts = [base, i.arch.clone(), ram, cpu, ip];
    parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// Formats bytes/sec into a human-readable throughput string
fn format_throughput(bytes_per_sec: f64) -> String {
    if bytes_per_sec < 1024.0 {
        format!("{bytes_per_sec:.0} B/s")
    } else if bytes_per_sec < 1_048_576.0 {
        format!("{:.1} KB/s", bytes_per_sec / 1024.0)
    } else if bytes_per_sec < 1_073_741_824.0 {
        format!("{:.1} MB/s", bytes_per_sec / 1_048_576.0)
    } else {
        format!("{:.2} GB/s", bytes_per_sec / 1_073_741_824.0)
    }
}

/// Formats KiB into a human-readable size string
fn format_kib(kib: u64) -> String {
    if kib < 1024 {
        format!("{kib} KiB")
    } else if kib < 1_048_576 {
        format!("{:.1} MiB", kib as f64 / 1024.0)
    } else {
        format!("{:.1} GiB", kib as f64 / 1_048_576.0)
    }
}

/// Formats seconds into a human-readable uptime string (e.g. "3d 5h 12m")
fn format_uptime(secs: u64) -> String {
    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let mins = (secs % 3600) / 60;
    if days > 0 {
        format!("{days}d {hours}h {mins}m")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

/// What [`MonitoringCoordinator::start_monitoring`] should do about an
/// existing bar for the session, given whether its collector has stopped.
///
/// Pulled out as a pure function so the guard's three outcomes — all of which
/// matter for issue #398 — are testable without a display: a live bar must be
/// left alone (`Skip`), a bar whose collector already stopped must be
/// replaced rather than kept dimmed forever (`Replace`), and no existing bar
/// means a fresh start (`Create`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartAction {
    /// No bar exists for this session yet — build one.
    Create,
    /// A bar with a live collector already exists — do nothing.
    Skip,
    /// A bar exists but its collector has stopped (stale metrics, e.g. after
    /// a dropped connection) — detach it and build a fresh one.
    Replace,
}

/// Decides the [`StartAction`] from whether an existing bar's collector has
/// stopped. `None` means no bar exists for the session.
fn start_action(existing_stopped: Option<bool>) -> StartAction {
    match existing_stopped {
        None => StartAction::Create,
        Some(false) => StartAction::Skip,
        Some(true) => StartAction::Replace,
    }
}

/// Connection parameters needed to restart monitoring after suspend.
#[derive(Clone)]
struct MonitoringParams {
    settings: MonitoringSettings,
    host: String,
    port: u16,
    username: Option<String>,
    identity_file: Option<String>,
    password: Option<secrecy::SecretString>,
    jump_host: Option<String>,
    agent_socket: Option<String>,
}

#[derive(Default)]
pub struct MonitoringCoordinator {
    bars: RefCell<HashMap<Uuid, Rc<MonitoringBar>>>,
    handles: RefCell<HashMap<Uuid, rustconn_core::monitoring::CollectorHandle>>,
    suspended: RefCell<HashMap<Uuid, MonitoringParams>>,
}

impl MonitoringCoordinator {
    pub fn new() -> Self {
        Self::default()
    }
    /// Starts monitoring for an SSH session.
    ///
    /// Creates a [`MonitoringBar`], appends it to the terminal `container`,
    /// starts a background collector, and wires up GTK updates. If a bar
    /// already exists for `session_id` with a collector that has stopped
    /// (stale metrics from a previous, now-dead connection), it is detached
    /// and replaced rather than left in place — see [`start_action`]
    /// (issue #398). A bar whose collector is still running is left alone.
    ///
    /// # Arguments
    /// * `session_id` - Unique session identifier
    /// * `container` - The vertical `gtk4::Box` that holds the terminal
    /// * `settings` - Global monitoring settings
    /// * `host` - Remote hostname
    /// * `port` - SSH port
    /// * `username` - Optional SSH username
    /// * `identity_file` - Optional SSH key path
    /// * `password` - Optional password for sshpass authentication
    /// * `jump_host` - Optional jump host chain for `-J` flag
    /// * `agent_socket` - The connection's own ssh-agent socket, if any
    #[expect(
        clippy::too_many_arguments,
        reason = "function parameters mirror upstream API or struct fields 1:1; bundling into a struct only restates the field list"
    )]
    pub fn start_monitoring(
        &self,
        session_id: Uuid,
        container: &Widget,
        settings: &MonitoringSettings,
        host: &str,
        port: u16,
        username: Option<&str>,
        identity_file: Option<&str>,
        password: Option<secrecy::SecretString>,
        jump_host: Option<&str>,
        agent_socket: Option<&str>,
    ) {
        // Don't start if monitoring is disabled
        if !settings.enabled {
            return;
        }

        // A bar with a live collector is left alone; a bar whose collector
        // already stopped (stale, e.g. after a dropped connection — #398) is
        // replaced rather than kept forever. The borrow ends before
        // `detach_bar` runs below so it does not nest into `bars.borrow_mut()`.
        let action = start_action(self.bars.borrow().get(&session_id).map(|b| b.is_stopped()));
        match action {
            StartAction::Skip => return,
            StartAction::Replace => {
                tracing::debug!(%session_id, "Replacing stale monitoring bar");
                self.detach_bar(session_id);
            }
            StartAction::Create => {}
        }

        let bar = Rc::new(MonitoringBar::default());
        bar.apply_settings(settings);
        let _ = container;
        

        // Clone password before it's consumed by the exec factory
        let password_clone = password.clone();

        // Start the collector with SSH exec
        let exec_fn = rustconn_core::monitoring::ssh_exec_factory(
            host.to_string(),
            port,
            username.map(String::from),
            identity_file.map(String::from),
            password,
            jump_host.map(String::from),
            agent_socket.map(String::from),
        );

        let (handle, mut rx) =
            rustconn_core::monitoring::start_collector(settings.clone(), exec_fn);

        // Wire up GTK updates from collector events
        let bar_clone = Rc::clone(&bar);
        glib::spawn_future_local(async move {
            use rustconn_core::monitoring::MetricsEvent;
            while let Some(event) = rx.recv().await {
                match event {
                    MetricsEvent::Update(m) => *bar_clone.metrics.borrow_mut() = Some(m),
                    MetricsEvent::SystemInfoReady(i) => {
                        *bar_clone.info.borrow_mut() = Some((i, Instant::now()));
                    }
                    MetricsEvent::ParseError(error) => tracing::debug!(%session_id, %error, "Monitoring parse error"),
                    MetricsEvent::Stopped => {
                        bar_clone.stopped.set(true);
                        crate::ui::refresh();
                        break;
                    }
                }
                crate::ui::refresh();
            }
        });

        self.bars.borrow_mut().insert(session_id, bar);
        self.handles.borrow_mut().insert(session_id, handle);

        // Store connection params for suspend/resume
        self.suspended.borrow_mut().remove(&session_id);
        self.store_params(
            session_id,
            settings,
            host,
            port,
            username,
            identity_file,
            password_clone,
            jump_host,
            agent_socket,
        );

        tracing::info!(
            session_id = %session_id,
            host = %host,
            port = %port,
            "Started remote monitoring"
        );
    }

    /// Stores connection parameters for later suspend/resume.
    #[expect(
        clippy::too_many_arguments,
        reason = "function parameters mirror upstream API or struct fields 1:1; bundling into a struct only restates the field list"
    )]
    fn store_params(
        &self,
        session_id: Uuid,
        settings: &MonitoringSettings,
        host: &str,
        port: u16,
        username: Option<&str>,
        identity_file: Option<&str>,
        password: Option<secrecy::SecretString>,
        jump_host: Option<&str>,
        agent_socket: Option<&str>,
    ) {
        self.suspended.borrow_mut().insert(
            session_id,
            MonitoringParams {
                settings: settings.clone(),
                host: host.to_string(),
                port,
                username: username.map(String::from),
                identity_file: identity_file.map(String::from),
                password,
                jump_host: jump_host.map(String::from),
                agent_socket: agent_socket.map(String::from),
            },
        );
    }

    fn detach_bar(&self, id: Uuid) -> bool {
        if let Some(h) = self.handles.borrow_mut().remove(&id) {
            tokio::spawn(async move { h.stop().await });
        }
        self.bars.borrow_mut().remove(&id).is_some()
    }
    pub fn stop_monitoring(&self, id: Uuid) {
        self.suspended.borrow_mut().remove(&id);
        self.detach_bar(id);
    }
    pub fn reset_for_reconnect(&self, id: Uuid) -> bool {
        self.detach_bar(id)
    }
    pub fn stop_all(&self) {
        let ids: Vec<Uuid> = self.handles.borrow().keys().copied().collect();
        for id in ids {
            self.stop_monitoring(id);
        }
    }
    pub fn get_bar(&self, id: Uuid) -> Option<Rc<MonitoringBar>> {
        self.bars.borrow().get(&id).cloned()
    }
    pub fn apply_settings_to_all(&self, s: &MonitoringSettings) {
        for b in self.bars.borrow().values() {
            b.apply_settings(s);
        }
    }
}
