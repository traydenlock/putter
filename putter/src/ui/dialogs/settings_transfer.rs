//! "Transfer Credentials": copies stored passwords between backends.
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rustconn_core::config::{AppSettings, SecretBackendType as Backend};
use rustconn_core::error::SecretError;
use rustconn_core::models::{Connection, ConnectionGroup};
use secrecy::SecretString;

use super::super::parts::*;
use super::super::read;
use crate::i18n::{i18n, i18n_f};
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};
use crate::vault_ops::{
    CredentialTransferItem, CredentialTransferReport, TransferControl, plan_credential_transfer,
    run_credential_transfer,
};

const MAX_NAMED: usize = 12;

pub fn open(portable: Option<PathBuf>) {
    let Some((mut settings, connections, groups)) =
        read(|s| (s.settings().clone(), s.list_connections_owned(), s.list_groups_owned()))
    else {
        return;
    };
    if portable.is_some() {
        settings.secrets.portable_file_path = portable;
    }
    let at = backend_to_index(settings.secrets.preferred_backend) as usize;
    crate::ui::open(Transfer {
        settings,
        connections,
        groups,
        from: at,
        to: at,
        plan: None,
        passphrase: String::new(),
        message: None,
        start: Slot::default(),
        job: Job::default(),
        progress: None,
        stop: Arc::default(),
    });
}
struct Transfer {
    settings: AppSettings,
    connections: Vec<Connection>,
    groups: Vec<ConnectionGroup>,
    from: usize,
    to: usize,
    /// What was planned, for which choice.
    plan: Option<(usize, usize, Vec<CredentialTransferItem>, Vec<Vec<String>>)>,
    passphrase: String,
    message: Option<(String, bool)>,
    start: Slot<()>,
    job: Job<Result<CredentialTransferReport, String>>,
    progress: Option<async_channel::Receiver<usize>>,
    stop: Arc<AtomicBool>,
}
impl Transfer {
    fn ends(&self) -> (Backend, Backend) {
        (index_to_backend(self.from as u32), index_to_backend(self.to as u32))
    }
    fn needs_passphrase(&self) -> bool {
        let (a, b) = self.ends();
        (a == Backend::PortableEncryptedFile || b == Backend::PortableEncryptedFile)
            && self.settings.secrets.portable_passphrase.is_none()
    }
    fn plan(&mut self) {
        if self.plan.as_ref().is_some_and(|p| (p.0, p.1) == (self.from, self.to)) {
            return;
        }
        let (a, b) = self.ends();
        let (items, collisions) = if a == b {
            (vec![], vec![])
        } else {
            let p = plan_credential_transfer(&self.settings, &self.connections, &self.groups, a, b);
            (p.items, p.collisions)
        };
        self.message = if a == b {
            Some((i18n("Choose two different password stores"), false))
        } else if !collisions.is_empty() {
            let mut t = i18n("These entries would end up in the same place in the destination, so one would overwrite the other. Rename one of them, or choose a destination that keeps groups apart.");
            for c in &collisions {
                t.push_str("\n• ");
                t.push_str(&c.join(" / "));
            }
            Some((t, true))
        } else if items.is_empty() {
            Some((i18n("No connection, group or variable is set to use the password store, so there is nothing to copy."), false))
        } else {
            None
        };
        self.plan = Some((self.from, self.to, items, collisions));
    }
    fn confirm(&mut self) {
        if self.needs_passphrase() && self.passphrase.is_empty() {
            self.message = Some((i18n("Enter the passphrase that protects the portable file"), true));
            return;
        }
        let (_, b) = self.ends();
        let choices = backend_choices();
        let name = |i: usize| choices.get(i).map(|c| c.label.clone()).unwrap_or_default();
        let count = self.plan.as_ref().map_or(0, |p| p.2.len());
        let from = name(self.from);
        let mut body = i18n_f(
            "{} entries will be read from {} and written to {}. Nothing is removed from {}.",
            &[&count.to_string(), &from, &name(self.to), &from],
        );
        let file = match b {
            Backend::PortableEncryptedFile => Some(rustconn_core::secret::resolve_portable_store_path(
                self.settings.secrets.portable_file_path.as_deref(),
            )),
            Backend::EncryptedFile => Some(rustconn_core::secret::default_encrypted_store_path()),
            _ => None,
        };
        if let Some(p) = file {
            body.push_str("\n\n");
            body.push_str(&i18n_f("Destination file: {}", &[&p.display().to_string()]));
        }
        let start = self.start.clone();
        crate::ui::alert(
            &i18n("Copy stored passwords?"),
            &body,
            vec![("cancel", i18n("Cancel"), Look::Default), ("copy", i18n("Copy"), Look::Suggested)],
            move |r| {
                if r == "copy" {
                    start.put(());
                }
            },
        );
    }
    fn run(&mut self) {
        let Some((_, _, items, _)) = self.plan.clone() else { return };
        let (a, b) = self.ends();
        let mut settings = self.settings.clone();
        if self.needs_passphrase() {
            settings.secrets.portable_passphrase = Some(SecretString::from(self.passphrase.clone()));
        }
        self.message = Some((copying(0, items.len()), false));
        self.stop.store(false, Ordering::Relaxed);
        let (tx, rx) = async_channel::unbounded();
        self.progress = Some(rx.clone());
        crate::glib::timeout_add_local(std::time::Duration::from_millis(200), move || {
            crate::ui::refresh();
            if rx.is_closed() { crate::glib::ControlFlow::Break } else { crate::glib::ControlFlow::Continue }
        });
        let cancel = self.stop.clone();
        self.job.start(move || {
            if let Some(e) = check_portable(&settings, a, b) {
                return Err(e);
            }
            run_credential_transfer(&settings, a, b, &items, &TransferControl { progress: tx, cancel })
        });
    }
}
fn copying(n: usize, of: usize) -> String {
    i18n_f("Copying… {} of {}", &[&n.to_string(), &of.to_string()])
}
fn check_portable(s: &AppSettings, from: Backend, to: Backend) -> Option<String> {
    if from != Backend::PortableEncryptedFile && to != Backend::PortableEncryptedFile {
        return None;
    }
    let Some(pass) = &s.secrets.portable_passphrase else {
        return Some(i18n("Enter the passphrase that protects the portable file"));
    };
    let path = rustconn_core::secret::resolve_portable_store_path(s.secrets.portable_file_path.as_deref());
    if from == Backend::PortableEncryptedFile && !path.exists() {
        return Some(i18n_f("There is no portable file at {}. Check the path in Settings, or wait for your cloud client to deliver it.", &[&path.display().to_string()]));
    }
    match rustconn_core::secret::verify_portable_passphrase(&path, pass) {
        Ok(()) => None,
        Err(SecretError::IncorrectPassphrase) => {
            Some(i18n("That passphrase does not open the portable file. Enter the passphrase the file was created with."))
        }
        Err(e) => Some(i18n_f("Cannot open the portable file: {}", &[&e.to_string()])),
    }
}
impl Dialog for Transfer {
    fn size(&self) -> (f32, f32) {
        (480., 480.)
    }
    fn can_close(&mut self) -> bool {
        !self.job.busy
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Transfer Credentials"));
        if self.start.take().is_some() {
            self.run();
        }
        self.plan();
        let planned = self.plan.as_ref().map_or(0, |p| p.2.len());
        while let Some(n) = self.progress.as_ref().and_then(|r| r.try_recv().ok()) {
            if !self.stop.load(Ordering::Relaxed) {
                self.message = Some((copying(n, planned), false));
            }
        }
        if let Some(r) = self.job.done() {
            crate::vault_miss_cache::forget_all();
            self.message = None;
            match r {
                Ok(r) => report(&r, planned),
                Err(e) => self.message = Some((e, true)),
            }
        }
        let busy = self.job.busy;
        if busy {
            if f.header_start("Stop") {
                self.stop.store(true, Ordering::Relaxed);
                self.message = Some((i18n("Stopping after the entry in progress…"), false));
            }
        } else {
            f.cancel_button();
        }
        let choices = backend_choices();
        let names: Vec<_> = choices.iter().map(|c| c.label.clone()).collect();
        f.enabled(!busy, |f| {
            f.group("Copy Stored Passwords", "Copies the passwords of every connection, group and secret variable that uses the password store. The originals are left where they are.", |f| {
                f.combo("From", "Where the passwords are now", &mut self.from, &names);
                f.combo("To", "Where they should also be", &mut self.to, &names);
                f.info("Entries to copy", &if self.from == self.to { "—".into() } else { planned.to_string() });
                if self.needs_passphrase() {
                    f.password("Portable file passphrase", &mut self.passphrase);
                }
            });
        });
        if let Some((t, e)) = &self.message {
            f.status(t, *e);
        }
        let can = self.plan.as_ref().is_some_and(|p| !p.2.is_empty() && p.3.is_empty());
        if f.header_end("Copy", can && !busy) {
            self.confirm();
        }
    }
}
fn report(r: &CredentialTransferReport, planned: usize) {
    let show = |title: &str, body: &str| crate::alert::show_alert(&crate::gtk4::Widget, &i18n(title), body);
    let mut body = i18n_f("Copied: {}", &[&r.transferred.to_string()]);
    if r.missing > 0 {
        body.push('\n');
        body.push_str(&i18n_f("Had no stored password yet: {}", &[&r.missing.to_string()]));
    }
    if r.cancelled {
        let rest = planned.saturating_sub(r.transferred + r.missing + r.failures.len());
        body.push_str("\n\n");
        body.push_str(&i18n_f("You stopped the copy, so {} entries were not looked at. Everything already copied stays where it is, and running the copy again finishes the rest.", &[&rest.to_string()]));
        return show("Copy Stopped", &body);
    }
    if r.is_complete() {
        return show("Passwords Copied", &body);
    }
    if !r.failures.is_empty() {
        body.push('\n');
        body.push_str(&i18n_f("Could not be copied: {}", &[&r.failures.len().to_string()]));
        body.push('\n');
    }
    let mut named: Vec<&str> = r.failures.iter().map(|x| x.0.as_str()).take(MAX_NAMED).collect();
    named.sort_unstable();
    for n in named {
        body.push_str("\n• ");
        body.push_str(n);
    }
    if r.failures.len() > MAX_NAMED {
        body.push_str("\n\n");
        body.push_str(&i18n_f(
            "…and {} more. The full list is in the application log.",
            &[&(r.failures.len() - MAX_NAMED).to_string()],
        ));
    }
    if !r.incomplete.is_empty() {
        body.push_str("\n\n");
        body.push_str(&i18n("These arrived, but the destination has nowhere to keep part of what they held:"));
        let mut some: Vec<_> = r.incomplete.iter().take(MAX_NAMED).collect();
        some.sort_unstable();
        for (n, fields) in some {
            body.push_str(&format!("\n• {n} — {fields}"));
        }
    }
    tracing::warn!(failures = ?r.failures.iter().map(|x| &x.0).collect::<Vec<_>>(), "some credentials were not copied");
    show("Some Passwords Were Not Copied", &body);
}
