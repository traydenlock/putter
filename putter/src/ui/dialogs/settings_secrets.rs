//! The Secrets page of Settings, also used to edit an additional backend.
use std::path::PathBuf;

use rustconn_core::config::{SecretBackendType as Backend, SecretSettings, UnlockMode};
use rustconn_core::error::SecretError;
use rustconn_core::secret::{self, CredentialStorage as Storage, PortableStoreSetup, SaveLocation};
use secrecy::{ExposeSecret, SecretString};

use super::super::parts::*;
use super::super::{fail, ok, win};
use super::backends;
use crate::dialogs::settings::secrets_tab::{detection::*, keyring::*, logic::*};
use crate::i18n::{i18n, i18n_f};
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};

/// A state in words and its kind: "success", "warning", "error" or "dim-label".
type Status = (String, &'static str);
type Apply = Box<dyn FnOnce(&mut SecretsPage) + Send>;

const READ_ONLY: (&str, &str) = ("Read-only mode", "Block writes to this vault; only read secrets");
const ROOT_SEARCH: (&str, &str) = (
    "Search from vault root",
    "Look up secrets anywhere in the vault, not just the RustConn folder. The first entry with a matching name is used",
);

pub struct SecretsPage {
    pub s: SecretSettings,
    /// Which parts are shown: an additional backend has fewer.
    pub profile: bool,
    pub wizard: bool,
    backend: usize,
    pub kdbx_path: String,
    key_file: String,
    yubikey: String,
    kdbx_password: String,
    bw_password: String,
    bw_id: String,
    bw_secret: String,
    op_token: String,
    pb_url: String,
    pb_passphrase: String,
    pass_dir: String,
    portable_path: String,
    portable_passphrase: String,
    portable_confirm: String,
    storage: [Storage; 5],
    save_in: SaveIn,
    save_in_shown: bool,
    organizations_asked: bool,
    chosen: Slot<SaveIn>,
    changed_passphrase: Slot<(SecretString, usize)>,
    found: Option<SecretCliDetection>,
    status: [Status; 7],
    portable_status: Status,
    file_status: [Status; 2],
    file_status_for: PathBuf,
    jobs: Vec<(&'static str, Job<Apply>)>,
}
const KDBX: usize = 0;
const BW: usize = 1;
const OP: usize = 2;
const PB: usize = 3;
const PORTABLE: usize = 4;
// Backends with only a status.
const PASS: usize = 4;
const PROTON: usize = 5;

fn text(s: &Option<SecretString>) -> String {
    s.as_ref().map(|s| s.expose_secret().to_string()).unwrap_or_default()
}
fn path_text(p: &Option<PathBuf>) -> String {
    p.as_ref().map(|p| p.display().to_string()).unwrap_or_default()
}
fn secret(t: &str) -> Option<SecretString> {
    (!t.is_empty()).then(|| SecretString::from(t.to_string()))
}
fn to_path(t: &str) -> Option<PathBuf> {
    some_text(t).map(|t| expand(&t))
}
fn dim(t: &str) -> Status {
    (i18n(t), "dim-label")
}
fn error(t: impl Into<String>) -> Status {
    (t.into(), "error")
}
/// What to keep of a typed credential: the plain value for this run, and the
/// encrypted one. A placeholder makes the settings encrypt the plain value.
fn keep(storage: Storage, typed: &str, old: &Option<String>, in_memory: bool) -> (Option<SecretString>, Option<String>) {
    match storage {
        Storage::EncryptedFile if typed.is_empty() => (None, old.clone()),
        Storage::EncryptedFile => {
            (secret(typed), old.clone().or_else(|| Some("encrypted_password_placeholder".into())))
        }
        Storage::SystemKeyring => (secret(typed), None),
        Storage::None => (secret(typed).filter(|_| in_memory), None),
    }
}
fn open_terminal(program: &str, command: &str) -> Status {
    let started = terminal_launchers(program, command).iter().any(|(term, args)| {
        rustconn_core::which::is_available(term)
            && std::process::Command::new(term).args(args).spawn().is_ok()
    });
    if started { (i18n("Check terminal"), "warning") } else { error(i18n("No terminal found")) }
}
fn count_status(path: PathBuf, portable: bool) -> Status {
    if !path.exists() {
        return dim("Not created yet");
    }
    let n = if portable {
        secret::portable_entry_count(&path).map_err(|e| e.to_string())
    } else {
        secret::migration::encrypted_entry_count(&path).map_err(|e| e.to_string())
    };
    match n {
        Ok(0) => dim("Ready, no passwords yet"),
        Ok(n) => (i18n_f("Passwords stored: {}", &[&n.to_string()]), "success"),
        Err(e) => error(i18n_f("Cannot read the file: {}", &[&e])),
    }
}

impl SecretsPage {
    pub fn new(s: SecretSettings, profile: bool, wizard: bool) -> Self {
        let checking = || dim("Detecting…");
        let kdbx = match (s.kdbx_enabled, s.kdbx_path.is_some()) {
            (true, true) => (i18n("Configured"), "success"),
            (true, false) => (i18n("Database path required"), "warning"),
            _ => dim("Disabled"),
        };
        let mut p = SecretsPage {
            profile,
            wizard,
            backend: backend_to_index(s.preferred_backend) as usize,
            kdbx_path: path_text(&s.kdbx_path),
            key_file: path_text(&s.kdbx_key_file),
            yubikey: s.kdbx_yubikey_slot.clone().unwrap_or_default(),
            kdbx_password: text(&s.kdbx_password),
            bw_password: text(&s.bitwarden_password),
            bw_id: text(&s.bitwarden_client_id),
            bw_secret: text(&s.bitwarden_client_secret),
            op_token: text(&s.onepassword_service_account_token),
            pb_url: s.passbolt_server_url.clone().unwrap_or_default(),
            pb_passphrase: text(&s.passbolt_passphrase),
            pass_dir: path_text(&s.pass_store_dir),
            portable_path: path_text(&s.portable_file_path),
            portable_passphrase: text(&s.portable_passphrase),
            portable_confirm: text(&s.portable_passphrase),
            storage: [
                s.kdbx_storage(),
                s.bitwarden_storage(),
                s.onepassword_storage(),
                s.passbolt_storage(),
                s.portable_storage(),
            ],
            save_in: SaveIn::of(&s),
            save_in_shown: s.bitwarden_organization_id.is_some(),
            organizations_asked: false,
            chosen: Slot::default(),
            changed_passphrase: Slot::default(),
            found: None,
            status: [kdbx, checking(), checking(), checking(), checking(), checking(), checking()],
            portable_status: (String::new(), "dim-label"),
            file_status: [dim("Checking…"), dim("Checking…")],
            file_status_for: PathBuf::new(),
            jobs: Vec::new(),
            s,
        };
        p.detect();
        p.from_keyring();
        p.count(false);
        p
    }
    fn run(&mut self, key: &'static str, work: impl FnOnce() -> Apply + Send + 'static) {
        self.jobs.retain(|j| j.0 != key);
        let mut j = Job::default();
        j.start(work);
        self.jobs.push((key, j));
    }
    fn busy(&self, key: &str) -> bool {
        self.jobs.iter().any(|j| j.0 == key)
    }
    /// Uses what background work found.
    pub fn poll(&mut self) {
        let done: Vec<Apply> = self.jobs.iter_mut().filter_map(|j| j.1.done()).collect();
        self.jobs.retain(|j| j.1.busy);
        for d in done {
            d(self);
        }
        if let Some(c) = self.chosen.take() {
            self.save_in = c;
        }
        if let Some((new, count)) = self.changed_passphrase.take() {
            self.portable_passphrase = new.expose_secret().to_string();
            self.portable_confirm = self.portable_passphrase.clone();
            self.portable_status =
                (i18n_f("Passphrase changed. Passwords encrypted again: {}", &[&count.to_string()]), "success");
        }
    }
    fn detect(&mut self) {
        let dir = some_text(&self.pass_dir);
        let account = self.s.bitwarden_data_dir.clone();
        self.run("detect", move || {
            let mut d = detect_secret_backends(dir);
            if let Some(a) = account.filter(|_| d.bitwarden_installed) {
                d.bitwarden_status = Some(check_bitwarden_status_sync(&d.bitwarden_cmd, Some(&a)).to_status_pair());
            }
            Box::new(move |p| {
                secret::set_bw_cmd(&d.bitwarden_cmd);
                let none = || error(i18n("Not installed"));
                p.status[BW] = d.bitwarden_status.clone().unwrap_or_else(none);
                p.status[OP] = d.onepassword_status.clone().unwrap_or_else(none);
                p.status[PB] = d.passbolt_status.clone().unwrap_or_else(none);
                p.status[PASS] = d.pass_status.clone().unwrap_or_else(none);
                p.status[PROTON] = d.proton_pass_status.clone().unwrap_or_else(none);
                if !d.keyring_available() {
                    for i in 0..4 {
                        if p.storage[i] == Storage::SystemKeyring {
                            p.status[i] = (i18n("No keyring service responding"), "warning");
                        }
                    }
                }
                if p.pb_url.is_empty() {
                    p.pb_url = d.passbolt_server_url.clone().unwrap_or_default();
                }
                p.found = Some(d);
            })
        });
    }
    /// Fills in the credential of the chosen backend that the keyring holds.
    fn from_keyring(&mut self) {
        let scope = self.s.keyring_scope.clone();
        match index_to_backend(self.backend as u32) {
            Backend::Bitwarden if self.storage[BW] == Storage::SystemKeyring => {
                let dir = self.s.bitwarden_data_dir.clone();
                self.run("keyring", move || {
                    let status = get_bw_password_from_keyring(scope.as_deref()).map(|password| {
                        let s = check_bitwarden_status_sync(&secret::get_bw_cmd(), dir.as_deref());
                        if !s.should_try_unlock() {
                            return s.to_status_pair();
                        }
                        match secret::unlock_vault_blocking_in(dir.as_deref(), &password) {
                            Ok(key) => {
                                secret::set_session_key_in(dir.as_deref(), key);
                                BwVaultStatus::Unlocked.to_status_pair()
                            }
                            Err(e) => {
                                tracing::warn!(%e, "could not unlock Bitwarden with the saved password");
                                BwVaultStatus::Locked.to_status_pair()
                            }
                        }
                    });
                    Box::new(move |p| {
                        if let Some(s) = status {
                            if s.1 == "success" {
                                crate::app::recheck_secret_backend_on_active_window();
                            }
                            p.status[BW] = s;
                        }
                    })
                });
            }
            Backend::OnePassword if self.storage[OP] == Storage::SystemKeyring => self.run("keyring", move || {
                let t = get_op_token_from_keyring(scope.as_deref());
                Box::new(move |p| {
                    if t.is_some() {
                        p.op_token = text(&t);
                        p.status[OP] = (i18n("Token loaded from keyring"), "success");
                    }
                })
            }),
            Backend::Passbolt if self.storage[PB] == Storage::SystemKeyring => self.run("keyring", move || {
                let t = get_pb_passphrase_from_keyring(scope.as_deref());
                Box::new(move |p| {
                    if t.is_some() {
                        p.pb_passphrase = text(&t);
                    }
                })
            }),
            Backend::KeePassXc | Backend::KdbxFile if self.storage[KDBX] == Storage::SystemKeyring => {
                self.run("keyring", move || {
                    let t = get_kdbx_password_from_keyring(scope.as_deref());
                    Box::new(move |p| {
                        if t.is_some() {
                            p.kdbx_password = text(&t);
                        }
                    })
                });
            }
            Backend::PortableEncryptedFile if self.storage[PORTABLE] == Storage::SystemKeyring => {
                self.run("keyring", move || {
                    let t = get_portable_passphrase_from_keyring(scope.as_deref());
                    Box::new(move |p| {
                        if t.is_some() {
                            p.portable_passphrase = text(&t);
                            p.portable_confirm = text(&t);
                        }
                    })
                });
            }
            _ => {}
        }
    }
    fn portable_file(&self) -> PathBuf {
        secret::resolve_portable_store_path(to_path(&self.portable_path).as_deref())
    }
    fn count(&mut self, again: bool) {
        let portable = self.portable_file();
        if !again && portable == self.file_status_for {
            return;
        }
        self.file_status_for = portable.clone();
        self.run("count", move || {
            let all = [count_status(secret::default_encrypted_store_path(), false), count_status(portable, true)];
            Box::new(move |p| p.file_status = all)
        });
    }
    pub fn selected(&self) -> Backend {
        index_to_backend(self.backend as u32)
    }
    pub fn select(&mut self, index: usize) {
        self.backend = index;
        self.from_keyring();
    }
    pub fn index(&self) -> usize {
        self.backend
    }

    /// The settings as edited. `self.s` still holds what was loaded.
    pub fn collect(&self) -> SecretSettings {
        let old = &self.s;
        let mut n = old.clone();
        n.preferred_backend = self.selected();
        n.kdbx_path = to_path(&self.kdbx_path);
        n.kdbx_key_file = to_path(&self.key_file).filter(|_| old.kdbx_use_key_file);
        n.kdbx_yubikey_slot = some_text(&self.yubikey);
        let st = &self.storage;
        (n.kdbx_password, n.kdbx_password_encrypted) = if old.kdbx_use_password {
            keep(st[KDBX], &self.kdbx_password, &old.kdbx_password_encrypted, true)
        } else {
            (None, None)
        };
        (n.bitwarden_password, n.bitwarden_password_encrypted) =
            keep(st[BW], &self.bw_password, &old.bitwarden_password_encrypted, false);
        // The API key is always kept, with the master password's choice of place.
        let place = if st[BW] == Storage::SystemKeyring { st[BW] } else { Storage::EncryptedFile };
        ((n.bitwarden_client_id, n.bitwarden_client_id_encrypted), (n.bitwarden_client_secret, n.bitwarden_client_secret_encrypted)) =
            if old.bitwarden_use_api_key {
                (
                    keep(place, &self.bw_id, &old.bitwarden_client_id_encrypted, true),
                    keep(place, &self.bw_secret, &old.bitwarden_client_secret_encrypted, true),
                )
            } else {
                ((None, None), (None, None))
            };
        (n.onepassword_service_account_token, n.onepassword_service_account_token_encrypted) =
            keep(st[OP], &self.op_token, &old.onepassword_service_account_token_encrypted, false);
        (n.passbolt_passphrase, n.passbolt_passphrase_encrypted) =
            keep(st[PB], &self.pb_passphrase, &old.passbolt_passphrase_encrypted, false);
        let typed = if self.unconfirmed() { "" } else { &self.portable_passphrase };
        (n.portable_passphrase, n.portable_passphrase_encrypted) =
            keep(st[PORTABLE], typed, &old.portable_passphrase_encrypted, true);
        n.kdbx_save_to_keyring = st[KDBX] == Storage::SystemKeyring;
        n.bitwarden_save_to_keyring = st[BW] == Storage::SystemKeyring;
        n.onepassword_save_to_keyring = st[OP] == Storage::SystemKeyring;
        n.passbolt_save_to_keyring = st[PB] == Storage::SystemKeyring;
        n.portable_save_to_keyring = st[PORTABLE] == Storage::SystemKeyring;
        n.passbolt_server_url = some_text(&self.pb_url);
        n.pass_store_dir = to_path(&self.pass_dir);
        n.portable_file_path = to_path(&self.portable_path);
        n.carry_over_runtime_secrets(old);
        self.save_in.apply(&mut n);
        n
    }
    /// A new portable file's passphrase was typed only once.
    pub fn unconfirmed(&self) -> bool {
        portable_passphrase_is_unconfirmed(&self.portable_file(), &self.portable_passphrase, &self.portable_confirm)
    }
    fn local(&self) -> LocalBackendState {
        LocalBackendState {
            kdbx_enabled: self.s.kdbx_enabled,
            kdbx_path: to_path(&self.kdbx_path),
            portable_passphrase_entered: !self.portable_passphrase.is_empty(),
            in_wizard: self.wizard,
        }
    }
    pub fn check_rows(&self, f: &mut Form) {
        let d = self.found.as_ref();
        let version = |v: fn(&SecretCliDetection) -> &Option<String>| {
            Some(match d {
                None => i18n("Detecting…"),
                Some(d) => v(d).as_ref().map_or_else(|| i18n("Not installed"), |v| format!("v{v}")),
            })
        };
        let v = match self.selected() {
            Backend::KeePassXc | Backend::KdbxFile => version(|d| &d.keepassxc_version),
            Backend::Bitwarden => version(|d| &d.bitwarden_version),
            Backend::OnePassword => version(|d| &d.onepassword_version),
            Backend::Passbolt => version(|d| &d.passbolt_version),
            Backend::Pass => version(|d| &d.pass_version),
            Backend::ProtonPass => version(|d| &d.proton_pass_version),
            _ => None,
        };
        if let Some(v) = v {
            f.info("Version", &v);
        }
        let ready = if self.found.is_none() && backend_needs_probe(self.selected()) {
            i18n("Checking…")
        } else {
            backend_readiness(d, self.selected(), &self.local()).label()
        };
        f.info("Status", &ready);
    }
    pub fn main_group(&mut self, f: &mut Form, all: &mut SecretSettings) {
        f.group("Secret Backend", "Choose how passwords are stored", |f| {
            let choices = backend_choices();
            let names: Vec<_> = choices.iter().map(|c| c.label.clone()).collect();
            let sub = choices.get(self.backend).map(|c| c.description.clone()).unwrap_or_default();
            if f.combo("Backend", &sub, &mut self.backend, &names) {
                self.from_keyring();
            }
            self.check_rows(f);
            if self.profile {
                return;
            }
            f.switch("Also read from the encrypted file", "Look for passwords in this computer's encrypted file too, so ones saved before you switched backend still resolve", &mut self.s.enable_fallback);
            if f.row_button("Move between stores", "Copy the passwords you already have from one store into another, for example into the portable file", "Copy Passwords…") {
                super::transfer::open(to_path(&self.portable_path));
            }
        });
        if !self.profile {
            backends::row(f, all);
        }
    }
    fn storage(&mut self, f: &mut Form, title: &str, which: usize) {
        let options = [
            (Storage::None, i18n("Don't save")),
            (Storage::EncryptedFile, i18n("Encrypted file (machine-specific)")),
            (Storage::SystemKeyring, i18n("System keyring (recommended)")),
        ];
        let before = self.storage[which];
        if f.pick(title, "How to persist the credential between sessions", &mut self.storage[which], &options)
            && self.storage[which] == Storage::SystemKeyring
            && self.found.as_ref().is_some_and(|d| !d.keyring_available())
        {
            self.storage[which] = before;
            let s = (i18n("No keyring service responding"), "warning");
            if which == PORTABLE { self.portable_status = s } else { self.status[which] = s }
        }
    }
    /// The groups of the chosen backend.
    pub fn groups(&mut self, f: &mut Form) {
        match self.selected() {
            Backend::Bitwarden => f.scope("bw", |f| self.bitwarden(f)),
            Backend::OnePassword => f.scope("op", |f| self.onepassword(f)),
            Backend::Passbolt => f.scope("pb", |f| self.passbolt(f)),
            Backend::Pass => f.scope("pass", |f| self.pass(f)),
            Backend::ProtonPass => f.scope("proton", |f| self.proton(f)),
            Backend::EncryptedFile => f.group("Encrypted File", "Credentials in a file on this computer. The key is derived from this machine, so the file cannot be opened anywhere else — and cannot be recovered if the machine is lost.", |f| {
                f.info("File path", &secret::default_encrypted_store_path().display().to_string());
                f.info("File", &self.file_status[0].0);
            }),
            Backend::PortableEncryptedFile => f.scope("portable", |f| self.portable(f)),
            Backend::KeePassXc | Backend::KdbxFile => f.scope("kdbx", |f| self.keepass(f)),
            Backend::LibSecret | Backend::MacOsKeychain => {
                if self.profile {
                    f.text(i18n("This backend has no settings. Continue to check that it is ready."));
                }
            }
        }
        let none = |i: usize| self.storage[i] == Storage::None;
        let asks = match self.selected() {
            Backend::Bitwarden => none(BW),
            Backend::KeePassXc | Backend::KdbxFile => self.s.kdbx_enabled && self.s.kdbx_use_password && none(KDBX),
            Backend::PortableEncryptedFile => none(PORTABLE),
            _ => false,
        };
        if asks {
            let mut o = vec![(UnlockMode::OnDemand, i18n("When RustConn needs it"))];
            if !self.profile {
                o.push((UnlockMode::AtStartup, i18n("At startup")));
            }
            o.push((UnlockMode::Manual, i18n("Only manually")));
            f.group("", "", |f| {
                f.pick("Unlock the vault", "When RustConn asks for the password it does not store", &mut self.s.unlock_mode, &o);
            });
        }
    }
    fn bitwarden(&mut self, f: &mut Form) {
        // Ask once per unlocked vault whether there are places to choose from.
        if self.status[BW].1 == "success" && !self.organizations_asked {
            self.organizations_asked = true;
            let s = self.for_bitwarden();
            self.run("orgs", move || {
                let has = crate::vault_ops::bitwarden_has_organizations(&s) == Some(true);
                Box::new(move |p| p.save_in_shown |= has)
            });
        }
        f.group("Bitwarden", "Configure Bitwarden CLI integration", |f| {
            f.password("Master Password", &mut self.bw_password);
            self.storage(f, "Save master password", BW);
            f.switch(
                "Use API key authentication",
                "For automation or 2FA methods not supported by CLI (FIDO2, Duo)",
                &mut self.s.bitwarden_use_api_key,
            );
            if self.s.bitwarden_use_api_key {
                f.entry_hint("Client ID", "From Bitwarden web vault → Settings → Security → Keys", &mut self.bw_id, "client_id");
                f.password("Client Secret", &mut self.bw_secret);
            }
            if !self.wizard {
                self.vault_status(f);
            }
            f.switch(READ_ONLY.0, READ_ONLY.1, &mut self.s.bitwarden_read_only);
            f.switch(ROOT_SEARCH.0, ROOT_SEARCH.1, &mut self.s.bitwarden_root_search);
            f.switch(
                "Keep the CLI running (faster)",
                "Keep one Bitwarden CLI process running for the session instead of starting one per lookup. Much faster, but the unlocked vault stays in the CLI's memory while unlocked. Falls back automatically on an older CLI",
                &mut self.s.bitwarden_persistent_cli,
            );
            if self.save_in_shown && f.row_button("Save In", &self.save_in.label(), "Choose…") {
                crate::ui::open(SaveInDialog::new(self.for_bitwarden(), self.chosen.clone()));
            }
        });
    }
    fn for_bitwarden(&self) -> SecretSettings {
        let mut s = self.s.clone();
        s.preferred_backend = Backend::Bitwarden;
        s
    }
    pub fn vault_status(&mut self, f: &mut Form) {
        let sub = format!("{} · {}", self.status[BW].0, i18n("Login with 'bw login' in terminal first"));
        let can = self.found.as_ref().is_some_and(|d| d.bitwarden_installed) && !self.busy("unlock");
        if f.enabled(can, |f| f.row_button("Vault Status", &sub, "Unlock")) {
            self.unlock();
        }
    }
    fn unlock(&mut self) {
        let saved = self.storage[BW] == Storage::SystemKeyring;
        let use_saved = self.bw_password.is_empty() && saved;
        if self.bw_password.is_empty() && !saved {
            self.status[BW] = (i18n("Enter password"), "warning");
            return;
        }
        self.status[BW] = dim("Unlocking…");
        let (dir, scope) = (self.s.bitwarden_data_dir.clone(), self.s.keyring_scope.clone());
        let api = self.s.bitwarden_use_api_key.then(|| ApiSignIn {
            server: self.s.bitwarden_server_url.clone(),
            scope: scope.clone(),
            typed: non_empty_pair(&self.bw_id, &self.bw_secret),
        });
        let typed = SecretString::from(self.bw_password.clone());
        self.run("unlock", move || {
            let work = || -> Result<(), Status> {
                let password = if use_saved {
                    get_bw_password_from_keyring(scope.as_deref()).ok_or((i18n("Enter password"), "warning"))?
                } else {
                    typed
                };
                if let Some(a) = api {
                    sign_in_with_api_key(dir.as_deref(), a).map_err(|e| {
                        tracing::warn!(%e, "Bitwarden API key sign-in failed");
                        error(i18n("Sign-in with the API key failed"))
                    })?;
                }
                let key = secret::unlock_vault_blocking_in(dir.as_deref(), &password).map_err(|e| {
                    let e = e.to_string();
                    tracing::warn!(%e, "Bitwarden unlock failed");
                    error(i18n(if e.contains("Invalid master password") {
                        "Invalid password"
                    } else if e.contains("not logged in") {
                        "Not logged in"
                    } else {
                        "Unlock failed"
                    }))
                })?;
                if saved && !use_saved {
                    save_bw_password_to_keyring(scope.as_deref(), password.expose_secret());
                }
                secret::set_session_key_in(dir.as_deref(), key);
                note_bitwarden_unlocked();
                Ok(())
            };
            let r = work();
            Box::new(move |p| match r {
                Ok(()) => {
                    p.status[BW] = (i18n("Unlocked"), "success");
                    if let Some(d) = &mut p.found {
                        d.mark_bitwarden_unlocked();
                    }
                    crate::app::recheck_secret_backend_on_active_window();
                }
                Err(s) => p.status[BW] = s,
            })
        });
    }
    fn onepassword(&mut self, f: &mut Form) {
        f.group("1Password", "Configure 1Password CLI integration", |f| {
            f.password("Service Account Token", &mut self.op_token);
            self.storage(f, "Save token", OP);
            let sub = format!("{} · {}", self.status[OP].0, i18n("Sign in with 'op signin' in terminal or use biometric unlock"));
            let d = self.found.as_ref();
            if f.enabled(d.is_some_and(|d| d.onepassword_installed), |f| f.row_button("Account Status", &sub, "Sign In")) {
                let cmd = d.map_or("op".to_string(), |d| d.onepassword_cmd.clone());
                self.status[OP] = open_terminal(&cmd, "signin");
            }
            f.switch(READ_ONLY.0, READ_ONLY.1, &mut self.s.onepassword_read_only);
            f.switch(ROOT_SEARCH.0, ROOT_SEARCH.1, &mut self.s.onepassword_root_search);
        });
    }
    fn passbolt(&mut self, f: &mut Form) {
        f.group("Passbolt", "Configure Passbolt CLI integration", |f| {
            f.entry_hint("Server URL", "Passbolt web vault address", &mut self.pb_url, "https://passbolt.example.org");
            f.password("GPG Passphrase", &mut self.pb_passphrase);
            self.storage(f, "Save passphrase", PB);
            let sub = format!("{} · {}", self.status[PB].0, i18n("Configure with 'passbolt configure' in terminal"));
            let on = self.found.as_ref().is_some_and(|d| d.passbolt_installed);
            if f.enabled(on, |f| f.row_button("Server Status", &sub, "Open Vault")) {
                match some_text(&self.pb_url).or_else(read_passbolt_server_url_sync) {
                    Some(u) => crate::ui::open_url(&u),
                    None => {
                        self.status[PB] = (i18n("Enter server URL or run 'passbolt configure'"), "warning");
                    }
                }
            }
            f.switch(READ_ONLY.0, READ_ONLY.1, &mut self.s.passbolt_read_only);
            f.switch(ROOT_SEARCH.0, ROOT_SEARCH.1, &mut self.s.passbolt_root_search);
        });
    }
    fn pass(&mut self, f: &mut Form) {
        f.group("Pass", "Configure Pass (passwordstore.org) integration", |f| {
            if f.path("Store Directory", "Location of password-store (leave empty for default)", &mut self.pass_dir, true) {
                self.detect();
            }
            f.info("Initialization Status", &self.status[PASS].0);
            f.switch(READ_ONLY.0, READ_ONLY.1, &mut self.s.pass_read_only);
            f.switch(
                ROOT_SEARCH.0,
                "Look up secrets anywhere in the vault, not just the RustConn folder",
                &mut self.s.pass_root_search,
            );
        });
    }
    fn proton(&mut self, f: &mut Form) {
        f.group("Proton Pass", "Credentials are kept in a vault named RustConn, created on the first save", |f| {
            let sub = format!("{} · {}", self.status[PROTON].0, i18n("Sign in with 'pass-cli login' in a terminal"));
            if f.row_button("Account Status", &sub, "Sign In") {
                self.status[PROTON] = open_terminal("pass-cli", "login");
            }
            f.switch(READ_ONLY.0, READ_ONLY.1, &mut self.s.proton_pass_read_only);
            f.switch(
                "Search all vaults",
                "Look up secrets in every vault, not just RustConn. The first entry with a matching name is used",
                &mut self.s.proton_pass_root_search,
            );
        });
    }
    /// The passphrase as typed, when it is fit for use with the portable file.
    fn typed_passphrase(&self) -> Result<SecretString, String> {
        let (p, c) = (&self.portable_passphrase, &self.portable_confirm);
        if p.is_empty() {
            return Err(i18n("Enter the passphrase that will protect the portable file"));
        }
        if !c.is_empty() && c != p {
            return Err(i18n("The two passphrases do not match"));
        }
        if c.is_empty() && !self.portable_file().exists() {
            return Err(i18n("Repeat the passphrase to confirm it. A new file cannot be recovered if the passphrase is wrong."));
        }
        Ok(SecretString::from(p.clone()))
    }
    fn portable(&mut self, f: &mut Form) {
        f.group("Portable Encrypted File", "Credentials in a file encrypted with a passphrase you choose. Put it in a folder your cloud client syncs and the same file opens on your other computers. There is no way to recover the passphrase, so it is asked for twice.", |f| {
            f.entry_hint(
                "File path",
                "Name a file inside a folder your cloud client syncs. Leave empty for the default location.",
                &mut self.portable_path,
                &secret::resolve_portable_store_path(None).display().to_string(),
            );
            let there = to_path(&self.portable_path).is_some_and(|p| p.is_file());
            if f.row_button("Select Portable Credential File", "", "Browse") {
                if there {
                    f.choose_files("portable", false, false);
                } else {
                    f.save_file("portable", secret::PORTABLE_STORE_FILE_NAME);
                }
            }
            if let Some(p) = f.chosen("portable").and_then(|v| v.into_iter().next()) {
                self.portable_path = p.display().to_string();
                f.changed = true;
            }
            self.count(false);
            f.info("File", &self.file_status[1].0);
            f.password("Passphrase", &mut self.portable_passphrase);
            f.password("Confirm passphrase", &mut self.portable_confirm);
            let new = !self.portable_file().exists();
            let (p, c) = (&self.portable_passphrase, &self.portable_confirm);
            let weak = Some(secret::assess_passphrase(p)).filter(|s| new && s.deserves_a_warning());
            if !c.is_empty() && c != p {
                f.status(&i18n("The two passphrases do not match"), true);
            } else if new && !p.is_empty() && c.is_empty() {
                let mut t = i18n("Repeat the passphrase to confirm it. A new file cannot be recovered if the passphrase is wrong.");
                if let Some(w) = weak {
                    t = format!("{t}\n{}", passphrase_weakness_message(w));
                }
                f.status(&t, true);
            } else if let Some(w) = weak {
                f.status(&passphrase_weakness_message(w), false);
            }
            f.status(&self.portable_status.0, self.portable_status.1 == "error");
            self.storage(f, "Save passphrase", PORTABLE);
            let idle = !self.busy("portable");
            if f.enabled(idle, |f| {
                f.row_button("Set up the file", "Create the file now, or check that your passphrase opens one that is already there", "Create File")
            }) {
                self.create_portable();
            }
            if f.row_button("Passphrase", "Choose a new passphrase and encrypt every password in the file again under it", "Change Passphrase…") {
                let path = self.portable_file();
                if path.exists() {
                    let remembered = self.s.portable_save_to_keyring || self.s.portable_passphrase_encrypted.is_some();
                    crate::ui::open(ChangePassphrase::new(path, remembered, self.changed_passphrase.clone()));
                } else {
                    self.portable_status = error(i18n_f(
                        "There is no portable file at {}. Create it first, or correct the path.",
                        &[&path.display().to_string()],
                    ));
                }
            }
            if f.enabled(idle, |f| {
                f.row_button("Existing passwords", "Re-encrypt credentials from the machine-bound file with your passphrase", "Copy Credentials")
            }) {
                self.migrate();
            }
        });
    }
    fn create_portable(&mut self) {
        let pass = match self.typed_passphrase() {
            Ok(p) => p,
            Err(e) => return self.portable_status = error(e),
        };
        self.portable_status = dim("Setting up the file…");
        let path = self.portable_file();
        self.run("portable", move || {
            let r = secret::prepare_portable_store(&path, &pass);
            Box::new(move |p| {
                p.portable_status = match r {
                    Ok(PortableStoreSetup::Created) => {
                        (i18n_f("Created {}", &[&path.display().to_string()]), "success")
                    }
                    Ok(PortableStoreSetup::AlreadyUsable) => {
                        (i18n("That file is already there and your passphrase opens it"), "success")
                    }
                    Err(SecretError::IncorrectPassphrase) => error(i18n("That passphrase does not open the existing portable file. Enter the passphrase the file was created with.")),
                    Err(e) => error(i18n_f("Cannot set up the file: {}", &[&e.to_string()])),
                };
                p.count(true);
            })
        });
    }
    fn migrate(&mut self) {
        let pass = match self.typed_passphrase() {
            Ok(p) => p,
            Err(e) => return self.portable_status = error(e),
        };
        let from = secret::default_encrypted_store_path();
        let count = secret::migration::encrypted_entry_count(&from).unwrap_or_default();
        if count == 0 {
            return ok(&i18n("No stored passwords to copy"));
        }
        self.portable_status = dim("Checking the passphrase…");
        let to = self.portable_file();
        self.run("portable", move || {
            let r = secret::verify_portable_passphrase(&to, &pass);
            Box::new(move |p| {
                match r {
                    Err(SecretError::IncorrectPassphrase) => {
                        p.portable_status = error(i18n("That passphrase does not open the existing portable file. Enter the passphrase the file was created with."));
                    }
                    Err(e) => {
                        p.portable_status = error(i18n_f("Cannot open the portable file: {}", &[&e.to_string()]));
                    }
                    Ok(()) => {
                        p.portable_status = dim("");
                        p.file_status_for = PathBuf::new();
                        confirm_migration(from, to, pass, count);
                    }
                }
            })
        });
    }
    fn keepass(&mut self, f: &mut Form) {
        f.group("KeePass Database", "Configure KDBX file integration (works with KeePassXC, GNOME Secrets, etc.)", |f| {
            if !self.wizard {
                f.switch("KDBX Integration", "Enable direct database access", &mut self.s.kdbx_enabled);
            }
            f.path("Database File", "", &mut self.kdbx_path, false);
            f.switch(READ_ONLY.0, READ_ONLY.1, &mut self.s.kdbx_read_only);
            f.switch(ROOT_SEARCH.0, ROOT_SEARCH.1, &mut self.s.kdbx_root_search);
        });
        if !self.s.kdbx_enabled {
            return;
        }
        f.group("Authentication", "Database unlock methods", |f| {
            f.switch("Use password", "", &mut self.s.kdbx_use_password);
            if self.s.kdbx_use_password {
                f.password("Database password", &mut self.kdbx_password);
                self.storage(f, "Save password", KDBX);
            }
            f.switch("Use key file", "", &mut self.s.kdbx_use_key_file);
            if self.s.kdbx_use_key_file {
                f.path("Key file", "", &mut self.key_file, false);
            }
            f.entry_hint("YubiKey slot (Challenge-Response)", "YubiKey Challenge-Response slot for unlocking, as slot or slot:serial (e.g. 2 or 2:12345678). Touch the key when it blinks.", &mut self.yubikey, "");
        });
        let mut check = false;
        f.group("KDBX Status", "", |f| {
            let idle = !self.busy("check");
            check = f.enabled(idle, |f| f.row_button("Connection Status", &self.status[KDBX].0, "Check"));
        });
        if check {
            let Some(path) = to_path(&self.kdbx_path) else {
                self.status[KDBX] = (i18n("No database selected"), "warning");
                return;
            };
            let password = secret(&self.kdbx_password).filter(|_| self.s.kdbx_use_password);
            let key = to_path(&self.key_file).filter(|_| self.s.kdbx_use_key_file);
            let slot = some_text(&self.yubikey);
            self.status[KDBX] =
                dim(if slot.is_some() { "Checking… touch your YubiKey when it blinks" } else { "Checking…" });
            self.run("check", move || {
                let r = secret::KeePassStatus::verify_kdbx_credentials(&path, password.as_ref(), key.as_deref(), slot.as_deref());
                Box::new(move |p| {
                    p.status[KDBX] = match r {
                        Ok(()) => (i18n("Connected"), "success"),
                        Err(e) => error(e.to_string()),
                    };
                })
            });
        }
    }
}

fn confirm_migration(from: PathBuf, to: PathBuf, pass: SecretString, count: usize) {
    crate::ui::alert(
        &i18n("Copy credentials to the portable file?"),
        &i18n_f("{} stored passwords are currently protected by a key that only works on this computer. Copying them into the portable file re-encrypts them with your passphrase, so they can be opened on your other devices.\n\nThe originals are kept, so nothing is lost if you change your mind.", &[&count.to_string()]),
        vec![("cancel", i18n("Cancel"), Look::Default), ("copy", i18n("Copy Credentials"), Look::Suggested)],
        move |r| {
            if r != "copy" {
                return;
            }
            crate::utils::spawn_blocking_with_callback(
                move || secret::migration::migrate_encrypted_to_portable(&from, &to, &pass, false),
                |r| match r {
                    Ok(r) if r.is_complete() => {
                        ok(&i18n_f("Copied {} credentials to the portable file", &[&r.migrated.to_string()]));
                    }
                    Ok(r) => {
                        let mut body = i18n_f(
                            "Copied {} credentials. {} could not be read and were left in the machine-bound file:",
                            &[&r.migrated.to_string(), &r.failures.len().to_string()],
                        );
                        for x in r.failures.iter().take(10) {
                            body.push_str(&format!("\n• {}", x.0));
                        }
                        if r.failures.len() > 10 {
                            body.push('\n');
                            body.push_str(&i18n_f(
                                "…and {} more. The full list is in the application log.",
                                &[&(r.failures.len() - 10).to_string()],
                            ));
                        }
                        body.push_str("\n\n");
                        body.push_str(&i18n("These connections still work on this computer. To use them on another device, open each one and save its password again."));
                        fail(&i18n("Some Credentials Were Not Copied"), &body);
                    }
                    Err(e) => fail(
                        &i18n("Could Not Copy Credentials"),
                        &i18n_f("The transfer did not start: {}", &[&e.to_string()]),
                    ),
                },
            );
        },
    );
}


/// Where new Bitwarden entries go: the personal vault or a collection.
#[derive(Clone, Default)]
pub struct SaveIn(Option<(String, String, String)>);
impl SaveIn {
    fn of(s: &SecretSettings) -> Self {
        SaveIn(match (&s.bitwarden_organization_id, &s.bitwarden_collection_id) {
            (Some(o), Some(c)) => Some((
                o.clone(),
                c.clone(),
                s.bitwarden_save_location.clone().unwrap_or_else(|| i18n("Organization collection")),
            )),
            _ => None,
        })
    }
    fn from_location(l: &SaveLocation) -> Self {
        SaveIn(match (&l.organization, &l.collection, l.label()) {
            (Some((o, _)), Some((c, _)), Some(label)) => Some((o.clone(), c.clone(), label)),
            _ => None,
        })
    }
    fn label(&self) -> String {
        self.0.as_ref().map_or_else(|| i18n("Personal vault"), |l| l.2.clone())
    }
    fn apply(&self, s: &mut SecretSettings) {
        let (o, c, l) = self.0.clone().map_or((None, None, None), |(o, c, l)| (Some(o), Some(c), Some(l)));
        s.bitwarden_organization_id = o;
        s.bitwarden_collection_id = c;
        s.bitwarden_save_location = l;
    }
}
struct SaveInDialog {
    s: SecretSettings,
    all: Job<Result<Vec<SaveLocation>, String>>,
    list: Option<Result<Vec<SaveIn>, String>>,
    unlock: super::super::vault_entry::Unlock,
    done: Slot<SaveIn>,
}
impl SaveInDialog {
    fn new(s: SecretSettings, done: Slot<SaveIn>) -> Self {
        let text = i18n("Enter the master password to list its collections.");
        let unlock = super::super::vault_entry::Unlock::new(s.bitwarden_data_dir.clone(), text);
        let mut d = SaveInDialog { s, all: Job::default(), list: None, unlock, done };
        d.load();
        d
    }
    fn load(&mut self) {
        self.list = None;
        let s = self.s.clone();
        self.all.start(move || crate::vault_ops::list_save_locations(&s));
    }
}
impl Dialog for SaveInDialog {
    fn size(&self) -> (f32, f32) {
        (460., 480.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Save In"));
        if let Some(r) = self.all.done() {
            self.list = Some(r.map(|v| {
                let mut all = vec![SaveIn::default()];
                all.extend(v.iter().map(SaveIn::from_location));
                all
            }));
        }
        match &self.list {
            None => f.empty("key-round", "Reading the vault…", ""),
            Some(Err(_)) => {
                if self.unlock.draw(f) {
                    self.load();
                }
            }
            Some(Ok(all)) => {
                let mut hit = None;
                f.group("", "", |f| {
                    for (i, l) in all.iter().enumerate() {
                        let sub = if l.0.is_none() { i18n("Only you see the entries") } else { String::new() };
                        if f.item(i, "folder", &l.label(), &sub, &[], &[], true).clicked {
                            hit = Some(l.clone());
                        }
                    }
                });
                if let Some(l) = hit {
                    self.done.put(l);
                    f.close = true;
                }
            }
        }
    }
}

struct ChangePassphrase {
    path: PathBuf,
    remembered: bool,
    current: String,
    new: String,
    confirm: String,
    message: Status,
    job: Job<Result<usize, SecretError>>,
    done: Slot<(SecretString, usize)>,
}
impl ChangePassphrase {
    fn new(path: PathBuf, remembered: bool, done: Slot<(SecretString, usize)>) -> Self {
        ChangePassphrase {
            path,
            remembered,
            current: String::new(),
            new: String::new(),
            confirm: String::new(),
            message: dim(""),
            job: Job::default(),
            done,
        }
    }
}
impl Dialog for ChangePassphrase {
    fn size(&self) -> (f32, f32) {
        (480., 420.)
    }
    fn can_close(&mut self) -> bool {
        !self.job.busy
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Change Passphrase"));
        f.cancel_button();
        if let Some(r) = self.job.done() {
            match r {
                Ok(n) => {
                    let new = SecretString::from(self.new.clone());
                    if let Some(w) = win() {
                        crate::state::with_state_mut(&w.state, |s| s.unlock_portable_store(new.clone()));
                    }
                    self.done.put((new, n));
                    let mut body = i18n_f("Passwords encrypted again under the new passphrase: {}", &[&n.to_string()]);
                    if self.remembered {
                        body.push_str("\n\n");
                        body.push_str(&i18n("Save your settings so the copy of the passphrase kept on this computer is updated too. Until then this computer still remembers the old one."));
                    }
                    crate::alert::show_alert(&crate::gtk4::Widget, &i18n("Passphrase Changed"), &body);
                    f.close = true;
                    return;
                }
                Err(SecretError::IncorrectPassphrase) => {
                    self.message = error(i18n("That passphrase does not open the portable file. Enter the passphrase the file was created with."));
                }
                Err(e) => self.message = error(i18n_f("Could not change the passphrase: {}", &[&e.to_string()])),
            }
        }
        let busy = self.job.busy;
        f.enabled(!busy, |f| {
            f.group("Change Passphrase", "Every password in the file is encrypted again under the new passphrase. There is still no way to recover it, so it is asked for twice.", |f| {
                let a = f.password("Current passphrase", &mut self.current);
                let b = f.password("New passphrase", &mut self.new);
                let c = f.password("Confirm new passphrase", &mut self.confirm);
                if a || b || c {
                    self.message = dim("");
                }
            });
        });
        let strength = secret::assess_passphrase(&self.new);
        if !self.message.0.is_empty() {
            f.status(&self.message.0, self.message.1 == "error");
        } else if !self.confirm.is_empty() && self.new != self.confirm {
            f.status(&i18n("The two new passphrases do not match"), true);
        } else if strength.deserves_a_warning() {
            f.status(&passphrase_weakness_message(strength), false);
        }
        if f.header_end("Change", !busy) {
            if self.current.is_empty() {
                self.message = error(i18n("Enter the passphrase the file is protected with now"));
            } else if self.new.is_empty() {
                self.message = error(i18n("Enter a new passphrase"));
            } else if self.new != self.confirm {
                self.message = error(i18n("The two new passphrases do not match"));
            } else {
                self.message = dim("Changing the passphrase…");
                let (path, a, b) = (self.path.clone(), SecretString::from(self.current.clone()), SecretString::from(self.new.clone()));
                self.job.start(move || secret::change_portable_passphrase(&path, &a, &b));
            }
        }
    }
}
