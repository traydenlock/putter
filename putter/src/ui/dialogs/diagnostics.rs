//! Diagnose Connection: runs the checks of one connection.
use std::collections::HashSet;
use std::sync::Arc;

use rustconn_core::config::{NetworkSettings, SecretBackendType, SecretSettings};
use rustconn_core::diagnostics::env::{ComponentState, VaultState};
use rustconn_core::diagnostics::model::{
    Check, CheckStatus, ComponentId, Detail, DiagnosticsEvent, DiagnosticsReport, RecommendedAction, SkipReason,
    StepId,
};
use rustconn_core::diagnostics::{DiagnosticsOptions, DiagnosticsRequest, Identity, SystemEnv, render, run, text};
use rustconn_core::models::{Connection, ConnectionGroup, PasswordSource};
use rustconn_core::secret::CancellationToken;
use rustconn_core::testing::TestContext;
use uuid::Uuid;

use super::{ok, read, win};
use crate::i18n::{i18n, i18n_f};
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};

#[path = "diagnostics_text.rs"]
mod words;

enum Message {
    Event(DiagnosticsEvent),
    Done(Box<DiagnosticsReport>),
}
#[derive(Clone)]
struct Snapshot {
    connection: Connection,
    connections: Vec<Connection>,
    groups: Vec<ConnectionGroup>,
    network: NetworkSettings,
    secrets: SecretSettings,
    variables: HashSet<String>,
}
struct Diagnose {
    snapshot: Snapshot,
    cancel: CancellationToken,
    cancelling: bool,
    running: Option<async_channel::Receiver<Message>>,
    checking: String,
    report: Option<DiagnosticsReport>,
    open: HashSet<usize>,
    details: bool,
}

impl Diagnose {
    fn start(&mut self) {
        self.report = None;
        self.cancelling = false;
        self.checking.clear();
        self.cancel = CancellationToken::new();
        let (tx, rx) = async_channel::unbounded();
        self.running = Some(rx);
        let (snapshot, token) = (self.snapshot.clone(), self.cancel.clone());
        std::thread::spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(r) => r,
                Err(e) => {
                    tracing::error!("diagnostics: no runtime: {e}");
                    drop(tx);
                    crate::ui::wake();
                    return;
                }
            };
            let env = system_env(&snapshot.secrets);
            let options = DiagnosticsOptions {
                defined_variables: snapshot.variables.clone(),
                ..DiagnosticsOptions::default()
            };
            let request = DiagnosticsRequest {
                connection: &snapshot.connection,
                ctx: TestContext {
                    connections: &snapshot.connections,
                    groups: &snapshot.groups,
                    network: &snapshot.network,
                },
                options: &options,
            };
            let events = tx.clone();
            let report = runtime.block_on(run(request, &env, &token, &move |event| {
                let _ = events.try_send(Message::Event(event));
                crate::ui::wake();
            }));
            let _ = tx.try_send(Message::Done(Box::new(report)));
            drop(tx);
            crate::ui::wake();
        });
    }
    fn poll(&mut self) {
        let Some(rx) = self.running.clone() else { return };
        loop {
            match rx.try_recv() {
                Ok(Message::Event(DiagnosticsEvent::CheckStarted(_, id))) => {
                    self.checking = i18n_f("Checking: {}", &[&words::check_label(id)]);
                }
                Ok(Message::Event(_)) => {}
                Ok(Message::Done(r)) => {
                    let bad = |s| matches!(s, CheckStatus::Warning | CheckStatus::Failed);
                    self.open = r.steps.iter().enumerate().filter(|(_, s)| bad(s.status)).map(|(i, _)| i).collect();
                    self.report = Some(*r);
                }
                Err(async_channel::TryRecvError::Empty) => return,
                Err(async_channel::TryRecvError::Closed) => break,
            }
        }
        self.running = None;
    }
    fn summary(&self) -> (&'static str, String, String, Option<RecommendedAction>) {
        let Some(r) = &self.report else {
            return if self.running.is_some() {
                ("loader-circle", i18n("Checking…"), self.checking.clone(), None)
            } else {
                ("circle-x", i18n("The checks could not run."), String::new(), None)
            };
        };
        let (icon, title) = match r.verdict {
            _ if r.cancelled => ("info", i18n("Cancelled")),
            CheckStatus::Passed | CheckStatus::Skipped => ("check", i18n("No problems found")),
            CheckStatus::Warning => ("triangle-alert", i18n("The connection may have problems")),
            CheckStatus::Failed => ("circle-x", i18n("The connection will probably fail")),
        };
        let (detail, action) = match r.primary_check() {
            Some(c) => {
                let mut line = format!("{}: {}", words::check_label(c.id), words::finding(c.finding.code));
                if let Some(a) = c.action {
                    line.push('\n');
                    line.push_str(&words::action_text(a));
                }
                (line, c.action)
            }
            None if r.cancelled => (i18n("What finished before you cancelled is listed below."), None),
            None => (
                i18n("No problem was found in the checks that ran. That does not promise the connection will succeed."),
                None,
            ),
        };
        (icon, title, detail, action)
    }
}
impl Dialog for Diagnose {
    fn size(&self) -> (f32, f32) {
        (600., 680.)
    }
    fn closed(&mut self) {
        self.cancel.cancel();
    }
    fn draw(&mut self, f: &mut Form) {
        self.poll();
        f.title(i18n("Diagnose Connection"));
        if f.header_end_icon("copy", "Copy Report")
            && let Some(r) = &self.report
        {
            let detail = if self.details { Detail::Detailed } else { Detail::Safe };
            crate::ui::copy_text(render(r, detail, &Identity::current()));
            ok("Report copied");
        }
        let (icon, title, detail, action) = self.summary();
        f.summary(icon, &title, &detail);
        if let Some(a) = action
            && let Some(label) = words::action_button(a)
            && f.buttons(&[(&label, Look::Suggested, true)]).is_some()
        {
            match a {
                RecommendedAction::UnlockVault => {
                    if let Some(w) = win() {
                        crate::secret_lock::present_unlock(&crate::gtk4::Widget, &w.state, None);
                    }
                }
                RecommendedAction::EditConnection(_) => {
                    crate::ui::run_action(&format!("edit-connection-by-id::{}", self.snapshot.connection.id));
                }
                _ => {}
            }
        }
        if let Some(r) = &self.report {
            let who = Identity::current();
            for (i, s) in r.steps.iter().enumerate() {
                f.group("", "", |f| {
                    let title = words::step_title(s.step);
                    let word = words::status_word(s.status);
                    if f.item(("step", i), status_icon(s.status), &title, &word, &[], &[], true).clicked
                        && !self.open.remove(&i)
                    {
                        self.open.insert(i);
                    }
                    if self.open.contains(&i) {
                        checks(f, s.step, &s.checks, &who);
                    }
                });
            }
        }
        f.group("Report", "", |f| {
            f.switch(
                "Include host names and details",
                "Adds host names and key file names to the copied report. Check it before you share it.",
                &mut self.details,
            );
        });
        let label = match () {
            () if self.running.is_none() => "Run Again",
            () if self.cancelling => "Cancelling…",
            () => "Cancel",
        };
        if f.buttons(&[(label, Look::Default, !self.cancelling || self.running.is_none())]).is_some() {
            if self.running.is_some() {
                self.cancelling = true;
                self.cancel.cancel();
            } else {
                self.start();
            }
            crate::ui::refresh();
        }
    }
}
fn status_icon(s: CheckStatus) -> &'static str {
    match s {
        CheckStatus::Passed => "check",
        CheckStatus::Warning => "triangle-alert",
        CheckStatus::Failed => "circle-x",
        CheckStatus::Skipped => "ban",
    }
}
fn checks(f: &mut Form, step: StepId, all: &[Check], who: &Identity) {
    if all.is_empty() {
        f.text(words::skip_text(SkipReason::NotApplicable));
    }
    for (n, c) in all.iter().enumerate() {
        let mut sub = match (c.status, c.skip) {
            (CheckStatus::Skipped, Some(reason)) => words::skip_text(reason),
            _ => words::finding(c.finding.code),
        };
        let values = text::fields_text(&c.finding.fields, Detail::Detailed, who);
        if !values.is_empty() {
            sub = format!("{sub} ({values})");
        }
        if let Some(a) = c.action {
            sub = format!("{sub}\n{}", words::action_text(a));
        }
        let word = words::status_word(c.status);
        let key = ("check", words::step_title(step), n);
        f.item(key, status_icon(c.status), &words::check_label(c.id), &sub, &[word], &[], false);
    }
}

