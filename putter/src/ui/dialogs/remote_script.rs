//! Runs a local script on many hosts at once.
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use rustconn_core::models::{Connection, ConnectionGroup, PasswordSource, ProtocolType};
use rustconn_core::remote_script::{
    self, AskRequest, AskSink, DEFAULT_HOST_TIMEOUT, DEFAULT_PARALLEL, LaunchError, MAX_PARALLEL, RemoteHost,
    RunOptions, ScriptEvent, ScriptEventSink, ScriptFileError, ScriptKind, ScriptOutcome, ScriptTransport, WinRmTarget,
};
use rustconn_core::automation::ScriptEngine;
use secrecy::SecretString;
use uuid::Uuid;

use super::parts::Slot;
use super::{read, win};
use crate::glib;
use crate::gtk4::Widget;
use crate::i18n::{i18n, i18n_f, ni18n_f};
use crate::ui::form::{Dialog, Form, Hit, Row};
use crate::ui::{Look, alert, refresh};
use crate::utils::spawn_blocking_with_callback;
use crate::window::protocols::{
    dash_refusal_message, resolve_connection_target, resolve_globals_with_ask, ssh_tunnel_params_via_jump,
    start_gateway_probe_quiet, substitute_variables,
};
use crate::window::protocols_ssh::build_key_setup_launch;
use crate::state::SharedAppState;

const EVENT_POLL: Duration = Duration::from_millis(50);
const EVENTS_PER_POLL: usize = 500;

/// The read-only example a fresh dialog starts from. It only reads: running it
/// changes nothing on a host.
const EXAMPLE_SCRIPT: &str = r#"#!/usr/bin/env bash
# Read-only inventory: RustConn pipes this to bash on every selected SSH host.
echo "host: $(hostname 2>/dev/null || uname -n)"
echo "user: $(id -un 2>/dev/null)"
echo "kernel: $(uname -srm 2>/dev/null)"
echo "uptime: $(uptime 2>/dev/null)"
"#;

/// Says why a host was not started; core's text is untranslated.
fn launch_error_text(error: &LaunchError) -> String {
    match error {
        LaunchError::SshNotFound => {
            i18n("ssh was not found. Install OpenSSH to run scripts on SSH hosts.")
        }
        LaunchError::PythonNotFound => i18n(
            "python3 was not found. Install Python 3 with the pywinrm library to run scripts on WinRM hosts.",
        ),
        LaunchError::PyWinRmNotInstalled if rustconn_core::is_sandboxed() => i18n(
            "The pywinrm library is not installed. Install pywinrm in Menu → Components to run scripts on WinRM hosts.",
        ),
        LaunchError::PyWinRmNotInstalled => i18n(
            "The pywinrm library is not installed. Install python3-winrm from your distribution, or run: pip install pywinrm",
        ),
        LaunchError::NoWinRmPassword => {
            i18n("WinRM needs a password, and none is saved or entered for this host")
        }
        LaunchError::InvalidTarget { detail } => {
            i18n_f("This host cannot be reached with ssh: {}", &[detail])
        }
        LaunchError::PasswordNotStaged { detail } => {
            i18n_f("The password could not be handed to ssh: {}", &[detail])
        }
        LaunchError::TunnelFailed { detail } => i18n_f(
            "The SSH tunnel through the jump host could not be opened: {}",
            &[detail],
        ),
        LaunchError::RequestNotEncoded { detail } => {
            i18n_f("The WinRM request could not be prepared: {}", &[detail])
        }
        LaunchError::SpawnFailed { program, detail } => {
            i18n_f("{} could not be started: {}", &[program, detail])
        }
        LaunchError::ProductionNotConfirmed => {
            i18n("This is a production host and the run was not confirmed for production")
        }
        LaunchError::SessionNeedsSsh => i18n("A session script needs an SSH connection, not WinRM"),
    }
}

fn script_error_text(error: &ScriptFileError) -> String {
    match error {
        ScriptFileError::Unreadable(_) => i18n("The script could not be read"),
        ScriptFileError::NotAFile => i18n("Choose a script file, not a folder"),
        ScriptFileError::Empty => i18n("The script is empty"),
        ScriptFileError::TooLarge { max } => i18n_f(
            "The script is larger than {}",
            &[&format!("{} MiB", max / 1_048_576)],
        ),
        ScriptFileError::Binary => i18n("This is a binary file, not a script"),
    }
}

/// One script kind's targets.
#[derive(Default)]
struct Plan {
    ids: Vec<Uuid>,
    names: Vec<String>,
}

/// What the setup form's selection resolves to, for both script kinds.
#[derive(Default)]
struct Plans {
    bash: Plan,
    powershell: Plan,
    /// Selected connections a script cannot reach at all.
    left_out: usize,
    /// Hosts that will ask for a password at connect.
    asking: Vec<(Uuid, String)>,
}

