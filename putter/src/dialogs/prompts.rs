//! Small dialogs that ask one thing: passwords, passphrases, missing values
//! and missing programs.
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use rustconn_core::protocol::{
    HostInfo, InstallPlan, MissingClient, SandboxKind, install_plan, missing_client,
};
use rustconn_core::ssh_agent::{
    AfterWrongPassphrase, AgentError, SshAgentManager, after_wrong_passphrase,
};
use rustconn_core::variables::{AskSpec, Variable};
use secrecy::SecretString;

use crate::adw::{AlertDialog, EntryRow, PreferencesGroup, ResponseAppearance};
use crate::gtk4::{Widget, prelude::*};
use crate::i18n::{i18n, i18n_f};
use crate::utils::spawn_blocking_with_callback;

/// A dialog with fields, Cancel, and one suggested answer.
fn form(heading: &str, body: &str, rows: &[&EntryRow], ok: (&str, String)) -> AlertDialog {
    let d = AlertDialog::new(Some(heading), Some(body));
    let g = PreferencesGroup::new();
    for r in rows {
        g.add(r);
    }
    d.set_extra_child(Some(&g));
    d.add_response("cancel", &i18n("Cancel"));
    d.add_response(ok.0, &ok.1);
    d.set_response_appearance(ok.0, ResponseAppearance::Suggested);
    d.set_default_response(Some(ok.0));
    d.set_close_response("cancel");
    d
}

/// Response from the variable setup dialog.
#[derive(Debug, Clone)]
pub enum VariableSetupResponse {
    /// User cancelled the dialog.
    Cancel,
    /// User entered a value and chose a backend.
    Save {
        /// The secret value entered by the user.
        value: secrecy::SecretString,
        /// Index of the selected backend in the combo row.
        backend_index: u32,
    },
}

pub fn show_variable_setup_dialog<F>(
    parent: &impl IsA<Widget>,
    connection_name: &str,
    variable_name: &str,
    description: Option<&str>,
    backend_names: &[&str],
    callback: F,
) where
    F: Fn(VariableSetupResponse) + 'static,
{
    let body = match description {
        Some(d) => i18n_f(
            "Connection ‘{}’ requires variable ‘{}’\n({})",
            &[connection_name, variable_name, d],
        ),
        None => i18n_f("Connection ‘{}’ requires variable ‘{}’", &[connection_name, variable_name]),
    };
    let value = EntryRow::entry(i18n("Value"), true);
    let store =
        EntryRow::choice(i18n("Store in"), backend_names.iter().map(ToString::to_string).collect());
    let d = form(
        &i18n("Variable Not Configured"),
        &body,
        &[&value, &store],
        ("save", i18n("Save & Connect")),
    );
    d.connect_response(None, move |_, r| {
        callback(if r == "save" {
            VariableSetupResponse::Save {
                value: SecretString::from(value.text()),
                backend_index: store.picked.get() as u32,
            }
        } else {
            VariableSetupResponse::Cancel
        });
    });
    d.present(Some(&parent.handle()));
}

/// Response from the backend missing dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendMissingResponse {
    /// User chose to enter the password manually (one-time).
    EnterManually,
    /// User chose to open settings to configure the backend.
    OpenSettings,
}

