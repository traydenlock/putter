//! Additional password backends: their list and their editor.
use std::path::PathBuf;

use rustconn_core::config::{
    AppSettings, ConfigManager, SecretBackendProfile, SecretBackendType as Backend, SecretSettings,
};
use uuid::Uuid;

use super::super::parts::*;
use super::super::{fail, read, win};
use super::apply::save_credentials;
use super::secrets::SecretsPage;
use crate::alert;
use crate::dialogs::backend_profiles::default_backend_label;
use crate::gtk4::Widget;
use crate::i18n::{i18n, i18n_f, ni18n_f};
use crate::ui::form::{Dialog, Form};

fn now() -> Option<AppSettings> {
    read(|s| s.settings().clone())
}
/// "Backends…" on the Secrets page. `secrets` are the settings being edited:
/// they take over the list, which is saved right when it changes.
pub fn row(f: &mut Form, secrets: &mut SecretSettings) {
    if let Some(n) = now() {
        secrets.backend_profiles = n.secrets.backend_profiles;
        secrets.default_profile_name = n.secrets.default_profile_name;
    }
    let count = secrets.backend_profiles.len() as u32;
    let sub = ni18n_f(
        "The default backend, {}, and {} other",
        "The default backend, {}, and {} others",
        count,
        &[&default_backend_label(secrets), &count.to_string()],
    );
    let mut open = false;
    f.group("", "", |f| open = f.action("key-round", "Backends…", &sub));
    if open {
        let name = secrets.default_profile_name.clone().unwrap_or_default();
        crate::ui::open(List { name: name.clone(), saved: name });
    }
}

fn save(settings: AppSettings) -> bool {
    let Some(w) = win() else { return false };
    let before = read(|s| s.settings().secrets.clone()).unwrap_or_default();
    let after = settings.secrets.clone();
    if let Err(e) = crate::state::with_state_mut(&w.state, |s| s.update_settings(settings)) {
        fail(&i18n("Could Not Save Settings"), &e);
        return false;
    }
    crate::state::with_state_mut(&w.state, |s| drop(s.take_persistence_failures()));
    save_credentials(before, after);
    crate::app::recheck_secret_backend_on_active_window();
    true
}

struct List {
    name: String,
    saved: String,
}
impl Dialog for List {
    fn size(&self) -> (f32, f32) {
        (560., 520.)
    }
    fn closed(&mut self) {
        if self.name != self.saved
            && let Some(mut n) = now()
        {
            n.secrets.default_profile_name = some_text(&self.name);
            save(n);
        }
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Backends"));
        let Some(settings) = now() else { return };
        let mut remove = None;
        let about = "Each connection or group can take its passwords from one of these instead of the default backend.";
        let add = f.group_with("", about, Some(("plus", "Add Backend")), |f| {
            f.entry("Name of the Default Backend", &mut self.name);
            for p in &settings.secrets.backend_profiles {
                let sub: Vec<String> =
                    [Some(type_label(&p.settings)), storage_detail(&p.settings)].into_iter().flatten().collect();
                let hit = f.item(
                    p.id,
                    "key-round",
                    &p.name,
                    &sub.join(" · "),
                    &[],
                    &[("pencil", "Edit Backend"), ("trash-2", "Remove Backend")],
                    false,
                );
                match hit.button {
                    Some(0) => crate::ui::open(Editor::of(p.clone())),
                    Some(_) => remove = Some(p.clone()),
                    None => {}
                }
            }
        });
        if add {
            new(Slot::default());
        }
        if let Some(p) = remove {
            ask_remove(&p);
        }
    }
}
/// The groups and connections that use a backend.
fn users(id: Uuid) -> Vec<String> {
    read(|s| {
        let mut groups: Vec<String> = s
            .list_groups()
            .iter()
            .filter(|g| !g.secret_backend_off && g.secret_backend == Some(id))
            .map(|g| i18n_f("group “{}”", &[&g.name]))
            .collect();
        let mut connections: Vec<String> = s
            .list_connections()
            .iter()
            .filter(|c| !c.secret_backend_off && c.secret_backend == Some(id))
            .map(|c| format!("“{}”", c.name))
            .collect();
        groups.sort();
        connections.sort();
        groups.extend(connections);
        groups
    })
    .unwrap_or_default()
}
fn ask_remove(p: &SecretBackendProfile) {
    let users = users(p.id);
    let mut body = if users.is_empty() {
        i18n("Its settings and the passwords it keeps in the system keyring for RustConn are removed. Passwords stored in the backend itself are not touched.")
    } else {
        let names = if users.len() <= 5 {
            users.join(", ")
        } else {
            let more = users.len() - 5;
            ni18n_f("{} and {} other", "{} and {} others", more as u32, &[&users[..5].join(", "), &more.to_string()])
        };
        i18n_f("Used by {}. Saved passwords stay in this backend. Future password operations will use the default backend until you choose another one.", &[&names])
    };
    let bitwarden = p.settings.preferred_backend == Backend::Bitwarden;
    if bitwarden {
        body.push_str("\n\n");
        body.push_str(&i18n("Its Bitwarden account is signed out on this computer and its local copy of the vault is deleted."));
    }
    let id = p.id;
    alert::show_confirm(&Widget, &i18n_f("Remove “{}”?", &[&p.name]), &body, &i18n("Remove"), true, move |yes| {
        let Some(mut n) = now().filter(|_| yes) else { return };
        n.secrets.backend_profiles.retain(|p| p.id != id);
        if save(n) && bitwarden {
            forget_account(id);
        }
    });
}
fn forget_account(id: Uuid) {
    let Ok(root) = ConfigManager::new().map(|m| m.config_dir().to_path_buf()) else { return };
    crate::utils::spawn_blocking_with_callback(
        move || {
            let dir = SecretBackendProfile::data_dir(&root, id);
            let _ = crate::async_utils::with_runtime(|rt| {
                rt.block_on(async {
                    if let Err(e) = rustconn_core::secret::logout_in(Some(&dir)).await {
                        tracing::debug!(%e, "could not sign out of Bitwarden");
                    }
                });
            });
            rustconn_core::secret::clear_session_key_in(Some(&dir));
            rustconn_core::config::remove_profile_data_dir(&root, id)
        },
        |r| {
            if let Err(e) = r {
                tracing::warn!(%e, "could not delete the data of a removed backend");
            }
        },
    );
}

