//! What Save does: check, then create or update.
use rustconn_core::rdp_client::normalize_kdc_url;
use rustconn_core::wol::MacAddress;

use super::*;

impl Editor {
    fn check(&self) -> Result<(), String> {
        use ProtocolType::*;
        if self.c.name.trim().is_empty() {
            return Err(i18n("Connection name is required"));
        }
        let p = self.proto();
        let socket = p == Spice && self.p.spice_socket().is_some();
        if !matches!(p, ZeroTrust | Serial | Kubernetes) && !socket {
            let host = self.c.host.trim();
            if host.is_empty() {
                return Err(i18n("Host is required"));
            }
            if host.contains(' ') {
                return Err(i18n("Host cannot contain spaces"));
            }
            if self.c.port == 0 {
                return Err(i18n("Port must be greater than 0"));
            }
        }
        self.p.check(p, self.source == NONE)?;
        if p == Rdp && self.p.rdp.kerberos_enabled && normalize_kdc_url(&self.p.kdc).is_err() {
            return Err(i18n("The KDC address is not valid. Enter a host name, host:port, or a tcp://, udp://, http:// or https:// address."));
        }
        if self.t.wol {
            if self.t.mac.trim().is_empty() {
                return Err(i18n("MAC address is required when WOL is enabled"));
            }
            if MacAddress::parse(self.t.mac.trim()).is_err() {
                return Err(i18n("Invalid MAC address format. Use AA:BB:CC:DD:EE:FF or AA-BB-CC-DD-EE-FF"));
            }
        }
        rustconn_core::dialog_utils::validate_icon(self.icon.trim()).map_err(|e| i18n(&e.to_string()))?;
        self.t.check(&self.c)
    }
    fn build(&self) -> Connection {
        let mut c = self.c.clone();
        c.name = c.name.trim().to_string();
        c.host = c.host.trim().to_string();
        c.description = some_text(&self.description);
        c.icon = some_text(&self.icon);
        c.username = some_text(&self.username);
        c.domain = some_text(&self.domain);
        c.tags = self
            .tags
            .split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty() && !t.starts_with("desc:"))
            .collect();
        c.password_source = match self.source {
            VAULT => PasswordSource::Vault,
            VARIABLE => PasswordSource::Variable(self.variable.clone()),
            3 => PasswordSource::Inherit,
            NONE => PasswordSource::None,
            SCRIPT => PasswordSource::Script(self.script.trim().to_string()),
            _ => PasswordSource::Prompt,
        };
        if self.source == VAULT {
            c.kdbx_path_override = self.backend.database(&self.groups, c.group_id);
            (c.secret_backend, c.secret_backend_off) = self.backend.choice();
            (c.vault_entry, c.vault_entry_off) = self.entry.choice();
        } else {
            c.kdbx_path_override = None;
            (c.secret_backend, c.secret_backend_off) = (None, false);
            (c.vault_entry, c.vault_entry_off) = (None, false);
        }
        c.protocol_config = self.p.build(c.protocol, c.port);
        c.protocol = c.protocol_config.protocol_type();
        if c.jump_host_id().is_none() {
            c.fallback_jump_host_ids.clear();
        }
        self.t.build(&mut c);
        c
    }
    fn save_template(&mut self, old: ConnectionTemplate) {
        if self.c.name.trim().is_empty() {
            alert::show_validation_error(&Widget, &i18n("Template name is required"));
            return;
        }
        let c = self.build();
        let t = ConnectionTemplate {
            name: c.name,
            description: c.description,
            icon: c.icon,
            protocol: c.protocol,
            host: c.host,
            port: c.port,
            username: c.username,
            domain: c.domain,
            tags: c.tags,
            protocol_config: c.protocol_config,
            updated_at: chrono::Utc::now(),
            ..old
        };
        let new = self.old.is_none();
        if let Some(Err(e)) = super::super::write(|s| if new { s.add_template(t) } else { s.update_template(t) }) {
            fail("Error Saving Template", &e);
            return;
        }
        self.t.saved = true;
    }
    pub(super) fn save(&mut self) {
        if let Some(t) = &self.template {
            return self.save_template((**t).clone());
        }
        if let Err(e) = self.check() {
            alert::show_validation_error(&Widget, &e);
            return;
        }
        let c = self.build();
        if let Err(e) = read(|s| self.t.check_macros(&c, &s.settings().keybindings)).unwrap_or(Ok(())) {
            alert::show_validation_error(&Widget, &e);
            return;
        }
        let password = (self.source == VAULT && !self.entry.on && !self.password.is_empty())
            .then(|| SecretString::from(self.password.as_str()));
        match self.old.clone() {
            None => self.t.saved = create(c, password.as_ref()),
            Some(old) => {
                update(old, c, password);
                self.t.saved = true;
            }
        }
    }
}

