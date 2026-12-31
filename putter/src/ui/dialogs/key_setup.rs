//! Sets up key authentication: makes or takes a key, installs it on the server
//! and checks that it signs in.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rustconn_core::models::{ProtocolConfig, SshAuthMethod, SshKeySource};
use rustconn_core::ssh_agent::KeyEncryption;
use rustconn_core::ssh_key_setup::{
    self as core, DEFAULT_TIMEOUT, DeployCredentials, KeyAlgorithm, KeySetupError, KeySlot,
    KeygenRequest, PublicKeyLine, RunControl, SshTarget, VerifyOutcome,
};
use secrecy::{ExposeSecret, SecretString};
use uuid::Uuid;

use super::key_setup_text::{
    FailureContext, FailureView, KeyOrigin, KeySetupStage, delete_offered, display_key_path, failure_view, stage_label,
};
use super::parts::{Job, Slot};
use super::{confirm, fail, read, reload, win, write};
use crate::i18n::{i18n, i18n_f};
use crate::toast::{self, ToastType};
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};
use crate::window::MainWindow;
use crate::window::protocols::{dash_refusal_message, resolve_connection_target, resolve_globals_with_ask};
use crate::window::protocols_ssh::build_key_setup_launch;

struct Prepared {
    path: PathBuf,
    public_key: PublicKeyLine,
    origin: KeyOrigin,
    declares_proxy: Option<bool>,
}
struct Run {
    target: SshTarget,
    credentials: DeployCredentials,
    path: PathBuf,
    public_key: PublicKeyLine,
    passphrase: Option<SecretString>,
    control: RunControl,
}
enum Status {
    None,
    Stage(KeySetupStage),
    Failed(FailureView, Option<KeyOrigin>),
    SecondFactor,
    Deleted,
}
struct KeySetup {
    id: Uuid,
    name: String,
    host: String,
    port: u16,
    username: Option<String>,
    target: String,
    current: Option<PathBuf>,
    editor: Option<Slot<PathBuf>>,
    existing: usize,
    algorithm: usize,
    slot: Option<(usize, String, bool)>,
    keys: Vec<PathBuf>,
    keys_loaded: bool,
    list_keys: Job<Vec<PathBuf>>,
    at: usize,
    inspected: Option<(PathBuf, Result<(String, KeyEncryption), String>)>,
    passphrase: String,
    password: String,
    ask_password: bool,
    stored: Option<SecretString>,
    lookup: Option<Slot<Option<SecretString>>>,
    status: Status,
    cancel: Option<Arc<AtomicBool>>,
    pending: Option<(Option<SecretString>, Option<SecretString>, RunControl)>,
    context: FailureContext,
    key: Option<(PathBuf, KeyOrigin)>,
    prepare: Job<Result<Prepared, KeySetupError>>,
    deploy: Job<(Run, Result<(), KeySetupError>)>,
    verify: Job<Result<VerifyOutcome, KeySetupError>>,
    delete: Job<Result<(), KeySetupError>>,
    delete_ok: Slot<PathBuf>,
}
impl Drop for KeySetup {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn open(id: Uuid) {
    begin(id, None);
}
/// Set up from the connection editor, which gets the key instead of the
/// stored connection.
pub fn open_for_editor(id: Uuid, key: Slot<PathBuf>) {
    begin(id, Some(key));
}
fn begin(id: Uuid, editor: Option<Slot<PathBuf>>) {
    let Some(w) = win() else { return };
    let Some((Some(c), groups)) = read(|s| (s.get_connection(id).cloned(), s.list_groups_owned())) else { return };
    if !matches!(c.protocol_config, ProtocolConfig::Ssh(_)) {
        return;
    }
    let current = rustconn_core::connection::ssh_inheritance::resolve_ssh_key_path(&c, &groups)
        .and_then(|p| rustconn_core::resolve_key_path(&p));
    let globals = resolve_globals_with_ask(&w.state, id);
    let Some((host, username)) = resolve_connection_target(&c.host, c.username.as_deref(), &globals) else {
        toast::show(&dash_refusal_message(), ToastType::Error, None);
        return;
    };
    let target = match username.as_deref() {
        Some(u) if !u.is_empty() => format!("{u}@{host}"),
        _ => host.clone(),
    };
    let mut d = KeySetup {
        id,
        name: c.name.clone(),
        host,
        port: c.port,
        username,
        target,
        current,
        editor,
        existing: 0,
        algorithm: 0,
        slot: None,
        keys: vec![],
        keys_loaded: false,
        list_keys: Job::default(),
        at: 0,
        inspected: None,
        passphrase: String::new(),
        password: String::new(),
        ask_password: false,
        stored: None,
        lookup: None,
        status: Status::None,
        cancel: None,
        pending: None,
        context: FailureContext::default(),
        key: None,
        prepare: Job::default(),
        deploy: Job::default(),
        verify: Job::default(),
        delete: Job::default(),
        delete_ok: Slot::default(),
    };
    d.look_up_password(&c.password_source);
    crate::ui::open(d);
}

fn algorithm(index: usize) -> KeyAlgorithm {
    if index == 1 { KeyAlgorithm::Rsa4096 } else { KeyAlgorithm::Ed25519 }
}
fn secret(t: &str) -> Option<SecretString> {
    (!t.is_empty()).then(|| SecretString::from(t.to_string()))
}

impl KeySetup {
    fn stop(&self) {
        if let Some(c) = &self.cancel {
            c.store(true, Ordering::SeqCst);
        }
    }
    fn running(&self) -> bool {
        matches!(self.status, Status::Stage(_))
    }
    fn look_up_password(&mut self, source: &rustconn_core::models::PasswordSource) {
        let Some(w) = win() else { return };
        let cached = read(|s| s.get_cached_credentials(self.id).map(|c| c.password))
            .flatten()
            .filter(|p| !p.expose_secret().is_empty());
        if cached.is_some() {
            self.stored = cached;
        } else if crate::state::password_source_needs_resolution(source) {
            let slot = Slot::default();
            self.lookup = Some(slot.clone());
            crate::state::resolve_credentials_gtk(&w.state, self.id, move |result| {
                use rustconn_core::sync::CredentialResolutionResult as R;
                slot.put(match result {
                    Ok(R::Resolved(c)) => c.password.filter(|p| !p.expose_secret().is_empty()),
                    Ok(_) => None,
                    Err(e) => {
                        tracing::warn!(%e, "key setup: the stored password could not be read");
                        None
                    }
                });
            });
        } else {
            self.ask_password = true;
        }
    }
    /// The file that a new key goes to, and whether one is there already.
    fn slot(&mut self) -> (String, bool) {
        if let Some((a, path, reusable)) = &self.slot
            && *a == self.algorithm
        {
            return (path.clone(), *reusable);
        }
        let found = core::default_key_setup_dir()
            .and_then(|dir| core::resolve_key_slot(&dir, &self.name, self.id, algorithm(self.algorithm)));
        let (path, reusable) = match found {
            Ok(KeySlot::Fresh(p)) => (p.display().to_string(), false),
            Ok(KeySlot::Reusable { private_key_path, .. }) => (private_key_path.display().to_string(), true),
            Err(e) => {
                tracing::warn!(%e, "no file for a new key");
                (String::new(), false)
            }
        };
        self.slot = Some((self.algorithm, path.clone(), reusable));
        (path, reusable)
    }
    fn inspect(&mut self) -> Option<Result<(String, KeyEncryption), String>> {
        let path = self.keys.get(self.at)?.clone();
        if self.inspected.as_ref().is_none_or(|(p, _)| *p != path) {
            let r = match core::existing_key(&path) {
                Ok(k) => Ok((k.public_key.fingerprint().to_owned(), k.encryption)),
                Err(e) => {
                    let ctx = FailureContext { key_origin: KeyOrigin::Existing, ..FailureContext::default() };
                    Err(failure_view(&e, &ctx).body)
                }
            };
            self.inspected = Some((path, r));
        }
        self.inspected.as_ref().map(|i| i.1.clone())
    }
    fn add_key(&mut self, path: PathBuf) {
        self.at = self.keys.iter().position(|k| *k == path).unwrap_or_else(|| {
            self.keys.push(path);
            self.keys.len() - 1
        });
        self.inspected = None;
    }