type BackendWaiter = Box<dyn Fn(BackendMissingResponse)>;
thread_local! {
    /// Backends whose dialog is on screen, with everyone waiting on its answer.
    static OPEN_DIALOGS: std::cell::RefCell<Vec<(rustconn_core::config::SecretBackendType, Vec<BackendWaiter>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Shows the "backend could not be read" dialog, naming the backend.
///
/// At most one dialog per backend is open at a time. A call made while it is
/// open does not present another; its `callback` receives the same answer.
///
/// Presents an `AdwAlertDialog` offering to enter the password once or to open
/// Settings.
///
/// `backend` is the one the connection's password source points at. It was
/// already carried all the way here — `CredentialResolutionResult::BackendNotConfigured`
/// has a `required_backend` field, set from the settings when the lookup failed —
/// and then dropped on the floor, so the dialog said "no backend is set up yet"
/// to people who had set one up and whose vault was merely locked. Naming it, and
/// saying it could not be *read* rather than that it does not exist, is the
/// difference between a dead end and knowing where to look.
///
/// # Arguments
/// * `parent` — parent widget for the dialog
/// * `backend` — the backend the connection expects its password to be in
/// * `callback` — called with the user's response
pub fn show_backend_missing_dialog<F>(
    parent: &impl IsA<crate::gtk4::Widget>,
    backend: rustconn_core::config::SecretBackendType,
    callback: F,
) where
    F: Fn(BackendMissingResponse) + 'static,
{
    // A bulk connect (a whole group) fails every connection on the same backend
    // at once. One dialog per backend answers them all: later callers join the
    // open dialog's waiters instead of stacking their own.
    let first = OPEN_DIALOGS.with(|open| {
        let mut open = open.borrow_mut();
        if let Some((_, waiters)) = open.iter_mut().find(|(b, _)| *b == backend) {
            waiters.push(Box::new(callback));
            false
        } else {
            open.push((backend, vec![Box::new(callback)]));
            true
        }
    });
    if !first {
        return;
    }

    let backend_name = crate::vault_ops::backend_display_name(backend);
    let heading = crate::i18n::i18n_f("Could not read the password from {}", &[&backend_name]);
    let body = crate::i18n::i18n_f(
        "This connection keeps its password in {}, which is not available right now — it may be locked, not logged in, or not set up on this computer. Open Settings, then Secrets, to check its status.",
        &[&backend_name],
    );

    let dialog = crate::adw::AlertDialog::new(Some(&heading), Some(&body));

    dialog.add_response("manual", &i18n("Enter Password Manually"));
    dialog.add_response("settings", &i18n("Open Settings"));
    dialog.set_default_response(Some("manual"));
    dialog.set_close_response("manual");
    dialog.set_response_appearance("settings", crate::adw::ResponseAppearance::Suggested);

    dialog.connect_response(None, move |_, response| {
        let answer = if response == "settings" {
            BackendMissingResponse::OpenSettings
        } else {
            BackendMissingResponse::EnterManually
        };
        // Take the waiters out before calling any: a callback may start another
        // connection that reaches this function again.
        let waiters = OPEN_DIALOGS.with(|open| {
            let mut open = open.borrow_mut();
            open.iter()
                .position(|(b, _)| *b == backend)
                .map(|i| open.remove(i).1)
                .unwrap_or_default()
        });
        for waiter in waiters {
            waiter(answer);
        }
    });

    dialog.present(Some(&parent.handle()));
}

#[derive(Debug)]
pub enum KdbxUnlockResponse {
    Cancel,
    Unlocked { password: SecretString },
}

pub fn show_kdbx_unlock_dialog<F>(
    parent: &impl IsA<Widget>,
    kdbx_path: &Path,
    key_file: Option<&Path>,
    yubikey_slot: Option<&str>,
    connecting: bool,
    callback: F,
) where
    F: Fn(KdbxUnlockResponse) + 'static,
{
    let name = kdbx_path.file_name().and_then(|n| n.to_str()).unwrap_or("database.kdbx");
    let mut body = i18n_f(
        "Enter the master password to unlock '{}'.\nThe password will be kept in memory for this session only.",
        &[name],
    );
    if yubikey_slot.is_some() {
        body.push_str("\n\n");
        body.push_str(&i18n("Touch your YubiKey when it blinks to complete the unlock."));
    }
    let row = EntryRow::entry(i18n("Database password"), true);
    let ok = if connecting { i18n("Unlock & Connect") } else { i18n("Unlock") };
    let d = form(&i18n("KeePass database is locked"), &body, &[&row], ("unlock", ok));
    let (path, key, slot) =
        (kdbx_path.to_path_buf(), key_file.map(Path::to_path_buf), yubikey_slot.map(str::to_string));
    let found: Rc<RefCell<Option<SecretString>>> = Rc::default();
    let found2 = found.clone();
    d.check_first("unlock", move |d| {
        d.wait(i18n("Verifying…"));
        let password = SecretString::from(d.first_text());
        let (p, path, key, slot) = (password.clone(), path.clone(), key.clone(), slot.clone());
        let (d, found) = (d.clone(), found2.clone());
        spawn_blocking_with_callback(
            move || {
                rustconn_core::secret::KeePassStatus::verify_kdbx_credentials(
                    &path,
                    Some(&p),
                    key.as_deref(),
                    slot.as_deref(),
                )
                .map_err(|e| e.to_string())
            },
            move |r| match r {
                Ok(()) => {
                    *found.borrow_mut() = Some(password);
                    d.respond("unlock");
                }
                Err(e) => d.reject(e),
            },
        );
    });
    d.connect_response(None, move |_, _| {
        row.set_text("");
        callback(match found.borrow_mut().take() {
            Some(password) => KdbxUnlockResponse::Unlocked { password },
            None => KdbxUnlockResponse::Cancel,
        });
    });
    d.present(Some(&parent.handle()));
}

#[derive(Debug)]
pub enum PortableUnlockResponse {
    Cancel,
    Unlocked { passphrase: SecretString },
}

pub fn show_portable_unlock_dialog<F>(
    parent: &impl IsA<Widget>,
    file_path: &Path,
    connecting: bool,
    callback: F,
) where
    F: Fn(PortableUnlockResponse) + 'static,
{
    let name = file_path.file_name().and_then(|n| n.to_str()).unwrap_or("credentials-portable.enc");
    let body = i18n_f(
        "Enter the passphrase to unlock '{}'.\nThe passphrase will be kept in memory for this session only.",
        &[name],
    );
    let row = EntryRow::entry(i18n("Passphrase"), true);
    let ok = if connecting { i18n("Unlock & Connect") } else { i18n("Unlock") };
    let d = form(&i18n("Portable credential file is locked"), &body, &[&row], ("unlock", ok));
    let path = file_path.to_path_buf();
    let found: Rc<RefCell<Option<SecretString>>> = Rc::default();
    let found2 = found.clone();
    d.check_first("unlock", move |d| {
        d.wait(i18n("Verifying…"));
        let passphrase = SecretString::from(d.first_text());
        let (p, path) = (passphrase.clone(), path.clone());
        let (d, found) = (d.clone(), found2.clone());
        spawn_blocking_with_callback(
            move || verify_passphrase(&path, &p),
            move |r| match r {
                Ok(()) => {
                    *found.borrow_mut() = Some(passphrase);
                    d.respond("unlock");
                }
                Err(e) => d.reject(e),
            },
        );
    });
    d.connect_response(None, move |_, _| {
        row.set_text("");
        callback(match found.borrow_mut().take() {
            Some(passphrase) => PortableUnlockResponse::Unlocked { passphrase },
            None => PortableUnlockResponse::Cancel,
        });
    });
    d.present(Some(&parent.handle()));
}

/// Verifies a passphrase against the portable credential file.
///
/// Delegates to `rustconn-core`, which unwraps the store's data key — one Argon2
/// derivation, and a definitive answer. Translating the outcome here rather than
/// showing the core error keeps the message in the user's language and keeps the
/// three cases distinct: wrong passphrase, unreadable file, and a file that does
/// not exist yet (accepted, since the first write creates it).
fn verify_passphrase(
    path: &std::path::Path,
    passphrase: &secrecy::SecretString,
) -> Result<(), String> {
    use rustconn_core::error::SecretError;

    rustconn_core::secret::verify_portable_passphrase(path, passphrase).map_err(|e| match e {
        SecretError::IncorrectPassphrase => i18n("Incorrect passphrase"),
        other => i18n_f("Cannot open the file: {}", &[&other.to_string()]),
    })
}

/// Why the dialog was opened.
#[derive(Debug, Clone)]
pub enum BitwardenUnlockContext {
    /// A connection is waiting for the vault; carries its name.
    Connection(String),
    /// The user asked to unlock from the indicator.
    Indicator,
}

/// How the dialog ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitwardenUnlockResponse {
    /// The user gave up. For a connection this means the connection is not
    /// started.
    Cancel,
    /// The user chose to type the connection's own password instead.
    EnterPasswordInstead,
    /// The vault is unlocked and its session key is stored.
    Unlocked,
}

type VaultWaiter = Box<dyn Fn(BitwardenUnlockResponse)>;
thread_local! {
    /// Accounts with a dialog on screen, and the connections that asked for the
    /// same account meanwhile. Two connections started together share one
    /// dialog and get its answer, instead of stacking two prompts.
    static OPEN: RefCell<Vec<(Option<PathBuf>, Vec<VaultWaiter>)>> = const { RefCell::new(Vec::new()) };
}

/// Hands the answer to every connection that queued behind the dialog.
fn finish(dir: Option<&std::path::Path>, response: BitwardenUnlockResponse) {
    let waiters = OPEN.with(|open| {
        let mut open = open.borrow_mut();
        open.iter()
            .position(|(d, _)| d.as_deref() == dir)
            .map(|i| open.remove(i).1)
            .unwrap_or_default()
    });
    for waiter in waiters {
        waiter(response);
    }
}

/// Maps the text of an unlock failure to what the user is told.
///
/// The master password never appears in `reason`; `bw` reports the failure
/// class only.
pub(crate) fn failure_text(reason: &str) -> String {
    if reason.contains("Invalid master password") {
        i18n("Invalid master password")
    } else if reason.contains("not logged in") {
        i18n("This account is not signed in. Sign it in from Settings, Secrets first.")
    } else {
        i18n("Could not unlock the vault. Check your connection and try again.")
    }
}

/// Stores `session` for the Bitwarden account in `dir` and refreshes what
/// waits on an unlock: the lock indicator, the banner and the cached misses
/// of secret global variables. Every place that unlocks the account calls it.
pub(crate) fn store_unlocked_session(dir: Option<&std::path::Path>, session: SecretString) {
    rustconn_core::secret::set_session_key_in(dir, session);
    crate::dialogs::settings::secrets_tab::detection::note_bitwarden_unlocked();
    crate::secret_lock::forget_dismissal(dir);
    crate::vault_ops::forget_global_secret_misses();
    crate::app::recheck_secret_backend_on_active_window();
}

/// Asks for a Bitwarden master password. A second ask for the same vault joins
/// the dialog that is open.
pub fn show_bitwarden_unlock_dialog<F>(
    parent: &impl IsA<Widget>,
    label: &str,
    dir: Option<PathBuf>,
    context: &BitwardenUnlockContext,
    callback: F,
) where
    F: Fn(BitwardenUnlockResponse) + 'static,
{
    let first = OPEN.with(|open| {
        let mut open = open.borrow_mut();
        let cb: VaultWaiter = Box::new(callback);
        if let Some((_, waiters)) = open.iter_mut().find(|(d, _)| *d == dir) {
            waiters.push(cb);
            return false;
        }
        open.push((dir.clone(), vec![cb]));
        true
    });
    if !first {
        return;
    }
    let heading = i18n_f("Unlock {}", &[label]);
    let body = match context {
        BitwardenUnlockContext::Connection(name) => i18n_f(
            "Enter your master password to use the saved password for “{}”. The password is not stored. The vault stays unlocked until you close Putter.",
            &[name],
        ),
        BitwardenUnlockContext::Indicator => i18n(
            "Enter your master password. The password is not stored. The vault stays unlocked until you close Putter.",
        ),
    };
    let for_connection = matches!(context, BitwardenUnlockContext::Connection(_));
    let row = EntryRow::entry(i18n("Master password"), true);
    let ok = if for_connection { i18n("Unlock & Connect") } else { i18n("Unlock") };
    let d = form(&heading, &body, &[&row], ("unlock", ok));
    if for_connection {
        d.0.responses.borrow_mut().insert(1, ("manual".into(), i18n("Enter Password Instead"), None));
    }
    let worker_dir = dir.clone();
    d.check_first("unlock", move |d| {
        let password = SecretString::from(d.first_text());
        d.wait(i18n("Unlocking…"));
        row.set_text("");
        let (d, dir, store) = (d.clone(), worker_dir.clone(), worker_dir.clone());
        spawn_blocking_with_callback(
            move || {
                rustconn_core::secret::unlock_vault_blocking_in(dir.as_deref(), &password)
                    .map_err(|e| e.to_string())
            },
            move |r| match r {
                Ok(session) => {
                    store_unlocked_session(store.as_deref(), session);
                    d.respond("unlock");
                }
                Err(reason) => d.reject(failure_text(&reason)),
            },
        );
    });
    d.connect_response(None, move |_, r| {
        let answer = match r {
            "unlock" => BitwardenUnlockResponse::Unlocked,
            "manual" => BitwardenUnlockResponse::EnterPasswordInstead,
            _ => BitwardenUnlockResponse::Cancel,
        };
        finish(dir.as_deref(), answer);
    });
    d.present(Some(&parent.handle()));
}

/// Asks for the values that `${ask:…}` placeholders of a connection need.
pub fn show_ask_dialog<F>(
    parent: &impl IsA<Widget>,
    connection_name: &str,
    requests: &[(String, AskSpec)],
    callback: F,
) where
    F: Fn(Option<Vec<Variable>>) + 'static,
{
    let body = i18n_f("‘{}’ needs the following before it can connect.", &[connection_name]);
    ask(parent.handle(), &i18n("Enter Connection Details"), &body, i18n("Connect"), requests, callback);
}

pub fn show_macro_ask_dialog<F>(
    parent: &impl IsA<Widget>,
    macro_name: &str,
    requests: &[(String, AskSpec)],
    callback: F,
) where
    F: Fn(Option<Vec<Variable>>) + 'static,
{
    let body =
        i18n_f("The command macro ‘{}’ needs the following before it can be sent.", &[macro_name]);
    ask(parent.handle(), &i18n("Enter Macro Details"), &body, i18n("Send"), requests, callback);
}

fn ask(
    parent: Widget,
    heading: &str,
    body: &str,
    ok: String,
    requests: &[(String, AskSpec)],
    callback: impl Fn(Option<Vec<Variable>>) + 'static,
) {
    let fields: Vec<(String, EntryRow)> = requests
        .iter()
        .map(|(name, spec)| {
            let row = if spec.is_choice() {
                EntryRow::choice(&spec.prompt, spec.options.clone())
            } else {
                EntryRow::entry(&spec.prompt, spec.secret)
            };
            (name.clone(), row)
        })
        .collect();
    let rows: Vec<&EntryRow> = fields.iter().map(|f| &f.1).collect();
    let d = form(heading, body, &rows, ("connect", ok));
    d.connect_response(None, move |_, r| {
        let answers = || {
            fields
                .iter()
                .map(|(name, row)| {
                    if row.secret {
                        Variable::new_secret(name, row.answer())
                    } else {
                        Variable::new(name, row.answer())
                    }
                })
                .collect()
        };
        callback((r == "connect").then(answers));
    });
    d.present(Some(&parent));
}

/// How the prompt for an SSH key passphrase ended.
/// How the unlock dialog ended. The connect goes on in every case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyUnlockOutcome {
    /// The key is in the agent now.
    Unlocked,
    /// The user closed the dialog; ssh asks for the passphrase as before.
    Cancelled,
    /// Too many wrong passphrases; the key was not added.
    GaveUp,
    /// The agent refused the key (an agent such as 1Password's).
    Refused,
    /// The add failed for another reason (untranslated detail).
    Failed(String),
}