/// Makes a backend; its id goes to `done`.
pub fn new(done: Slot<Uuid>) {
    let Ok(root) = ConfigManager::new().map(|m| m.config_dir().to_path_buf()) else { return };
    let kind = read(|s| s.settings().secrets.preferred_backend).unwrap_or_default();
    let p = SecretBackendProfile::new(i18n("New Backend"), kind, &root);
    let mut e = Editor::of(p);
    e.done = Some(done);
    e.page.wizard = true;
    e.page.s.kdbx_enabled = true;
    e.p.name = e.page_name();
    e.auto_name = e.p.name.clone();
    crate::ui::open(e);
}
struct Editor {
    p: SecretBackendProfile,
    server: String,
    page: SecretsPage,
    step: usize,
    auto_name: String,
    /// Set for a new backend.
    done: Option<Slot<Uuid>>,
}
impl Editor {
    fn of(p: SecretBackendProfile) -> Self {
        Editor {
            server: p.settings.bitwarden_server_url.clone().unwrap_or_default(),
            page: SecretsPage::new(p.settings.clone(), true, false),
            step: 0,
            auto_name: String::new(),
            done: None,
            p,
        }
    }
    fn page_name(&self) -> String {
        backend_choices().get(self.page.index()).map_or_else(|| i18n("New Backend"), |c| c.label.clone())
    }
    fn is_bitwarden(&self) -> bool {
        self.page.selected() == Backend::Bitwarden
    }
    fn server_rows(&mut self, f: &mut Form) {
        f.entry("Bitwarden Server (optional)", &mut self.server);
        self.page.s.bitwarden_server_url = some_text(&self.server);
    }
    fn command_row(&self, f: &mut Form) {
        let Some(dir) = &self.p.settings.bitwarden_data_dir else { return };
        let c = sign_in_command(dir, &self.server);
        if f.item("command", "terminal", &i18n("Sign In Command"), &c, &[], &[("copy", "Copy")], false).button.is_some() {
            crate::ui::copy_text(c);
        }
    }
    fn save(&mut self, f: &mut Form) {
        let name = self.p.name.trim().to_string();
        let wrong = |t: &str| alert::show_validation_error(&Widget, &i18n(t));
        if name.is_empty() {
            return wrong("Enter a name for the backend");
        }
        let mut n = self.page.collect();
        if self.done.is_some() {
            let keepass = is_keepass(&n);
            if keepass && n.kdbx_path.is_none() {
                return wrong("Choose a KeePass database file in the previous step");
            }
            n.kdbx_enabled = keepass;
        }
        n.backend_profiles.clear();
        n.default_profile_name = None;
        n.bitwarden_server_url = some_text(&self.server);
        self.p.name = name;
        self.p.settings = n;
        let Some(mut all) = now() else { return };
        let list = &mut all.secrets.backend_profiles;
        match list.iter_mut().find(|p| p.id == self.p.id) {
            Some(p) => *p = self.p.clone(),
            None => list.push(self.p.clone()),
        }
        if !save(all) {
            return;
        }
        if self.is_bitwarden()
            && let (Some(url), Some(dir)) = (some_text(&self.server), self.p.settings.bitwarden_data_dir.clone())
        {
            point_account_at_server(dir, url);
        }
        if let Some(d) = &self.done {
            d.put(self.p.id);
        }
        f.close = true;
    }
}
impl Dialog for Editor {
    fn size(&self) -> (f32, f32) {
        if self.done.is_some() { (520., 560.) } else { (600., 600.) }
    }
    fn guarded(&self) -> bool {
        true
    }
    fn draw(&mut self, f: &mut Form) {
        self.page.poll();
        let mut none = SecretSettings::default();
        let about = "Leave the server empty for bitwarden.com. For Vaultwarden, a self-hosted or an EU server enter its address, e.g. https://vault.bitwarden.eu.";
        if self.done.is_none() {
            f.title(i18n("Edit Backend"));
            f.cancel_button();
            if f.header_end("Save", true) {
                return self.save(f);
            }
            let bw = self.is_bitwarden();
            f.group("", if bw { about } else { "" }, |f| {
                f.entry("Name", &mut self.p.name);
                if bw {
                    self.server_rows(f);
                    self.command_row(f);
                }
            });
            self.page.main_group(f, &mut none);
            self.page.groups(f);
            return;
        }
        if self.step == 0 {
            f.cancel_button();
        } else if f.header_start_icon("arrow-left", "Back") {
            self.step -= 1;
            f.refocus();
        }
        match self.step {
            0 => {
                f.title(i18n("New Backend"));
                f.group("", "Choose where this backend keeps passwords. The next steps ask for its settings.", |f| {
                    let c = backend_choices();
                    let names: Vec<_> = c.iter().map(|c| c.label.clone()).collect();
                    let mut at = self.page.index();
                    let sub = c.get(at).map(|c| c.description.clone()).unwrap_or_default();
                    if f.combo("Backend", &sub, &mut at, &names) {
                        self.page.select(at);
                        if self.p.name.trim().is_empty() || self.p.name == self.auto_name {
                            self.p.name = self.page_name();
                            self.auto_name = self.p.name.clone();
                        }
                    }
                    f.entry("Name", &mut self.p.name);
                });
            }
            1 => {
                f.title(i18n("Settings"));
                if self.is_bitwarden() {
                    f.group("", about, |f| self.server_rows(f));
                }
                self.page.groups(f);
            }
            _ => {
                f.title(i18n("Sign In and Check"));
                if self.is_bitwarden() {
                    f.group("", "Run once in a terminal to sign this account in", |f| self.command_row(f));
                }
                let bw = self.is_bitwarden();
                f.group("Status", "Check that the backend is ready, then create it.", |f| {
                    self.page.check_rows(f);
                    if bw {
                        self.page.vault_status(f);
                    }
                });
                if f.header_end("Create", true) {
                    self.save(f);
                }
                return;
            }
        }
        if f.header_end("Next", !self.p.name.trim().is_empty()) {
            self.step += 1;
            f.refocus();
        }
    }
}
fn quote(t: &str) -> String {
    format!("'{}'", t.replace('\'', r"'\''"))
}
fn sign_in_command(dir: &std::path::Path, server: &str) -> String {
    let dir = quote(&dir.display().to_string());
    match server.trim() {
        "" => format!("BITWARDENCLI_APPDATA_DIR={dir} bw login"),
        s => format!("(export BITWARDENCLI_APPDATA_DIR={dir}; bw config server {} && bw login)", quote(s)),
    }
}
fn point_account_at_server(dir: PathBuf, server: String) {
    crate::utils::spawn_blocking_with_callback(
        move || {
            crate::async_utils::with_runtime(|rt| {
                rt.block_on(rustconn_core::secret::configure_server_in(Some(&dir), &server))
            })
        },
        |r| match r {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!(%e, "could not set the Bitwarden server"),
            Err(e) => tracing::warn!(%e, "no runtime to set the Bitwarden server"),
        },
    );
}