    // ---- the run ----

    fn start(&mut self) {
        let passphrase = secret(&self.passphrase);
        let existing = self.existing == 1;
        let path = self.keys.get(self.at).cloned();
        if existing && path.is_none() {
            return;
        }
        let typed = secret(&self.password).filter(|_| self.ask_password);
        let password = typed.or_else(|| self.stored.clone());
        let control = RunControl { timeout: DEFAULT_TIMEOUT, cancel: Arc::new(AtomicBool::new(false)) };
        self.cancel = Some(control.cancel.clone());
        let key_origin = if existing { KeyOrigin::Existing } else { KeyOrigin::Generated };
        self.context = FailureContext { key_origin, ..FailureContext::default() };
        self.status =
            Status::Stage(if existing { KeySetupStage::ReadingKey } else { KeySetupStage::Generating });
        let (name, id, algorithm) = (self.name.clone(), self.id, algorithm(self.algorithm));
        let (host, port, user) = (self.host.clone(), self.port, self.username.clone());
        let check_proxy = password.is_some();
        self.pending = Some((password, passphrase.clone(), control.clone()));
        self.prepare.start(move || {
            let (path, public_key, origin) = if let Some(path) = path.filter(|_| existing) {
                let k = core::existing_key(&path)?;
                (k.private_key_path, k.public_key, KeyOrigin::Existing)
            } else {
                let dir = core::default_key_setup_dir()?;
                core::ensure_key_setup_dir(&dir)?;
                let (path, public) = match core::resolve_key_slot(&dir, &name, id, algorithm)? {
                    KeySlot::Fresh(path) => {
                        let request = KeygenRequest {
                            private_key_path: path,
                            algorithm,
                            comment: core::default_key_comment(),
                            passphrase,
                        };
                        let k = core::generate_key(&request, &control)?;
                        (k.private_key_path, k.public_key)
                    }
                    KeySlot::Reusable { private_key_path, public_key } => (private_key_path, public_key),
                };
                (path, public, KeyOrigin::Generated)
            };
            let declares_proxy = check_proxy
                .then(|| rustconn_core::ssh_tunnel::ssh_config_declares_proxy(&host, port, user.as_deref()));
            Ok(Prepared { path, public_key, origin, declares_proxy })
        });
    }
    fn prepared(&mut self, p: Prepared) {
        self.key = Some((p.path.clone(), p.origin));
        let Some((password, passphrase, control)) = self.pending.take() else { return };
        let found = read(|s| (s.get_connection(self.id).cloned(), s.list_groups_owned()));
        let (Some(w), Some((Some(c), groups))) = (win(), found) else {
            let view = FailureView::message(i18n("The connection could not be read. Try again.")).retry().with_delete();
            return self.failed(view, true);
        };
        let hops = rustconn_core::ssh_tunnel::HopHostKeys::UserConfig;
        let Some(launch) = build_key_setup_launch(&c, &w.state, &groups, password, p.declares_proxy, hops) else {
            return self.failed(FailureView::message(dash_refusal_message()), true);
        };
        self.context = FailureContext {
            password_sent: launch.password_sent,
            password_gated_off: launch.password_gated_off,
            key_origin: p.origin,
        };
        self.status = Status::Stage(KeySetupStage::Installing);
        let run = Run {
            target: launch.target,
            credentials: launch.credentials,
            path: p.path,
            public_key: p.public_key,
            passphrase,
            control,
        };
        self.deploy.start(move || {
            let r = core::run_deploy(&run.target, &run.public_key, &run.credentials, &run.control);
            (run, r.map(|_| ()))
        });
    }
    fn failed(&mut self, view: FailureView, key_on_disk: bool) {
        self.cancel = None;
        self.slot = None;
        if view.asks_password() {
            self.ask_password = true;
        }
        let origin = self.key.as_ref().filter(|_| key_on_disk).map(|k| k.1);
        self.status = Status::Failed(view, origin);
    }
    fn failed_with(&mut self, e: &KeySetupError, key_on_disk: bool) {
        tracing::warn!(%e, "key setup failed");
        let view = failure_view(e, &self.context);
        self.failed(view, key_on_disk);
    }
    fn poll(&mut self) -> bool {
        if let Some(p) = self.lookup.as_ref().and_then(Slot::take) {
            self.lookup = None;
            self.ask_password = p.is_none();
            self.stored = p;
        }
        if let Some(mut keys) = self.list_keys.done() {
            keys.extend(self.current.clone().filter(|c| !keys.contains(c)));
            self.at = keys.iter().position(|k| Some(k) == self.current.as_ref()).unwrap_or(0);
            self.keys = keys;
        }
        match self.prepare.done() {
            Some(Ok(p)) => self.prepared(p),
            Some(Err(e)) => self.failed_with(&e, false),
            None => {}
        }
        match self.deploy.done() {
            Some((mut run, Ok(()))) => {
                // The check must sign in with the key alone.
                run.credentials.password = None;
                self.status = Status::Stage(KeySetupStage::Verifying);
                self.verify.start(move || {
                    core::run_verify(
                        &run.target,
                        &run.path,
                        &run.public_key,
                        run.passphrase.as_ref(),
                        &run.credentials.jump_host_passwords,
                        &run.control,
                    )
                });
            }
            Some((_, Err(e))) => self.failed_with(&e, true),
            None => {}
        }
        match self.verify.done() {
            Some(Ok(VerifyOutcome::Accepted)) => return self.adopt(),
            Some(Ok(VerifyOutcome::AcceptedSecondFactorRequired)) => {
                self.cancel = None;
                self.status = Status::SecondFactor;
            }
            Some(Err(e)) => self.failed_with(&e, true),
            None => {}
        }
        if let Some(path) = self.delete_ok.take() {
            self.delete.start(move || core::delete_generated_key(&path));
        }
        match self.delete.done() {
            Some(Ok(())) => {
                self.key = None;
                self.slot = None;
                self.status = Status::Deleted;
            }
            Some(Err(e)) => self.failed_with(&e, true),
            None => {}
        }
        false
    }
    /// Makes the connection use the key. True if the dialog is done.
    fn adopt(&mut self) -> bool {
        self.cancel = None;
        let Some((path, _)) = self.key.clone() else { return false };
        if let Some(e) = &self.editor {
            e.put(path);
            return true;
        }
        match switch_to_key(self.id, &path) {
            Ok(()) => true,
            Err(e) => {
                let text = i18n_f("The key works, but the connection could not be switched to it: {}", &[&e]);
                self.failed(FailureView::message(text), true);
                false
            }
        }
    }

