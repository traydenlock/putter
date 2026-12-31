//! Makes and changes smart folders.
use rustconn_core::models::{ProtocolType, SmartFolder};
use uuid::Uuid;

use super::parts::some_text;
use super::{read, win};
use crate::i18n::i18n;
use crate::ui::form::{Dialog, Form};

const PROTOCOLS: [(ProtocolType, &str); 12] = [
    (ProtocolType::Ssh, "SSH"),
    (ProtocolType::Rdp, "RDP"),
    (ProtocolType::Vnc, "VNC"),
    (ProtocolType::Spice, "SPICE"),
    (ProtocolType::Telnet, "Telnet"),
    (ProtocolType::ZeroTrust, "Zero Trust"),
    (ProtocolType::Serial, "Serial"),
    (ProtocolType::Sftp, "SFTP"),
    (ProtocolType::Kubernetes, "Kubernetes"),
    (ProtocolType::Mosh, "MOSH"),
    (ProtocolType::Web, "Web"),
    (ProtocolType::WinRm, "WinRM"),
];
struct Editor {
    old: Option<SmartFolder>,
    name: String,
    icon: String,
    protocol: Option<ProtocolType>,
    host: String,
    tags: String,
    group: Option<Uuid>,
    groups: Vec<(Option<Uuid>, String)>,
}
impl Dialog for Editor {
    fn size(&self) -> (f32, f32) {
        (500., 0.)
    }
    fn guarded(&self) -> bool {
        true
    }
    fn draw(&mut self, f: &mut Form) {
        let edit = self.old.is_some();
        f.title(i18n(if edit { "Edit Smart Folder" } else { "New Smart Folder" }));
        f.group("Smart Folder", "", |f| {
            f.entry_hint("Name", "", &mut self.name, &i18n("Prod SSH Servers"));
            f.icon_field("Icon", "Optional emoji", &mut self.icon, "📁");
        });
        f.group("Filters", "Connections must match ALL active filters", |f| {
            let mut all = vec![(None, i18n("Any"))];
            all.extend(PROTOCOLS.iter().map(|(p, n)| (Some(*p), (*n).to_string())));
            f.pick("Filter by Protocol", "", &mut self.protocol, &all);
            f.entry_hint("Host Pattern", "", &mut self.host, "*.example.com");
            f.entry_hint("Filter by Tags", "Comma or semicolon separated", &mut self.tags, &i18n("web, production"));
            f.pick("Filter by Group", "", &mut self.group, &self.groups);
        });
        let good = !self.name.trim().is_empty();
        if f.header_end(if edit { "Save" } else { "Create" }, good) {
            f.close = true;
            let folder = SmartFolder {
                id: self.old.as_ref().map_or_else(Uuid::new_v4, |o| o.id),
                name: self.name.trim().to_string(),
                filter_protocol: self.protocol,
                filter_tags: self
                    .tags
                    .split([',', ';'])
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty())
                    .collect(),
                filter_host_pattern: some_text(&self.host),
                filter_group_id: self.group,
                sort_order: self.old.as_ref().map_or(0, |o| o.sort_order),
                icon: some_text(&self.icon),
            };
            if let Some(w) = win() {
                crate::ui::actions::change_settings(&w, |s| {
                    match s.smart_folders.iter_mut().find(|f| f.id == folder.id) {
                        Some(f) => *f = folder,
                        None => s.smart_folders.push(folder),
                    }
                });
            }
        }
    }
}
/// Changes the smart folder at a place in the list, or makes a new one.
pub fn open(at: Option<usize>) {
    let parts = read(|s| {
        let mut groups: Vec<(Option<Uuid>, String)> = s
            .list_groups()
            .into_iter()
            .map(|g| (Some(g.id), s.get_group_path(g.id).unwrap_or_else(|| g.name.clone())))
            .collect();
        groups.sort_by_key(|g| g.1.to_lowercase());
        groups.insert(0, (None, i18n("Any")));
        (at.and_then(|i| s.settings().smart_folders.get(i).cloned()), groups)
    });
    let Some((old, groups)) = parts else { return };
    let o = old.clone();
    let o = o.as_ref();
    crate::ui::open(Editor {
        name: o.map(|o| o.name.clone()).unwrap_or_default(),
        icon: o.and_then(|o| o.icon.clone()).unwrap_or_default(),
        protocol: o.and_then(|o| o.filter_protocol),
        host: o.and_then(|o| o.filter_host_pattern.clone()).unwrap_or_default(),
        tags: o.map(|o| o.filter_tags.join(", ")).unwrap_or_default(),
        group: o.and_then(|o| o.filter_group_id),
        groups,
        old,
    });
}
