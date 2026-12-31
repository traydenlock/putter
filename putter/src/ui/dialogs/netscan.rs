//! Network scan: finds hosts and makes connections to them.
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rustconn_core::Connection;
use rustconn_core::network_scan::{self, HostResult, NetworkScanError, ScanOptions, ScanPort, ScanProgress, ScanTarget};

use super::{reload, write};
use crate::i18n::{i18n, i18n_f, ni18n_f};
use crate::toast;
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};

enum Message {
    Step(ScanProgress),
    Failed,
}
struct Scan {
    range: String,
    status: String,
    error: bool,
    part: f32,
    scanned: u32,
    failed: bool,
    hosts: Vec<HostResult>,
    added: Vec<(Ipv4Addr, u16)>,
    cancel: Arc<AtomicBool>,
    running: Option<async_channel::Receiver<Message>>,
}

fn describe_error(error: &NetworkScanError) -> String {
    match error {
        NetworkScanError::Empty => i18n("Enter a network or an address range."),
        NetworkScanError::InvalidAddress(t) => i18n_f("“{}” is not an IPv4 address.", &[t]),
        NetworkScanError::InvalidMask(t) => i18n_f("“{}” is not a prefix length (0 to 32) or a netmask.", &[t]),
        NetworkScanError::ReversedRange { .. } => i18n("The last address must not be before the first one."),
        NetworkScanError::TooLarge { count, max } => ni18n_f(
            "This range covers {} address; a scan is limited to {}.",
            "This range covers {} addresses; a scan is limited to {}.",
            u32::try_from(*count).unwrap_or(u32::MAX),
            &[&count.to_string(), &max.to_string()],
        ),
    }
}
fn describe_ports(host: &HostResult) -> String {
    if host.open_ports.is_empty() {
        return i18n("Answers, but none of the scanned ports is open");
    }
    let one = |&port: &u16| match network_scan::known_port(port) {
        Some(known) => format!("{} ({port})", known.service),
        None => port.to_string(),
    };
    host.open_ports.iter().map(one).collect::<Vec<_>>().join(", ")
}
fn add(address: Ipv4Addr, port: ScanPort) -> bool {
    let host = address.to_string();
    let make = match port.protocol {
        Some("ssh") => Connection::new_ssh,
        Some("rdp") => Connection::new_rdp,
        Some("vnc") => Connection::new_vnc,
        Some("telnet") => Connection::new_telnet,
        _ => return false,
    };
    let c = make(host.clone(), host, port.port);
    let name = c.name.clone();
    match write(|s| s.create_connection(c)) {
        Some(Ok(_)) => {
            reload();
            toast::show_success(&i18n_f("Connection “{}” added", &[&name]));
            true
        }
        _ => {
            toast::show_error(&i18n("Failed to add the connection"));
            false
        }
    }
}