    // ---- drawing ----

    fn draw_existing(&mut self, f: &mut Form) -> (bool, Option<(&'static str, &'static str)>) {
        if !self.keys_loaded {
            self.keys_loaded = true;
            self.list_keys.start(core::existing_key_candidates);
        }
        if let Some(p) = f.chosen("key-file").and_then(|p| p.into_iter().next()) {
            self.add_key(p);
        }
        let state = self.inspect();
        let home = dirs::home_dir();
        let labels: Vec<String> = self.keys.iter().map(|p| display_key_path(p, home.as_deref())).collect();
        let sub = match &state {
            None => i18n("No keys found. Choose a key file."),
            Some(Ok((fingerprint, _))) => fingerprint.clone(),
            Some(Err(e)) => e.clone(),
        };
        if labels.is_empty() {
            f.info("Key File", &sub);
        } else {
            f.combo("Key File", &sub, &mut self.at, &labels);
        }
        if f.row_button("Select SSH key file", "", "Choose…") {
            f.choose_files("key-file", false, false);
        }
        match state {
            Some(Ok((_, KeyEncryption::Encrypted))) => {
                (!self.passphrase.is_empty(), Some(("Key Passphrase", "Used once to check that the key signs in. Not saved.")))
            }
            Some(Ok((_, KeyEncryption::Unknown))) => {
                (true, Some(("Key Passphrase (Optional)", "Used once to check that the key signs in. Not saved.")))
            }
            Some(Ok((_, KeyEncryption::Unencrypted))) => (true, None),
            _ => (false, None),
        }
    }
    fn draw_status(&mut self, f: &mut Form) {
        let mut connect = false;
        let mut adopt = false;
        let delete = |key: &Option<(PathBuf, KeyOrigin)>, slot: &Slot<PathBuf>| {
            let Some((path, KeyOrigin::Generated)) = key.clone() else { return };
            let slot = slot.clone();
            confirm(
                "Delete Generated Key?",
                &i18n("The key files are removed from this computer. If the public key was already installed, it stays in the server's authorized_keys."),
                "Delete",
                move || slot.put(path),
            );
        };
        match &self.status {
            Status::None => {}
            Status::Stage(s) => {
                f.heading("Status");
                f.progress(match s {
                    KeySetupStage::ResolvingPassword => 0.1,
                    KeySetupStage::Generating | KeySetupStage::ReadingKey => 0.25,
                    KeySetupStage::Installing => 0.55,
                    KeySetupStage::Verifying => 0.85,
                });
                f.text(stage_label(*s, &self.target));
            }
            Status::Deleted => {
                f.heading("Status");
                f.text(i18n("The generated key was deleted."));
            }
            Status::Failed(view, origin) => {
                f.heading(view.title.as_deref().unwrap_or("Status"));
                f.status(&view.body, true);
                let mut buttons = vec![];
                if view.offers_connect() {
                    buttons.push(("Connect", Look::Suggested, true));
                }
                if delete_offered(view, *origin) {
                    buttons.push(("Delete Generated Key", Look::Destructive, true));
                }
                if let Some(i) = f.buttons(&buttons) {
                    if buttons[i].0 == "Connect" {
                        connect = true;
                    } else {
                        delete(&self.key, &self.delete_ok);
                    }
                }
            }
            Status::SecondFactor => {
                f.heading("Key Accepted, More Required");
                f.text(i18n("The server accepted the key but also asks for another factor, such as a one-time code. Use the key for this connection anyway?"));
                let mut buttons = vec![
                    ("Use Key", Look::Suggested, true),
                    ("Keep Current Settings", Look::Default, true),
                ];
                if matches!(self.key, Some((_, KeyOrigin::Generated))) {
                    buttons.push(("Delete Generated Key", Look::Destructive, true));
                }
                match f.buttons(&buttons) {
                    Some(0) => adopt = true,
                    Some(1) => f.close = true,
                    Some(_) => delete(&self.key, &self.delete_ok),
                    None => {}
                }
            }
        }
        if adopt && self.adopt() {
            f.close = true;
        }
        if connect && let Some(w) = win() {
            f.close = true;
            let t = i18n("Once the session is open and the host key is recorded, choose Set Up Key Authentication again.");
            toast::show(&t, ToastType::Info, None);
            MainWindow::start_connection_with_credential_resolution(
                w.state.clone(),
                w.terminal_notebook.clone(),
                w.split_view.clone(),
                w.sidebar.clone(),
                w.monitoring.clone(),
                self.id,
                None,
            );
        }
    }
}
impl Dialog for KeySetup {
    fn size(&self) -> (f32, f32) {
        (520., 560.)
    }
    fn draw(&mut self, f: &mut Form) {
        if self.poll() {
            f.close = true;
            return;
        }
        f.title(i18n("Set Up Key Authentication"));
        f.subtitle(self.target.clone());
        let (running, resolving) = (self.running(), self.lookup.is_some());
        let idle = !running && !resolving;
        let existing = self.existing == 1;
        let intro = if existing {
            "RustConn installs the key on {} and checks that it signs in. The stored password is kept."
        } else {
            "RustConn creates a key, installs it on {} and checks that it signs in. The stored password is kept."
        };
        f.text(i18n_f(intro, &[&self.target]));
        let mut ready = true;
        let mut passphrase = None;
        f.enabled(idle, |f| {
            f.group("", "", |f| {
                let modes = [i18n("Create a New Key"), i18n("Use an Existing Key")];
                if f.combo("Key", "", &mut self.existing, &modes) {
                    self.passphrase.clear();
                }
                if existing {
                    (ready, passphrase) = self.draw_existing(f);
                } else {
                    let types = [i18n("Ed25519 (Recommended)"), i18n("RSA 4096")];
                    f.combo("Key Type", "", &mut self.algorithm, &types);
                    let (path, reusable) = self.slot();
                    f.info("Key File", &path);
                    passphrase = Some(("Passphrase (Optional)", if reusable {
                        "A key from an earlier attempt is ready and will be used again. Enter its passphrase if it has one."
                    } else {
                        "A passphrase protects the key if someone copies it. Without an SSH agent it is asked on every connect."
                    }));
                }
            });
            if let Some((title, hint)) = passphrase {
                f.group("", hint, |f| {
                    f.password(title, &mut self.passphrase);
                });
            }
            if self.ask_password {
                f.group("", "Used once to install the key. Not saved.", |f| {
                    f.password("Account Password", &mut self.password);
                });
            }
        });
        if resolving {
            f.text(stage_label(KeySetupStage::ResolvingPassword, ""));
        }
        self.draw_status(f);
        if running {
            let stopping = self.cancel.as_ref().is_none_or(|c| c.load(Ordering::SeqCst));
            if f.header_start("Stop") && !stopping {
                self.stop();
            }
            return;
        }
        if f.header_start(if matches!(self.status, Status::None) { "Cancel" } else { "Close" }) {
            f.close = true;
        }
        let label = match &self.status {
            Status::Failed(v, _) if v.retry => Some("Try Again"),
            Status::Failed(..) | Status::SecondFactor => None,
            _ => Some("Set Up"),
        };
        if let Some(l) = label
            && f.header_end(l, ready && idle)
        {
            self.start();
        }
    }
}

fn switch_to_key(id: Uuid, path: &Path) -> Result<(), String> {
    let original = write(|s| {
        let original = s.get_connection(id).cloned().ok_or_else(|| i18n("the connection no longer exists"))?;
        let mut c = original.clone();
        let ProtocolConfig::Ssh(ssh) = &mut c.protocol_config else {
            return Err(i18n("the connection is not an SSH connection"));
        };
        ssh.auth_method = SshAuthMethod::PublicKey;
        ssh.key_source = SshKeySource::File { path: path.to_path_buf() };
        ssh.key_path = Some(path.to_path_buf());
        ssh.agent_key_fingerprint = None;
        ssh.identities_only = true;
        s.update_connection(id, c)?;
        Ok(original)
    })
    .ok_or_else(|| i18n("the application is busy"))??;
    reload();
    let text = i18n_f("'{}' now signs in with a key", &[&original.name]);
    let undo = std::rc::Rc::new(move || {
        let original = original.clone();
        let name = original.name.clone();
        match write(|s| s.update_connection(id, original)) {
            Some(Ok(())) => {
                reload();
                toast::show_success(&i18n_f("Restored the previous sign-in settings for '{}'", &[&name]));
            }
            _ => fail("Set Up Key Authentication", &i18n("The previous sign-in settings could not be restored.")),
        }
    });
    toast::show(&text, ToastType::Success, Some((i18n("Undo"), undo)));
    Ok(())
}