pub fn show_key_unlock_dialog(
    parent: &impl IsA<Widget>,
    key_path: &Path,
    socket_path: &str,
    on_done: impl FnOnce(KeyUnlockOutcome) + 'static,
) {
    let body = i18n_f(
        "Enter the passphrase for “{}”. The key is added to the SSH agent for up to 12 hours and removed when you quit RustConn. The passphrase is not saved.",
        &[&key_path.display().to_string()],
    );
    let row = EntryRow::entry(i18n("Passphrase"), true);
    let d = form(&i18n("Unlock SSH Key"), &body, &[&row], ("unlock", i18n("Unlock")));
    let outcome = Rc::new(RefCell::new(KeyUnlockOutcome::Cancelled));
    let (key, socket) = (key_path.to_path_buf(), socket_path.to_owned());
    let attempts = Rc::new(Cell::new(0_u8));
    let result = outcome.clone();
    d.check_first("unlock", move |d| {
        let passphrase = SecretString::from(d.first_text());
        d.wait(i18n("Unlocking…"));
        row.set_text("");
        let (key, socket) = (key.clone(), socket.clone());
        let (d, attempts, result) = (d.clone(), attempts.clone(), result.clone());
        spawn_blocking_with_callback(
            move || SshAgentManager::new(Some(socket)).add_own_key_with_passphrase(&key, &passphrase),
            move |r| {
                if matches!(r, Err(AgentError::WrongPassphrase)) {
                    attempts.set(attempts.get().saturating_add(1));
                }
                match next_step(r, attempts.get()) {
                    Some(o) => {
                        *result.borrow_mut() = o;
                        d.respond("unlock");
                    }
                    None => d.reject(i18n("Incorrect passphrase")),
                }
            },
        );
    });
    let on_done = RefCell::new(Some(on_done));
    d.connect_response(None, move |_, _| {
        if let Some(f) = on_done.borrow_mut().take() {
            f(outcome.borrow().clone());
        }
    });
    d.present(Some(&parent.handle()));
}