fn system_env(secrets: &SecretSettings) -> SystemEnv {
    let secrets = secrets.clone();
    SystemEnv::new()
        .with_component_probe(Arc::new(|id| match id {
            ComponentId::FreeRdp => {
                crate::embedded_rdp::detect::detect_best_freerdp().map(|_| ComponentState::Installed(None))
            }
            _ => None,
        }))
        .with_vault_probe(Arc::new(move |c| vault_state(&secrets, c)))
}
fn vault_state(secrets: &SecretSettings, c: &Connection) -> VaultState {
    if c.secret_backend.is_some() || c.password_source != PasswordSource::Vault {
        return VaultState::Unknown;
    }
    match secrets.preferred_backend {
        SecretBackendType::PortableEncryptedFile if secrets.portable_passphrase.is_none() => VaultState::Locked,
        SecretBackendType::Bitwarden => {
            let dir = secrets.bitwarden_data_dir.as_deref();
            let unlocked = secrets.bitwarden_storage() != rustconn_core::secret::CredentialStorage::None
                || rustconn_core::secret::has_session_key_in(dir)
                || (dir.is_none() && std::env::var_os("BW_SESSION").is_some_and(|v| !v.is_empty()));
            if unlocked { VaultState::Available(None) } else { VaultState::Locked }
        }
        _ => VaultState::Unknown,
    }
}

pub fn open(id: Uuid) {
    let snapshot = super::write(|s| {
        let connections = s.connection_manager().list_connections_owned();
        let settings = s.settings();
        Some(Snapshot {
            connection: s.get_connection(id)?.clone(),
            connections,
            groups: s.list_groups().into_iter().cloned().collect(),
            network: settings.network.clone(),
            secrets: settings.secrets.clone(),
            variables: settings.global_variables.iter().map(|v| v.name.clone()).collect(),
        })
    });
    let Some(snapshot) = snapshot.flatten() else { return };
    let mut d = Diagnose {
        snapshot,
        cancel: CancellationToken::new(),
        cancelling: false,
        running: None,
        checking: String::new(),
        report: None,
        open: HashSet::new(),
        details: false,
    };
    d.start();
    crate::ui::open(d);
}