/// Resolves a selection of connection and group ids to what each kind runs on.
fn plans(ids: &[Uuid], connections: &[Connection], groups: &[ConnectionGroup]) -> Plans {
    let bash = remote_script::script_targets(ids, connections, groups, ScriptKind::Bash);
    let powershell =
        remote_script::script_targets(ids, connections, groups, ScriptKind::PowerShell);
    // `skipped` counts what is not SSH for bash and not WinRM for PowerShell;
    // the difference is what neither can reach.
    let left_out = bash.skipped.saturating_sub(powershell.hosts.len());
    let asking = bash
        .hosts
        .iter()
        .chain(&powershell.hosts)
        .filter(|c| c.password_source == PasswordSource::Prompt)
        .map(|c| (c.id, c.name.clone()))
        .collect();
    Plans {
        bash: Plan::of(&bash),
        powershell: Plan::of(&powershell),
        left_out,
        asking,
    }
}

/// The connections the host picker offers, by name.
fn pickable(connections: &[Connection]) -> Vec<&Connection> {
    let mut list: Vec<&Connection> = connections
        .iter()
        .filter(|c| matches!(c.protocol, ProtocolType::Ssh | ProtocolType::WinRm))
        .collect();
    list.sort_by_key(|c| c.name.to_lowercase());
    list
}

fn outcome_text(outcome: ScriptOutcome) -> String {
    match outcome {
        ScriptOutcome::Succeeded => i18n("Succeeded"),
        ScriptOutcome::ScriptFailed { code: Some(code) } => {
            i18n_f("Failed with exit code {}", &[&code.to_string()])
        }
        ScriptOutcome::ScriptFailed { code: None } => i18n("Stopped by a signal"),
        ScriptOutcome::StepFailed => i18n("Stopped on a script error"),
        ScriptOutcome::ConnectionFailed => i18n("Connection failed"),
        ScriptOutcome::TimedOut => i18n("Timed out"),
        ScriptOutcome::Cancelled => i18n("Cancelled"),
        ScriptOutcome::NotStarted => i18n("Could not start"),
    }
}

/// Whether the run window can execute a file by extension.
fn runnable_script(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["sh", "bash", "ps1", "rsc"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

/// What the setup page says about the chosen kind.
fn script_description(kind: ScriptKind) -> String {
    match kind {
        ScriptKind::Rsc => i18n(
            "A .rsc script runs like Tools → Scripts, in one session per SSH host. A question with the same text is asked once for every host, its own log files are not written (this run keeps each host's output), and WinRM hosts are left out.",
        ),
        ScriptKind::Bash | ScriptKind::PowerShell => i18n(
            "A .ps1 file runs in PowerShell on WinRM hosts; any other file runs with bash on SSH hosts, as the login user. Nothing is saved on the hosts. An SSH host you have never connected to is refused until its key is known.",
        ),
    }
}

/// A file-name piece safe on every platform: letters, digits, `-`, `_`. The
/// script file name and the host name are both untrusted here (a host is a
/// user-typed connection name and may hold `/` or `..`).
fn file_stem(name: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let cleaned: String = stem
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "script".to_string()
    } else {
        cleaned
    }
}

/// The next free run folder for `base`.
///
/// The timestamp is only second-resolution and two runs can start together;
/// the counter keeps their rows and files apart.
fn run_folder(runs: &Path, base: &str) -> PathBuf {
    let mut dir = runs.join(base);
    let mut n = 2;
    while dir.exists() {
        dir = runs.join(format!("{base}-{n}"));
        n += 1;
    }
    dir
}

/// Creates a directory that only the user can list.
///
/// The run folder holds remote output, which can contain credentials; 0600
/// files are not enough if another local user can read the host names and the
/// file names from a 0755 directory.
fn private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// A host's log name: the sanitised title plus a short connection id, so two
/// connections with the same name (allowed) cannot overwrite each other.
fn host_log_name(name: &str, id: Option<Uuid>) -> String {
    let stem = file_stem(name);
    match id {
        Some(id) => format!("{stem}-{}.log", &id.to_string()[..8]),
        None => format!("{stem}.log"),
    }
}

/// The hosts of `spec` whose recorded outcome is not [`ScriptOutcome::Succeeded`],
/// in run order: the re-run targets. `NotStarted` counts — the host never ran —
/// and so does an unrecorded row: a host whose finish never arrived.
#[must_use]
fn failed_subset(spec: &RunSpec, outcomes: &[Option<ScriptOutcome>]) -> (Vec<Uuid>, Vec<String>) {
    spec.ids
        .iter()
        .zip(&spec.names)
        .enumerate()
        .filter(|(row, _)| outcomes.get(*row).copied().flatten() != Some(ScriptOutcome::Succeeded))
        .map(|(_, (id, name))| (*id, name.clone()))
        .unzip()
}

/// Whether the finished run deserves the re-run offer: something ran, and
/// something of it did not succeed.
#[must_use]
const fn offers_rerun(finished: usize, failed: usize) -> bool {
    finished > 0 && failed > 0
}

/// What a run ran, kept after it finished so a re-run of its not-succeeded
/// hosts reuses the very same script and options.
struct RunSpec {
    script: Vec<u8>,
    options: RunOptions,
    ids: Vec<Uuid>,
    names: Vec<String>,
    file_name: String,
}

impl Plan {
    fn of(targets: &remote_script::ScriptTargets<'_>) -> Self {
        Self {
            ids: targets.hosts.iter().map(|c| c.id).collect(),
            names: targets.hosts.iter().map(|c| c.name.clone()).collect(),
        }
    }
}

impl Plans {
    fn is_empty(&self) -> bool {
        self.bash.ids.is_empty() && self.powershell.ids.is_empty()
    }
}


/// The passwords typed for hosts that ask for one; empty ones are none.
fn typed_passwords(asking: &[(Uuid, String)], fields: &HashMap<Uuid, String>, shared: Option<&str>) -> HashMap<Uuid, SecretString> {
    asking
        .iter()
        .filter_map(|(id, _)| {
            let t: &str = shared.or_else(|| fields.get(id).map(String::as_str))?;
            (!t.is_empty()).then(|| (*id, SecretString::from(t.to_string())))
        })
        .collect()
}

#[derive(Clone)]
struct HostRow {
    name: String,
    status: String,
    icon: &'static str,
}
/// A run and what came of it. Shared with the timers that fill it.
#[derive(Default)]
struct RunView {
    rows: RefCell<Vec<HostRow>>,
    output: RefCell<Vec<String>>,
    cancel: Arc<AtomicBool>,
    typed_passwords: RefCell<HashMap<Uuid, SecretString>>,
    succeeded: Cell<usize>,
    failed: Cell<usize>,
    pywinrm_prompted: Cell<bool>,
    running: Cell<bool>,
    close: Cell<bool>,
    run: RefCell<Option<RunSpec>>,
    outcomes: RefCell<Vec<Option<ScriptOutcome>>>,
    folder: RefCell<(bool, String)>,
    output_dir: RefCell<Option<PathBuf>>,
}
fn outcome_icon(outcome: ScriptOutcome) -> &'static str {
    match outcome {
        ScriptOutcome::Succeeded => "check",
        ScriptOutcome::TimedOut | ScriptOutcome::Cancelled => "triangle-alert",
        _ => "circle-x",
    }
}