/// How the dialog ends after an add attempt: `None` asks for the passphrase
/// again, `Some` closes it. `attempts` counts wrong passphrases so far,
/// including this one.
fn next_step(result: Result<(), AgentError>, attempts: u8) -> Option<KeyUnlockOutcome> {
    match result {
        Ok(()) => Some(KeyUnlockOutcome::Unlocked),
        Err(AgentError::WrongPassphrase) => match after_wrong_passphrase(attempts) {
            AfterWrongPassphrase::Retry => None,
            AfterWrongPassphrase::GiveUp => Some(KeyUnlockOutcome::GaveUp),
        },
        Err(AgentError::AddRefused(_)) => Some(KeyUnlockOutcome::Refused),
        Err(e) => Some(KeyUnlockOutcome::Failed(e.to_string())),
    }
}

#[derive(Debug, Clone)]
pub struct PasswordDialogResult {
    pub username: String,
    pub password: SecretString,
    pub domain: String,
    pub save_credentials: bool,
}

/// Asks for a user name and password before a connection starts.
pub struct PasswordDialog {
    username: EntryRow,
    password: EntryRow,
    domain: EntryRow,
    name: RefCell<Option<String>>,
}

impl PasswordDialog {
    pub fn new(_: Option<&impl IsA<Widget>>) -> Self {
        Self {
            domain: EntryRow::entry(i18n("Domain (optional)"), false),
            username: EntryRow::entry(i18n("Username"), false),
            password: EntryRow::entry(i18n("Password"), true),
            name: RefCell::default(),
        }
    }
    pub const fn password_entry(&self) -> &EntryRow {
        &self.password
    }
    pub fn set_connection_name(&self, name: &str) {
        *self.name.borrow_mut() = Some(name.to_string());
    }
    pub fn set_username(&self, s: &str) {
        self.username.set_text(s);
    }
    pub fn set_domain(&self, s: &str) {
        self.domain.set_text(s);
    }
    pub fn set_password(&self, s: &str) {
        self.password.set_text(s);
    }
    pub fn prefill_from_connection(&self, username: Option<&str>, domain: Option<&str>) {
        if let Some(u) = username {
            self.username.set_text(u);
        }
        if let Some(d) = domain {
            self.domain.set_text(d);
        }
    }
    pub fn show(&self, callback: impl Fn(Option<PasswordDialogResult>) + 'static) {
        let title = match &*self.name.borrow() {
            Some(n) => i18n_f("Connect to {}", &[n]),
            None => i18n("Authentication Required"),
        };
        let rows = [&self.domain, &self.username, &self.password];
        let named = !self.username.text().is_empty();
        self.username.starts.set(!named);
        self.password.starts.set(named);
        let d = form(
            &title,
            &i18n("Enter credentials for this connection:"),
            &rows,
            ("connect", i18n("Connect")),
        );
        let save = d.set_check(i18n("Save Credentials"), false);
        let (u, p, dom) = (self.username.clone(), self.password.clone(), self.domain.clone());
        d.connect_response(None, move |_, r| {
            callback((r == "connect").then(|| PasswordDialogResult {
                username: u.text(),
                password: SecretString::from(p.text()),
                domain: dom.text(),
                save_credentials: save.get(),
            }));
            p.set_text("");
        });
        d.present(Some(&Widget));
    }
}

