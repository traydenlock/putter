//! Components: command line clients that can be installed for the user.
use std::collections::HashMap;

use rustconn_core::cli_download::*;

use super::parts::Job;
use crate::i18n::i18n;
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};

const GROUPS: [(ComponentCategory, &str, &str); 5] = [
    (ComponentCategory::ProtocolClient, "Protocol Clients", "Optional for external RDP/VNC/SPICE connections. Embedded clients (IronRDP, vnc-rs) are preferred."),
    (
        ComponentCategory::ZeroTrust,
        "Zero Trust CLIs",
        "Required for Zero Trust connections (AWS SSM, GCP IAP, Azure Bastion, etc.)",
    ),
    (
        ComponentCategory::PasswordManager,
        "Password Manager CLIs",
        "Required for Bitwarden, 1Password and Proton Pass integration",
    ),
    (
        ComponentCategory::ContainerOrchestration,
        "Container Orchestration",
        "Required for Kubernetes pod shell connections",
    ),
    (
        ComponentCategory::ScriptRunner,
        "Remote Scripts",
        "Required to run PowerShell scripts on WinRM hosts with Run Local Script",
    ),
];
const GEM: &str = "The gem file is checked against a pinned SHA256 checksum. Its dependencies are downloaded from rubygems.org and are not checked.";

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Install,
    Update,
    Remove,
}
#[derive(Default)]
struct Work {
    job: Job<Result<(), String>>,
    cancel: DownloadCancellation,
    error: Option<String>,
}
#[derive(Default)]
struct Components {
    installed: HashMap<&'static str, bool>,
    work: HashMap<&'static str, Work>,
    /// What the user agreed to install.
    agreed: super::parts::Slot<(&'static str, Action)>,
}
fn all() -> Vec<&'static DownloadableComponent> {
    get_available_components()
}
fn checksum(c: &DownloadableComponent) -> &'static str {
    match c.checksum {
        ChecksumPolicy::Static(_) if c.install_method == InstallMethod::Gem => GEM,
        ChecksumPolicy::Static(_) => "Verified against a pinned SHA256 checksum.",
        ChecksumPolicy::Published => {
            "Checksum fetched from the vendor at install time; this catches corruption, not a compromised vendor."
        }
        ChecksumPolicy::SkipLatest | ChecksumPolicy::None => "Installed without a SHA256 hash check",
    }
}
impl Components {
    fn load(&mut self) {
        self.installed = get_installation_status().into_iter().map(|(c, on)| (c.id, on)).collect();
    }
    fn start(&mut self, c: &'static DownloadableComponent, a: Action) {
        let w = self.work.entry(c.id).or_default();
        w.cancel = DownloadCancellation::new();
        w.error = None;
        let cancel = w.cancel.clone();
        w.job.start(move || {
            crate::async_utils::with_runtime(|rt| {
                rt.block_on(async {
                    match a {
                        Action::Remove => uninstall_component(c).await,
                        Action::Update => update_component(c, None, cancel).await.map(|_| ()),
                        Action::Install => install_component(c, None, cancel).await.map(|_| ()),
                    }
                })
            })
            .and_then(|r| {
                r.map_err(|e| {
                    tracing::error!("component action failed: {e}");
                    get_user_friendly_error(&e)
                })
            })
        });
    }
    /// Says what will be downloaded from where, and asks.
    fn ask(&self, c: &'static DownloadableComponent, a: Action) {
        let action = i18n(if a == Action::Update { "Update" } else { "Install" });
        let build = NativeOs::current().zip(NativeArch::current()).and_then(|(os, arch)| c.native_build_for(os, arch));
        let or = |t: &str| if t.is_empty() { "unknown".to_string() } else { t.to_string() };
        let body = format!(
            "{}: {}\n{}: {}\n{}: {}\n{}",
            i18n("URL"),
            or(&build.map(|b| b.url.to_string()).unwrap_or_default()),
            i18n("Version"),
            or(c.pinned_version.unwrap_or_default()),
            i18n("Size"),
            or(c.size_hint),
            i18n(checksum(c)),
        );
        let agreed = self.agreed.clone();
        let answers = vec![("cancel", i18n("Cancel"), Look::Default), ("yes", action.clone(), Look::Suggested)];
        crate::ui::alert(&format!("{action} {}?", c.name), &body, answers, move |r| {
            if r == "yes" {
                agreed.put((c.id, a));
            }
        });
    }
    fn row(&mut self, f: &mut Form, c: &'static DownloadableComponent) {
        let installed = self.installed.get(c.id).copied().unwrap_or(false);
        let w = self.work.entry(c.id).or_default();
        if let Some(r) = w.job.done() {
            w.error = r.err();
            self.load();
            return self.row(f, c);
        }
        let mut marks = vec![];
        if rustconn_core::protocol::is_unverified(c) {
            marks.push(i18n("Unverified"));
        }
        if !c.size_hint.is_empty() {
            marks.push(c.size_hint.to_string());
        }
        let mut sub = c.description.to_string();
        if w.job.busy {
            marks.push("…".into());
        } else if let Some(e) = &w.error {
            marks.push(i18n("Failed"));
            sub = format!("{sub}\n{e}");
        } else if installed {
            marks.push(match c.pinned_version {
                Some(v) => format!("{} ({v})", i18n("Installed")),
                None => i18n("Installed"),
            });
        }
        let ready = c.is_downloadable();
        let buttons: Vec<(&str, &str)> = match (w.job.busy, installed) {
            (true, _) => vec![("x", "Cancel")],
            (false, true) if ready => vec![("trash", "Remove"), ("refresh-cw", "Update")],
            (false, true) => vec![("trash", "Remove")],
            (false, false) if ready => vec![("download", "Install")],
            (false, false) => vec![],
        };
        if buttons.is_empty() {
            marks.push(i18n("Not available for download"));
        }
        let Some(b) = f.item(c.id, "package", c.name, &sub, &marks, &buttons, false).button else { return };
        match (w.job.busy, installed, b) {
            (true, ..) => w.cancel.cancel(),
            (_, true, 0) => self.start(c, Action::Remove),
            (_, true, _) => self.ask(c, Action::Update),
            _ => self.ask(c, Action::Install),
        }
        crate::ui::refresh();
    }
}
impl Dialog for Components {
    fn size(&self) -> (f32, f32) {
        (620., 640.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Components"));
        if let Some((id, a)) = self.agreed.take()
            && let Some(c) = get_component(id)
        {
            self.start(c, a);
        }
        if f.header_end_icon("refresh-cw", "Update All") {
            for c in all() {
                if self.installed.get(c.id) == Some(&true) && c.is_downloadable() {
                    self.start(c, Action::Update);
                }
            }
        }
        f.text(i18n("Managed components are installed in your user data directory and used only when the system tool is missing."));
        for (category, title, text) in GROUPS {
            let part: Vec<_> = all().into_iter().filter(|c| c.category == category).collect();
            if !part.is_empty() {
                f.group(title, text, |f| part.into_iter().for_each(|c| self.row(f, c)));
            }
        }
    }
}
pub fn open() {
    let mut c = Components::default();
    c.load();
    crate::ui::open(c);
}
