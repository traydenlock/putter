//! Wakes a computer on the network.
use rustconn_core::models::Connection;
use rustconn_core::wol::{DEFAULT_BROADCAST_ADDRESS, DEFAULT_WOL_PORT, MacAddress, WolConfig};

use super::parts::Job;
use super::read;
use crate::i18n::{i18n, i18n_f};
use crate::ui::form::{Dialog, Form};

struct Wol {
    all: Vec<Connection>,
    at: usize,
    mac: String,
    broadcast: String,
    port: String,
    status: (String, bool),
    job: Job<Result<(), String>>,
}
impl Wol {
    fn send(&mut self) {
        let Ok(mac) = MacAddress::parse(&self.mac) else {
            self.status = (i18n("Invalid MAC address format"), true);
            return;
        };
        let Ok(port) = self.port.trim().parse::<u16>() else {
            self.status = (i18n("Invalid port number"), true);
            return;
        };
        let config = WolConfig::new(mac).with_broadcast_address(self.broadcast.as_str()).with_port(port);
        self.status = (i18n("Sending…"), false);
        self.job.start(move || rustconn_core::wol::send_wol_with_retry(&config, 3, 500).map_err(|e| e.to_string()));
    }
}
impl Dialog for Wol {
    fn size(&self) -> (f32, f32) {
        (500., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        if let Some(r) = self.job.done() {
            self.status = match r {
                Ok(()) => (i18n_f("Magic packet sent to {mac}", &[&self.mac]), false),
                Err(e) => {
                    tracing::warn!(%e, "could not send the magic packet");
                    (i18n("Failed to send packet. Check permissions."), true)
                }
            };
        }
        f.title(i18n("Wake-on-LAN"));
        f.group("Connection", "Pick a connection with WoL configured", |f| {
            let mut names = vec![i18n("Manual entry")];
            names.extend(self.all.iter().map(|c| c.name.clone()));
            if f.combo("Connection", "", &mut self.at, &names)
                && let Some(w) = self.at.checked_sub(1).and_then(|i| self.all.get(i)).and_then(Connection::get_wol_config)
            {
                self.mac = w.mac_address.to_string();
                self.broadcast.clone_from(&w.broadcast_address);
                self.port = w.port.to_string();
            }
        });
        f.group("Manual", "Or enter MAC address manually", |f| {
            f.entry("MAC Address", &mut self.mac);
            f.entry("Broadcast Address", &mut self.broadcast);
            f.entry("Port", &mut self.port);
        });
        f.status(&self.status.0, self.status.1);
        if f.header_end_icon("send", "Send") && !self.job.busy {
            self.send();
        }
    }
}
pub fn open() {
    let all = read(|s| s.list_connections_owned()).unwrap_or_default();
    crate::ui::open(Wol {
        all: all.into_iter().filter(Connection::has_wol_config).collect(),
        at: 0,
        mac: "AA:BB:CC:DD:EE:FF".into(),
        broadcast: DEFAULT_BROADCAST_ADDRESS.into(),
        port: DEFAULT_WOL_PORT.to_string(),
        status: Default::default(),
        job: Job::default(),
    });
}