const DOCS_BASE: &str = "https://github.com/totoshko88/RustConn/blob";

thread_local! {
    /// Components with an install dialog open. A group connect can launch
    /// several connections at once; one dialog per component is enough, and
    /// the caller treats an already-open prompt as shown.
    static OPEN_PROMPTS: std::cell::RefCell<std::collections::HashSet<&'static str>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

/// Claims the one open prompt for `id`. `false` when it is already open.
fn claim_prompt(id: &'static str) -> bool {
    OPEN_PROMPTS.with(|open| open.borrow_mut().insert(id))
}

/// Lets the next launch prompt for `id` again.
fn release_prompt(id: &'static str) {
    OPEN_PROMPTS.with(|open| {
        open.borrow_mut().remove(id);
    });
}

/// The URL of a `docs/FILE.md#slug` anchor.
///
/// `release_tag` is the tag the build was made from ([`release_tag`]); `None`
/// reads `main`.
#[must_use]
pub(crate) fn docs_url(anchor: &str, release_tag: Option<&str>) -> String {
    let reference = release_tag.filter(|tag| !tag.is_empty()).unwrap_or("main");
    format!("{DOCS_BASE}/{reference}/{anchor}")
}

/// What the dialog shows, built from registry data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InstallClientText {
    /// "X is required".
    pub heading: String,
    /// The instruction above a command, or the plan's note.
    pub body: String,
    /// Commands to copy. Empty in a sandbox and for docs-only components.
    pub commands: Vec<&'static str>,
    /// The documentation link, when the component has an anchor.
    pub docs_url: Option<String>,
    /// Whether the sandbox can download the component from the app, which
    /// adds the Components button.
    pub in_app_download: bool,
    /// Whether a native managed install is available, which adds the
    /// "Install in RustConn" button.
    pub managed: bool,
}