impl Scan {
    fn say(&mut self, text: String, error: bool) {
        self.status = text;
        self.error = error;
    }
    fn start(&mut self) {
        let target = match ScanTarget::parse(&self.range) {
            Ok(t) => t,
            Err(e) => return self.say(describe_error(&e), true),
        };
        self.hosts.clear();
        self.added.clear();
        (self.part, self.scanned, self.failed) = (0., 0, false);
        let ends = [target.first().to_string(), target.last().to_string()];
        self.say(i18n_f("Scanning {} to {}…", &[&ends[0], &ends[1]]), false);
        self.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel.clone();
        let (tx, rx) = async_channel::unbounded();
        self.running = Some(rx);
        std::thread::spawn(move || {
            let steps = tx.clone();
            let r = network_scan::scan_blocking(&target, &ScanOptions::default(), &cancel, move |step| {
                let _ = steps.try_send(Message::Step(step));
                crate::ui::wake();
            });
            if let Err(e) = r {
                tracing::error!("network scan failed to start: {e}");
                let _ = tx.try_send(Message::Failed);
            }
            drop(tx);
            crate::ui::wake();
        });
    }
    fn poll(&mut self) {
        let Some(rx) = self.running.clone() else { return };
        loop {
            match rx.try_recv() {
                Ok(Message::Step(s)) => {
                    self.scanned = s.done;
                    self.part = s.done as f32 / s.total.max(1) as f32;
                    if let Some(h) = s.host {
                        let at = self.hosts.partition_point(|o| o.address < h.address);
                        self.hosts.insert(at, h);
                    }
                }
                Ok(Message::Failed) => self.failed = true,
                Err(async_channel::TryRecvError::Empty) => return,
                Err(async_channel::TryRecvError::Closed) => break,
            }
        }
        self.running = None;
        self.finish();
    }
    fn finish(&mut self) {
        if self.failed {
            return self.say(i18n("The scan could not be started."), true);
        }
        let (found, stopped) = (self.hosts.len(), self.cancel.load(Ordering::Relaxed));
        let (one, many) = if stopped {
            ("Stopped after {} address.", "Stopped after {} addresses.")
        } else if found == 0 {
            ("No host answered among {} address.", "No host answered among {} addresses.")
        } else {
            ("{} address scanned.", "{} addresses scanned.")
        };
        let addresses = ni18n_f(one, many, self.scanned, &[&self.scanned.to_string()]);
        let hosts = if found == 0 && !stopped {
            i18n("A host whose firewall drops every scanned port is not listed.")
        } else {
            ni18n_f("{} host found.", "{} hosts found.", found as u32, &[&found.to_string()])
        };
        self.say(format!("{addresses} {hosts}"), false);
    }
}
impl Dialog for Scan {
    fn size(&self) -> (f32, f32) {
        (560., 600.)
    }
    fn closed(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    fn draw(&mut self, f: &mut Form) {
        self.poll();
        f.title(i18n("Network Scan"));
        let mut go = f.header_end(if self.running.is_some() { "Stop" } else { "Scan" }, true);
        if go && self.running.is_some() {
            self.cancel.store(true, Ordering::Relaxed);
            go = false;
        }
        f.group(
            "Addresses",
            "A network with its mask (192.168.1.0/24 or 192.168.1.0/255.255.255.0), or a first and a last address (192.168.1.10-192.168.1.50).",
            |f| go |= f.entry_enter("Network or address range", &mut self.range),
        );
        if go && self.running.is_none() {
            self.start();
        }
        f.status(&self.status, self.error);
        if self.running.is_some() {
            f.progress(self.part);
        }
        if self.hosts.is_empty() {
            return;
        }
        f.group("Hosts Found", "A host whose firewall drops every scanned port is not listed.", |f| {
            for h in &self.hosts {
                f.item(h.address, "monitor", &h.address.to_string(), &describe_ports(h), &[], &[], false);
                let ports: Vec<ScanPort> = h
                    .open_ports
                    .iter()
                    .filter_map(|&p| network_scan::known_port(p))
                    .filter(|p| p.protocol.is_some())
                    .collect();
                if ports.is_empty() {
                    continue;
                }
                let labels: Vec<(String, bool)> = ports
                    .iter()
                    .map(|p| {
                        let done = self.added.contains(&(h.address, p.port));
                        (format!("{} {}", if done { "✓" } else { "+" }, p.service), !done)
                    })
                    .collect();
                let buttons: Vec<_> = labels.iter().map(|(l, on)| (l.as_str(), Look::Default, *on)).collect();
                let pressed = f.scope(("add", h.address), |f| f.buttons(&buttons));
                if let Some(p) = pressed.map(|i| ports[i])
                    && add(h.address, p)
                {
                    self.added.push((h.address, p.port));
                    crate::ui::refresh();
                }
            }
        });
    }
}
pub fn open() {
    crate::ui::open(Scan {
        range: network_scan::local_network_guess().unwrap_or_default(),
        status: i18n("Looks for hosts answering on the SSH, RDP, VNC, Telnet, HTTP and HTTPS ports."),
        error: false,
        part: 0.,
        scanned: 0,
        failed: false,
        hosts: vec![],
        added: vec![],
        cancel: Arc::default(),
        running: None,
    });
}