/// Creates the connection and stores its password. False when it failed.
pub fn create(c: Connection, password: Option<&SecretString>) -> bool {
    let Some(w) = win() else { return false };
    let r = w.state.borrow_mut().create_connection(c.clone());
    let id = match r {
        Ok(id) => id,
        Err(e) => {
            fail("Error Creating Connection", &e);
            return false;
        }
    };
    crate::vault_ops::schedule_spa_key_move(&w.state);
    if c.password_source == PasswordSource::Vault
        && let Some(pwd) = password
    {
        let s = w.state.borrow();
        let settings = s.settings().clone();
        let groups = s.list_groups_owned();
        let saved = s.get_connection(id).cloned();
        drop(s);
        crate::state::save_password_to_vault(
            &settings,
            &groups,
            saved.as_ref(),
            &c.name,
            &c.host,
            c.protocol,
            c.username.as_deref().unwrap_or_default(),
            pwd,
            id,
        );
    }
    w.reload();
    crate::ui::refresh();
    true
}

/// Saves an edited connection and moves its password along.
fn update(old: Connection, new: Connection, password: Option<SecretString>) {
    use crate::vault_ops::{PasswordCopy, same_password_address};
    let Some(w) = win() else { return };
    let id = old.id;
    let groups = w.state.borrow().list_groups_owned();
    let cross = new.password_source == PasswordSource::Vault
        && old.chosen_vault_entry().is_none()
        && new.chosen_vault_entry().is_none()
        && rustconn_core::secret::resolve_secret_backend(&old, &groups)
            != rustconn_core::secret::resolve_secret_backend(&new, &groups);
    let job = cross.then(|| {
        (w.state.borrow().settings().clone(), old.clone(), new.clone(), password.clone(), groups.clone())
    });
    let commit = move |result: Result<Option<PasswordCopy>, String>| {
        let receipt = match result {
            Ok(r) => r,
            Err(m) => return fail("Passwords Not Moved", &m),
        };
        let report = |message: &str, copy: Option<&PasswordCopy>| {
            let detail =
                copy.map_or_else(|| message.to_owned(), |r| format!("{message}\n\n{}", r.retained_message()));
            fail("Error Updating Connection", &detail);
        };
        let mut s = w.state.borrow_mut();
        let now = s.list_groups_owned();
        if cross
            && !s.get_connection(id).is_some_and(|c| same_password_address(s.settings(), &now, c, &old))
        {
            drop(s);
            report(&i18n("Passwords Not Moved"), receipt.as_ref());
            return;
        }
        let vault = new.password_source == PasswordSource::Vault;
        let route = s.remembered_route_snapshot();
        if let Err(e) = s.update_connection(id, new.clone()) {
            drop(s);
            report(&e, receipt.as_ref());
            return;
        }
        s.absorb_local_route_change(&route);
        crate::vault_ops::schedule_spa_key_move(&w.state);
        crate::vault_ops::remove_orphaned_spa_keys(s.settings(), &old, &new);
        if let Some(r) = receipt {
            let exclusive = r.exclusive_after_edit(&s);
            crate::utils::spawn_blocking_with_callback(
                move || r.finish(exclusive),
                |warning| {
                    if let Some(m) = warning {
                        crate::toast::show_warning_toast_on_active_window(&m);
                    }
                },
            );
        } else if !cross && vault {
            let live = s.list_connections_owned();
            if let Some(pwd) = &password {
                crate::vault_ops::save_edited_password(s.settings(), &now, &old, &new, pwd, &live);
            } else {
                let settings = s.settings().clone();
                let (old, new) = (old.clone(), new.clone());
                crate::utils::spawn_blocking_with_callback(
                    move || {
                        crate::state::migrate_vault_credential_for_edit(&settings, &now, &now, &old, &new, &live)
                    },
                    |r: Result<(), String>| {
                        if let Err(e) = r {
                            crate::toast::show_error_toast_on_active_window(&i18n_f(
                                "Failed to update vault entry: {}",
                                &[&e],
                            ));
                        }
                    },
                );
            }
        }
        drop(s);
        w.reload();
        w.terminal_notebook.refresh_connection_icon(id);
        crate::ui::refresh();
    };
    if let Some((settings, old, new, password, groups)) = job {
        crate::utils::spawn_blocking_with_callback(
            move || {
                crate::vault_ops::copy_connection_password(&settings, &groups, &groups, &old, &new, password.as_ref())
            },
            commit,
        );
    } else {
        commit(Ok(None));
    }
}