/// Builds the dialog text from a missing client, its plan and the sandbox.
///
/// A sandbox never shows a command, even if a plan somehow carried one. A
/// component without a documentation anchor gets no documentation line.
#[must_use]
pub(crate) fn install_client_text(
    client: &MissingClient,
    plan: &InstallPlan,
    sandbox: SandboxKind,
    release_tag: Option<&str>,
) -> InstallClientText {
    let commands: Vec<&'static str> = if sandbox == SandboxKind::None {
        plan.commands
            .iter()
            .map(|command| command.command)
            .collect()
    } else {
        Vec::new()
    };
    let body = if commands.is_empty() {
        plan.note.clone().unwrap_or_default()
    } else {
        i18n("Run this command in a terminal:")
    };
    InstallClientText {
        heading: i18n_f("{} is required", &[client.name]),
        body,
        commands,
        docs_url: plan.docs.map(|anchor| docs_url(anchor, release_tag)),
        in_app_download: plan.in_app_download,
        managed: plan.managed,
    }
}

/// Release tag that the documentation links point at.
pub(crate) fn release_tag() -> Option<&'static str> {
    (!cfg!(debug_assertions)).then_some(concat!("v", env!("CARGO_PKG_VERSION")))
}

/// Says how to install a program that a session needs. False when nothing is
/// known about it.
pub fn present_missing_client(parent: &impl IsA<Widget>, id: &str) -> bool {
    let host = HostInfo::detect();
    let (Some(client), Some(plan)) = (missing_client(id), install_plan(id, &host)) else {
        return false;
    };
    if !claim_prompt(client.id) {
        return true;
    }
    let text = install_client_text(&client, &plan, host.sandbox, release_tag());
    let d = AlertDialog::new(Some(&text.heading), Some(&text.body));
    if !text.commands.is_empty() {
        d.set_preview(text.commands.join("\n"));
    }
    d.add_response("close", &i18n("Close"));
    if text.docs_url.is_some() {
        d.add_response("docs", &i18n("Open Documentation"));
    }
    if text.managed || text.in_app_download {
        let label = if text.managed { i18n("Install in RustConn") } else { i18n("Components") };
        d.add_response("components", &label.replace("RustConn", "Putter"));
    }
    if !text.commands.is_empty() {
        d.add_response("copy", &i18n("Copy"));
        d.set_response_appearance("copy", ResponseAppearance::Suggested);
        d.set_default_response(Some("copy"));
    }
    let id = client.id;
    d.connect_response(None, move |_, r| {
        release_prompt(id);
        match r {
            "docs" => {
                if let Some(u) = &text.docs_url {
                    crate::ui::open_url(u);
                }
            }
            "components" => crate::ui::run_action("win.flatpak-components"),
            "copy" => crate::ui::copy_text(text.commands.join("\n")),
            _ => {}
        }
    });
    d.present(Some(&parent.handle()));
    true
}