impl RunView {
    fn set(&self, row: usize, status: String, icon: &'static str) {
        if let Some(r) = self.rows.borrow_mut().get_mut(row) {
            r.status = status;
            r.icon = icon;
        }
        refresh();
    }
    fn append(&self, row: usize, line: &str) {
        if let Some(t) = self.output.borrow_mut().get_mut(row) {
            t.push_str(line);
            t.push('\n');
        }
        refresh();
    }
    fn record(&self, row: usize, outcome: ScriptOutcome) {
        if let Some(o) = self.outcomes.borrow_mut().get_mut(row) {
            *o = Some(outcome);
        }
        let count = if outcome == ScriptOutcome::Succeeded { &self.succeeded } else { &self.failed };
        count.set(count.get() + 1);
        self.set(row, outcome_text(outcome), outcome_icon(outcome));
    }
    fn progress(&self) -> String {
        i18n_f(
            "Succeeded: {}, not succeeded: {}",
            &[&self.succeeded.get().to_string(), &self.failed.get().to_string()],
        )
    }
    fn finish(&self) {
        self.running.set(false);
        refresh();
    }
    fn start_folder(&self, config_dir: &Path, file_name: &str) {
        let runs = config_dir.join("script-runs");
        let base = format!("{}-{}", file_stem(file_name), chrono::Local::now().format("%Y%m%d-%H%M%S"));
        let dir = run_folder(&runs, &base);
        match private_dir(&runs).and_then(|()| private_dir(&dir)) {
            Ok(()) => {
                *self.folder.borrow_mut() = (true, dir.display().to_string());
                *self.output_dir.borrow_mut() = Some(dir);
            }
            Err(e) => {
                let t = i18n_f(
                    "The output folder could not be created, so host output is not saved: {}",
                    &[&e.to_string()],
                );
                *self.folder.borrow_mut() = (false, t);
                *self.output_dir.borrow_mut() = None;
            }
        }
    }
    fn write_output(&self, row: usize) {
        let Some(dir) = self.output_dir.borrow().clone() else { return };
        let Some(text) = self.output.borrow().get(row).cloned() else { return };
        let Some(name) = self.rows.borrow().get(row).map(|r| r.name.clone()) else { return };
        let id = self.run.borrow().as_ref().and_then(|s| s.ids.get(row).copied());
        let path = dir.join(host_log_name(&name, id));
        if let Err(e) = rustconn_core::fs_atomic::atomic_write(&path, text.as_bytes(), 0o600) {
            let t = i18n_f("The output of {} could not be saved: {}", &[&name, &e.to_string()]);
            *self.folder.borrow_mut() = (false, t);
        }
    }
    fn apply(&self, event: ScriptEvent, row_of_host: &[usize]) {
        match event {
            ScriptEvent::Started { host } => self.set(row_of_host[host], i18n("Running"), "loader"),
            ScriptEvent::Output { host, line, .. } => self.append(row_of_host[host], &line),
            ScriptEvent::OutputTruncated { host } => {
                self.append(row_of_host[host], &i18n("[further output dropped]"));
            }
            ScriptEvent::NotStarted { host, reason } => {
                if matches!(reason, LaunchError::PyWinRmNotInstalled) && !self.pywinrm_prompted.replace(true) {
                    crate::dialogs::present_missing_client(&Widget, "pywinrm");
                }
                self.append(row_of_host[host], &launch_error_text(&reason));
            }
            ScriptEvent::Finished { host, outcome } => {
                self.write_output(row_of_host[host]);
                self.record(row_of_host[host], outcome);
            }
        }
    }
}

// ---- the run -------------------------------------------------------------------

fn production_names(state: &SharedAppState, ids: &[Uuid]) -> Vec<String> {
    let Ok(s) = state.try_borrow() else { return vec![] };
    let groups = s.list_groups_owned();
    ids.iter()
        .filter_map(|id| s.get_connection(*id))
        .filter(|c| rustconn_core::models::effective_environment(c, &groups).is_production())
        .map(|c| c.name.clone())
        .collect()
}
fn confirm_and_start(view: &Rc<RunView>, spec: RunSpec, started: Slot<()>) {
    let Some(w) = win() else { return };
    let count = u32::try_from(spec.names.len()).unwrap_or(u32::MAX);
    let production = production_names(&w.state, &spec.ids);
    let mut body = ni18n_f(
        "It will run on {} host as its login user, and its changes cannot be undone.",
        "It will run on {} hosts as their login users, and its changes cannot be undone.",
        count,
        &[&count.to_string()],
    );
    let heading = if production.is_empty() {
        i18n_f("Run ‘{}’?", &[&spec.file_name])
    } else {
        body.push_str("\n\n");
        body.push_str(&i18n_f("Production hosts: {}", &[&production.join(", ")]));
        i18n_f("Run ‘{}’ on production?", &[&spec.file_name])
    };
    body.push_str("\n\n");
    body.push_str(&spec.names.iter().take(20).cloned().collect::<Vec<_>>().join("\n"));
    if spec.names.len() > 20 {
        body.push_str("\n…");
    }
    let view = view.clone();
    alert(
        &heading,
        &body,
        vec![("cancel", i18n("Cancel"), Look::Default), ("run", i18n("Run"), Look::Destructive)],
        move |r| {
            if r == "run" {
                started.put(());
                begin_run(&view, &w.state, spec);
            }
        },
    );
}
fn begin_run(view: &Rc<RunView>, state: &SharedAppState, mut spec: RunSpec) {
    spec.options.production_confirmed = true;
    view.succeeded.set(0);
    view.failed.set(0);
    view.pywinrm_prompted.set(false);
    view.cancel.store(false, Ordering::Relaxed);
    let dir = state.borrow().config_manager().config_dir().to_path_buf();
    view.start_folder(&dir, &spec.file_name);
    *view.outcomes.borrow_mut() = vec![None; spec.ids.len()];
    *view.output.borrow_mut() = vec![String::new(); spec.ids.len()];
    *view.rows.borrow_mut() = spec
        .names
        .iter()
        .map(|n| HostRow { name: n.clone(), status: i18n("Waiting"), icon: "clock" })
        .collect();
    view.running.set(true);
    refresh();
    let kind = ScriptKind::of_path(Path::new(&spec.file_name));
    let ids = spec.ids.clone();
    let outstanding = Rc::new(Cell::new(ids.len()));
    let next = Rc::new(Cell::new(Some((ids.clone(), spec.script.clone(), spec.options.clone()))));
    *view.run.borrow_mut() = Some(spec);
    let probed: Rc<dyn Fn()> = Rc::new({
        let (view, state) = (view.clone(), state.clone());
        move || {
            outstanding.set(outstanding.get() - 1);
            if outstanding.get() == 0
                && let Some((ids, script, options)) = next.take()
            {
                prepare_hosts(&view, &state, ids, script, options, kind);
            }
        }
    });
    for id in ids {
        let done = probed.clone();
        if !start_gateway_probe_quiet(state, id, move || done()) {
            probed();
        }
    }
}
fn prepare_hosts(
    view: &Rc<RunView>,
    state: &SharedAppState,
    ids: Vec<Uuid>,
    script: Vec<u8>,
    options: RunOptions,
    kind: ScriptKind,
) {
    let lookups: Vec<Option<(String, u16, Option<String>)>> = ids
        .iter()
        .map(|id| {
            let globals = resolve_globals_with_ask(state, *id);
            let s = state.borrow();
            let c = s.get_connection(*id)?;
            resolve_connection_target(&c.host, c.username.as_deref(), &globals).map(|(host, user)| (host, c.port, user))
        })
        .collect();
    let (view, state) = (view.clone(), state.clone());
    spawn_blocking_with_callback(
        move || {
            lookups
                .into_iter()
                .map(|l| {
                    l.is_none_or(|(host, port, user)| {
                        rustconn_core::ssh_tunnel::ssh_config_declares_proxy(&host, port, user.as_deref())
                    })
                })
                .collect::<Vec<bool>>()
        },
        move |declares| {
            let wanted: Vec<Uuid> = state
                .try_borrow()
                .map(|s| ids.iter().flat_map(|id| std::iter::once(*id).chain(s.jump_password_ids(*id))).collect())
                .unwrap_or_default();
            let warm = state.clone();
            crate::state::warm_connection_passwords(&warm, &wanted, move || {
                build_hosts(view, state, ids, declares, script, options, kind);
            });
        },
    );
}
fn build_hosts(
    view: Rc<RunView>,
    state: SharedAppState,
    ids: Vec<Uuid>,
    declares: Vec<bool>,
    script: Vec<u8>,
    options: RunOptions,
    kind: ScriptKind,
) {
    let mut queue = ids.into_iter().zip(declares).enumerate();
    let mut hosts = Vec::new();
    let mut row_of_host = Vec::new();
    let mut launch = Some((script, options));
    // One host at a time, so that the window stays alive with many of them.
    glib::timeout_add_local(Duration::from_millis(1), move || {
        if view.cancel.load(Ordering::Relaxed) {
            for row in 0..view.rows.borrow().len() {
                view.set(row, i18n("Cancelled"), outcome_icon(ScriptOutcome::Cancelled));
            }
            view.finish();
            return glib::ControlFlow::Break;
        }
        let Some((row, (id, declares_proxy))) = queue.next() else {
            if let Some((script, options)) = launch.take() {
                let (hosts, rows) = (std::mem::take(&mut hosts), std::mem::take(&mut row_of_host));
                start_workers(&view, hosts, rows, script, options, kind);
            }
            return glib::ControlFlow::Break;
        };
        match host(&view, &state, id, declares_proxy) {
            Ok(h) => {
                hosts.push(h);
                row_of_host.push(row);
            }
            Err(why) => {
                if !why.is_empty() {
                    view.append(row, &why);
                    view.write_output(row);
                }
                view.record(row, ScriptOutcome::NotStarted);
            }
        }
        glib::ControlFlow::Continue
    });
}
/// How to reach one host, or why that can't be said.
fn host(view: &RunView, state: &SharedAppState, id: Uuid, declares_proxy: bool) -> Result<RemoteHost, String> {
    let (connection, groups, cached) = state
        .try_borrow()
        .ok()
        .and_then(|s| Some((s.get_connection(id).cloned()?, s.list_groups_owned(), s.cached_connection_password(id))))
        .ok_or_else(String::new)?;
    let password = cached.or_else(|| view.typed_passwords.borrow().get(&id).cloned());
    let transport = if connection.protocol == ProtocolType::WinRm {
        winrm_transport(state, &connection, password).ok_or_else(String::new)?
    } else {
        let hops = rustconn_core::ssh_tunnel::HopHostKeys::KnownOnly;
        let l = build_key_setup_launch(&connection, state, &groups, password, Some(declares_proxy), hops)
            .ok_or_else(dash_refusal_message)?;
        ScriptTransport::Ssh { target: l.target, credentials: l.credentials }
    };
    let production = rustconn_core::models::effective_environment(&connection, &groups).is_production();
    Ok(RemoteHost { name: connection.name, transport, production })
}
fn winrm_transport(
    state: &SharedAppState,
    connection: &Connection,
    password: Option<SecretString>,
) -> Option<ScriptTransport> {
    let globals = resolve_globals_with_ask(state, connection.id);
    let mut resolved = connection.clone();
    resolved.host = substitute_variables(&connection.host, &globals);
    resolved.username = connection.username.as_ref().map(|u| substitute_variables(u, &globals));
    let hops = rustconn_core::ssh_tunnel::HopHostKeys::KnownOnly;
    let tunnel = ssh_tunnel_params_via_jump(state, connection, resolved.host.clone(), resolved.port, hops);
    WinRmTarget::for_connection(&resolved, password, tunnel).map(ScriptTransport::WinRm)
}
fn start_workers(
    view: &Rc<RunView>,
    hosts: Vec<RemoteHost>,
    row_of_host: Vec<usize>,
    script: Vec<u8>,
    options: RunOptions,
    kind: ScriptKind,
) {
    view.typed_passwords.borrow_mut().clear();
    if hosts.is_empty() {
        return view.finish();
    }
    let total = hosts.len();
    let (sender, receiver) = mpsc::channel();
    let sink: ScriptEventSink = Arc::new(move |event| {
        let _ = sender.send(event);
    });
    let (ask_sender, questions) = mpsc::channel::<AskRequest>();
    if kind == ScriptKind::Rsc {
        let ask: AskSink = Arc::new(move |request| {
            let _ = ask_sender.send(request);
        });
        std::thread::spawn(move || {
            let source = String::from_utf8_lossy(&script).into_owned();
            if let Err(e) = remote_script::run_session_script(&source, &hosts, &options, &ask, &sink) {
                for host in 0..total {
                    let reason = LaunchError::SpawnFailed { program: "script".into(), detail: e.to_string() };
                    sink(ScriptEvent::NotStarted { host, reason });
                    sink(ScriptEvent::Finished { host, outcome: ScriptOutcome::NotStarted });
                }
            }
        });
    } else {
        std::thread::spawn(move || {
            remote_script::run_script(&Arc::new(script), &hosts, &options, &sink);
        });
    }
    let view = view.clone();
    let mut done = 0;
    glib::timeout_add_local(EVENT_POLL, move || {
        while let Ok(q) = questions.try_recv() {
            ask_for_session(q);
        }
        for _ in 0..EVENTS_PER_POLL {
            let Ok(event) = receiver.try_recv() else { break };
            if matches!(event, ScriptEvent::Finished { .. }) {
                done += 1;
            }
            view.apply(event, &row_of_host);
        }
        if done == total {
            view.finish();
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
}
fn ask_for_session(request: AskRequest) {
    let AskRequest { prompt, host_name, echo, default, reply, .. } = request;
    let subtitle = if echo {
        i18n_f("Asked by {} — the answer is used for every host that asks it.", &[&host_name])
    } else {
        i18n_f("Asked by {} — this answer is used for this host only.", &[&host_name])
    };
    crate::script_runner::show_ask_dialog(None, &prompt, Some(&subtitle), echo, default.as_deref(), move |answer| {
        if let Err(mpsc::SendError(Some(mut unsent))) = reply.send(answer) {
            zeroize::Zeroize::zeroize(&mut unsent);
        }
    });
}

// ---- the dialogs ---------------------------------------------------------------

struct PickHosts {
    all: Vec<(Uuid, String, String, bool)>,
    query: String,
    done: Slot<Vec<Uuid>>,
}
impl Dialog for PickHosts {
    fn size(&self) -> (f32, f32) {
        (480., 520.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Hosts"));
        f.search("Search", &mut self.query);
        let buttons = [("Select All", Look::Default, true), ("Deselect All", Look::Default, true)];
        if let Some(i) = f.buttons(&buttons) {
            self.all.iter_mut().for_each(|h| h.3 = i == 0);
        }
        let q = self.query.to_lowercase();
        f.group("", "", |f| {
            for h in self.all.iter_mut().filter(|h| h.1.to_lowercase().contains(&q)) {
                f.scope(h.0, |f| f.check(&h.1, &h.2, &mut h.3));
            }
        });
        f.cancel_button();
        if f.header_end("Select", true) {
            self.done.put(self.all.iter().filter(|h| h.3).map(|h| h.0).collect());
            f.close = true;
        }
    }
}

struct Choice {
    label: String,
    path: PathBuf,
}
/// The example and the scripts of the library.
fn choices(config: &Path) -> Vec<Choice> {
    let mut v = vec![];
    let library = super::scripts::library().map(|m| m.scripts_dir());
    for dir in std::iter::once(config.join("script-examples")).chain(library) {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for path in entries.flatten().map(|e| e.path()).filter(|p| p.is_file() && runnable_script(p)) {
            let label = path.file_name().map_or_else(|| i18n("Script"), |n| n.to_string_lossy().into_owned());
            v.push(Choice { label, path });
        }
    }
    v.sort_by_key(|c| c.label.to_lowercase());
    v.dedup_by(|a, b| a.path == b.path);
    v
}
fn seed_example(config: &Path) -> Option<PathBuf> {
    let dir = config.join("script-examples");
    let path = dir.join("multi-host-inventory.sh");
    if !path.exists() {
        std::fs::create_dir_all(&dir).ok()?;
        std::fs::write(&path, EXAMPLE_SCRIPT).ok()?;
    }
    Some(path)
}
struct PickScript {
    all: Vec<(String, String)>,
    query: String,
    at: Option<usize>,
    done: Slot<String>,
}
impl Dialog for PickScript {
    fn size(&self) -> (f32, f32) {
        (500., 480.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Available Scripts"));
        f.search("Search", &mut self.query);
        let q = self.query.to_lowercase();
        let shown: Vec<usize> = (0..self.all.len())
            .filter(|i| {
                let (l, p) = &self.all[*i];
                l.to_lowercase().contains(&q) || p.to_lowercase().contains(&q)
            })
            .collect();
        let rows: Vec<Row> = shown.iter().map(|i| Row::new("file-code", &self.all[*i].0, &self.all[*i].1)).collect();
        let at = shown.iter().position(|i| Some(*i) == self.at);
        let hit = f.list("scripts", 0., at, &rows, false);
        if let Some(i) = hit.clicked.or(hit.opened) {
            self.at = Some(shown[i]);
        }
        f.cancel_button();
        if (f.header_end("Select", self.at.is_some()) || hit.opened.is_some())
            && let Some(i) = self.at
        {
            self.done.put(self.all[i].1.clone());
            f.close = true;
        }
    }
}

struct RemoteScript {
    connections: Vec<Connection>,
    groups: Vec<ConnectionGroup>,
    chosen: Vec<Uuid>,
    picked: Slot<Vec<Uuid>>,
    picked_script: Slot<String>,
    choices: Vec<Choice>,
    path: String,
    parallel: usize,
    minutes: u64,
    same: bool,
    shared: String,
    passwords: HashMap<Uuid, String>,
    error: String,
    view: Rc<RunView>,
    started: Slot<()>,
    results: bool,
    at: usize,
}
impl RemoteScript {
    fn picker(&self) -> PickHosts {
        let all = pickable(&self.connections)
            .into_iter()
            .map(|c| {
                let protocol = if c.protocol == ProtocolType::WinRm { "WinRM" } else { "SSH" };
                (c.id, c.name.clone(), format!("{} · {protocol}", c.host), self.chosen.contains(&c.id))
            })
            .collect();
        PickHosts { all, query: String::new(), done: self.picked.clone() }
    }
    fn setup(&mut self, f: &mut Form) {
        if let Some(p) = f.chosen("script").and_then(|p| p.into_iter().next()) {
            self.path = p.display().to_string();
            self.error.clear();
        }
        let kind = ScriptKind::of_path(Path::new(self.path.trim()));
        let ssh_only = kind == ScriptKind::Rsc;
        let p = plans(&self.chosen, &self.connections, &self.groups);
        let mut names = p.bash.names.clone();
        let mut left_out = p.left_out;
        if ssh_only {
            left_out += p.powershell.names.len();
        } else {
            names.extend(p.powershell.names.iter().cloned());
        }
        let title = match (left_out, ssh_only) {
            (0, _) => i18n("Hosts"),
            (n, true) => i18n_f("Hosts (not using SSH, left out: {})", &[&n.to_string()]),
            (n, false) => i18n_f("Hosts (not using SSH or WinRM, left out: {})", &[&n.to_string()]),
        };
        let asking: Vec<(Uuid, String)> =
            p.asking.iter().filter(|(id, _)| !ssh_only || p.bash.ids.contains(id)).cloned().collect();
        f.group("", &script_description(kind), |f| {
            if f.item("hosts", "server", &title, &names.join(", "), &[], &[("chevron-right", "Hosts")], true) != Hit::default() {
                crate::ui::open(self.picker());
            }
            let label = self
                .choices
                .iter()
                .find(|c| c.path.to_string_lossy() == self.path.as_str())
                .map_or_else(|| i18n("Choose File"), |c| c.label.clone());
            let (t, arrow) = (i18n("Available Scripts"), [("chevron-right", "Available Scripts")]);
            if f.item("scripts", "file-code", &t, &label, &[], &arrow, true) != Hit::default() {
                let all: Vec<_> =
                    self.choices.iter().map(|c| (c.label.clone(), c.path.display().to_string())).collect();
                let at = all.iter().position(|c| c.1 == self.path);
                crate::ui::open(PickScript { all, query: String::new(), at, done: self.picked_script.clone() });
            }
            if f.entry("Script File", &mut self.path) {
                self.error.clear();
            }
            if f.row_button("Choose File", "", "Choose…") {
                f.choose_files("script", false, false);
            }
            f.number("Hosts at Once", "", &mut self.parallel, (1, MAX_PARALLEL as i64), 1);
            f.number("Time Limit per Host (minutes)", "", &mut self.minutes, (1, 1440), 1);
        });
        if !asking.is_empty() {
            let hint = "For hosts set to ask at connect. A host whose field is empty gets no password.";
            f.group("Passwords", hint, |f| {
                if asking.len() > 1 {
                    f.switch("Use One Password for All Hosts", "", &mut self.same);
                }
                if self.same {
                    f.password("Password for All Hosts", &mut self.shared);
                } else {
                    for (id, name) in &asking {
                        f.scope(id, |f| f.password(name, self.passwords.entry(*id).or_default()));
                    }
                }
            });
        }
        f.status(&self.error.clone(), true);
        if f.header_start("Run") {
            match self.spec(kind, &p) {
                Ok(spec) => {
                    self.error.clear();
                    let shared = self.same.then_some(self.shared.as_str());
                    *self.view.typed_passwords.borrow_mut() = typed_passwords(&asking, &self.passwords, shared);
                    confirm_and_start(&self.view, spec, self.started.clone());
                }
                Err(e) => self.error = e,
            }
        }
    }
    fn spec(&self, kind: ScriptKind, p: &Plans) -> Result<RunSpec, String> {
        let path = PathBuf::from(self.path.trim());
        let script = remote_script::load_script(&path).map_err(|e| script_error_text(&e))?;
        if kind == ScriptKind::Rsc {
            let source =
                std::str::from_utf8(&script).map_err(|_| i18n("This session script is not valid text"))?;
            let engine = ScriptEngine::parse(source)
                .map_err(|e| i18n_f("This session script does not parse: {}", &[&e.to_string()]))?;
            if engine.uses_session_control() {
                return Err(i18n("This script starts or manages sessions; it cannot run on several hosts"));
            }
        }
        let plan = if kind == ScriptKind::PowerShell { &p.powershell } else { &p.bash };
        if plan.ids.is_empty() {
            return Err(i18n("None of the selected hosts can run this type of script"));
        }
        Ok(RunSpec {
            script,
            options: RunOptions {
                parallel: self.parallel,
                timeout: Duration::from_secs(self.minutes * 60),
                cancel: self.view.cancel.clone(),
                accept_new_host_keys: false,
                production_confirmed: false,
            },
            ids: plan.ids.clone(),
            names: plan.names.clone(),
            file_name: path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        })
    }
    fn show_results(&mut self, f: &mut Form) {
        let v = self.view.clone();
        f.subtitle(v.progress());
        let rows: Vec<Row> =
            v.rows.borrow().iter().map(|r| Row::new(r.icon, r.name.clone(), r.status.clone())).collect();
        let text = v.output.borrow().get(self.at).cloned().unwrap_or_default();
        let (good, folder) = v.folder.borrow().clone();
        let at = self.at;
        let hit = f.sides(
            250.,
            |f| f.list("hosts", 0., Some(at), &rows, false),
            |f| {
                f.text_view(&text);
                f.status(&folder, !good);
            },
        );
        if let Some(i) = hit.clicked {
            self.at = i;
        }
        if v.running.get() {
            let stopping = v.cancel.load(Ordering::Relaxed);
            if f.header_start(if stopping { "Stopping…" } else { "Stop" }) {
                v.cancel.store(true, Ordering::Relaxed);
            }
        } else if offers_rerun(v.succeeded.get() + v.failed.get(), v.failed.get()) && f.header_start("Re-run Failed") {
            let spec = v.run.borrow().as_ref().map(|s| {
                let (ids, names) = failed_subset(s, &v.outcomes.borrow());
                RunSpec {
                    script: s.script.clone(),
                    options: s.options.clone(),
                    ids,
                    names,
                    file_name: s.file_name.clone(),
                }
            });
            if let Some(s) = spec.filter(|s| !s.ids.is_empty()) {
                confirm_and_start(&v, s, self.started.clone());
            }
        }
    }
}
impl Dialog for RemoteScript {
    fn size(&self) -> (f32, f32) {
        (820., 600.)
    }
    /// A run ends before its window does.
    fn can_close(&mut self) -> bool {
        let v = &self.view;
        if !v.running.get() {
            return true;
        }
        if v.cancel.load(Ordering::Relaxed) {
            v.close.set(true);
            return false;
        }
        let v = v.clone();
        alert(
            &i18n("Stop the Script?"),
            &i18n("It is stopped on every host still running it, and the window closes. Changes it has already made stay in place."),
            vec![
                ("cancel", i18n("Keep Running"), Look::Default),
                ("stop", i18n("Stop and Close"), Look::Destructive),
            ],
            move |r| {
                if r == "stop" {
                    v.cancel.store(true, Ordering::Relaxed);
                    v.close.set(true);
                    refresh();
                }
            },
        );
        false
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Run Local Script"));
        if let Some(ids) = self.picked.take() {
            self.chosen = ids;
        }
        if let Some(p) = self.picked_script.take() {
            self.path = p;
            self.error.clear();
        }
        if self.started.take().is_some() {
            self.results = true;
            self.at = 0;
            self.shared.clear();
            self.passwords.clear();
        }
        if self.view.close.get() && !self.view.running.get() {
            f.close = true;
            return;
        }
        if self.results {
            self.show_results(f);
        } else {
            self.setup(f);
        }
    }
}
pub fn open() {
    let Some(w) = win() else { return };
    let mut chosen = w.sidebar.get_selected_ids();
    if chosen.is_empty() {
        chosen.extend(w.sidebar.get_selected_item().and_then(|i| Uuid::parse_str(&i.id()).ok()));
    }
    let Some((connections, groups, config)) = read(|s| {
        (s.list_connections_owned(), s.list_groups_owned(), s.config_manager().config_dir().to_path_buf())
    }) else {
        return;
    };
    let example = seed_example(&config);
    let d = RemoteScript {
        chosen,
        connections,
        groups,
        picked: Slot::default(),
        picked_script: Slot::default(),
        choices: choices(&config),
        path: example.map(|p| p.display().to_string()).unwrap_or_default(),
        parallel: DEFAULT_PARALLEL,
        minutes: DEFAULT_HOST_TIMEOUT.as_secs() / 60,
        same: false,
        shared: String::new(),
        passwords: HashMap::new(),
        error: String::new(),
        view: Rc::default(),
        started: Slot::default(),
        results: false,
        at: 0,
    };
    let p = plans(&d.chosen, &d.connections, &d.groups);
    let pick = p.is_empty().then(|| d.picker());
    crate::ui::open(d);
    if let Some(p) = pick {
        crate::ui::open(p);
    }
}
