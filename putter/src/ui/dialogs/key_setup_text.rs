//! What key setup says about each stage and each way it can fail.
use std::path::Path;

use rustconn_core::ssh_key_setup::{DeployStep, KeySetupError, NetworkFailure};

use crate::i18n::{i18n, i18n_f};

/// Which step of key setup is running, for the status line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySetupStage {
    /// Looking up the stored account password.
    ResolvingPassword,
    /// `ssh-keygen`.
    Generating,
    /// Reading the chosen existing key from disk.
    ReadingKey,
    /// Appending the key to the server's `authorized_keys`.
    Installing,
    /// Signing in with the new key.
    Verifying,
}

/// The status line for a running stage. `host` is `user@host` or `host`.
#[must_use]
pub fn stage_label(stage: KeySetupStage, host: &str) -> String {
    match stage {
        KeySetupStage::ResolvingPassword => i18n("Looking up the stored password…"),
        KeySetupStage::Generating => i18n("Generating key…"),
        KeySetupStage::ReadingKey => i18n("Reading the key…"),
        KeySetupStage::Installing => i18n_f("Installing the key on {}…", &[host]),
        KeySetupStage::Verifying => i18n("Checking that the key signs in…"),
    }
}

/// Where the private key on disk came from.
///
/// This is the one thing the "never delete a key RustConn did not create"
/// guarantee (D5) is built on: a key generated for *another* connection and
/// then picked here as "existing" still has a RustConn-shaped name, so the
/// guard in `ssh_key_setup::delete_generated_key` cannot be the only line of
/// defence. [`delete_offered`] is the single place that decides from this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyOrigin {
    /// `ssh-keygen`, written into RustConn's own `rustconn/` key directory.
    #[default]
    Generated,
    /// A private key the user already had, chosen from disk.
    Existing,
}

/// Whether "Delete Generated Key" may be offered: only when the failure
/// view asks for it **and** the key on disk is one RustConn generated.
///
/// An existing user key (`key == Some(KeyOrigin::Existing)`) or no key on
/// disk at all (`None`) is never offered deletion.
#[must_use]
pub fn delete_offered(view: &FailureView, key: Option<KeyOrigin>) -> bool {
    view.delete_key && key == Some(KeyOrigin::Generated)
}

/// How a candidate key path is shown in the key list: `~/…` under the home
/// directory (so a dropdown of file paths does not force the dialog wide),
/// the full path otherwise.
#[must_use]
pub fn display_key_path(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// What the dialog knows about how the account password was handled, which
/// decides how an authentication failure reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FailureContext {
    /// A password was handed to the install step.
    pub password_sent: bool,
    /// A password was available but the connection's options or proxy route
    /// stopped RustConn from passing it (the same gate as a normal connect).
    pub password_gated_off: bool,
    /// Where the private key came from: decides the wording of a couple of
    /// outcomes and, unconditionally, whether deletion is ever offered.
    pub key_origin: KeyOrigin,
}

/// The one extra thing a failure can ask for besides retrying.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureAction {
    /// Nothing else.
    None,
    /// Offer "Connect": open a normal session to accept the host key.
    Connect,
    /// Show the account password row: the user can fix this by typing it.
    AskPassword,
}

/// How one failure is shown: the text and which actions make sense.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureView {
    /// Heading, only for outcomes that deserve one.
    pub title: Option<String>,
    /// What happened and what to do.
    pub body: String,
    /// The extra action on offer.
    pub action: FailureAction,
    /// Offer to run the setup again.
    pub retry: bool,
    /// Offer "Delete Generated Key" (when a key exists on disk).
    pub delete_key: bool,
}

impl FailureView {
    /// A failure with just a message and no actions.
    #[must_use]
    pub fn message(body: String) -> Self {
        Self {
            title: None,
            body,
            action: FailureAction::None,
            retry: false,
            delete_key: false,
        }
    }

    /// Also offer to try again.
    #[must_use]
    pub fn retry(mut self) -> Self {
        self.retry = true;
        self
    }

    /// Also offer to delete the generated key.
    #[must_use]
    pub fn with_delete(mut self) -> Self {
        self.delete_key = true;
        self
    }

    fn titled(mut self, title: String) -> Self {
        self.title = Some(title);
        self
    }

    fn with_action(mut self, action: FailureAction) -> Self {
        self.action = action;
        self
    }

    /// Whether "Connect" is offered.
    #[must_use]
    pub fn offers_connect(&self) -> bool {
        self.action == FailureAction::Connect
    }

    /// Whether the account password row should be shown.
    #[must_use]
    pub fn asks_password(&self) -> bool {
        self.action == FailureAction::AskPassword
    }
}

/// The wording and actions for a failed run.
///
/// Exhaustive on purpose: a new [`KeySetupError`] variant in the core fails to
/// compile here instead of reaching the user as a blank message.
#[must_use]
pub fn failure_view(err: &KeySetupError, ctx: &FailureContext) -> FailureView {
    let view = failure_view_inner(err, *ctx);
    if ctx.key_origin == KeyOrigin::Existing {
        // D5: an existing user key is never offered for deletion, whatever
        // the arm below set. This is the net the per-arm wording changes
        // below do not need to repeat.
        return FailureView {
            delete_key: false,
            ..view
        };
    }
    view
}

#[expect(
    clippy::too_many_lines,
    reason = "one arm per error variant; splitting would only scatter the wording"
)]
fn failure_view_inner(err: &KeySetupError, ctx: FailureContext) -> FailureView {
    match err {
        KeySetupError::HostKeyUnknown => FailureView::message(i18n(
            "RustConn has not seen this server's host key yet, so nothing was sent. Connect once so the key is recorded, then try again. If the terminal asks about the key, check it before you accept.",
        ))
        .titled(i18n("Unknown Host Key"))
        .with_action(FailureAction::Connect)
        .retry(),
        KeySetupError::HostKeyChanged => FailureView::message(i18n(
            "The server's host key differs from the one on record. Someone may be intercepting the connection. Nothing was sent. Check the key with the server's administrator before connecting.",
        ))
        .titled(i18n("Host Key Changed")),
        KeySetupError::Network(failure) => FailureView::message(network_text(*failure)).retry(),
        KeySetupError::AuthFailed { server_methods } => auth_failed_view(server_methods, ctx),
        KeySetupError::PasswordExpired => FailureView::message(i18n(
            "The account password has expired. Change it on the server, then try again.",
        ))
        .retry(),
        KeySetupError::WrongPassphrase => {
            FailureView::message(i18n("The passphrase is not correct for this key."))
                .retry()
                .with_delete()
        }
        KeySetupError::KeyNotAccepted if ctx.key_origin == KeyOrigin::Existing => {
            FailureView::message(i18n(
                "The key was installed, but the server does not accept it. Common causes are wrong permissions on the home folder or ~/.ssh (StrictModes), a custom AuthorizedKeysFile, SELinux, or key sign-in being disabled.",
            ))
            .retry()
        }
        KeySetupError::KeyNotAccepted => FailureView::message(i18n(
            "The key was installed, but the server does not accept it. Common causes are wrong permissions on the home folder or ~/.ssh (StrictModes), a custom AuthorizedKeysFile, SELinux, or key sign-in being disabled. The key is kept so you can try again after fixing the server.",
        ))
        .retry()
        .with_delete(),
        KeySetupError::NoSentinel { .. } => FailureView::message(i18n(
            "Sign-in worked, but the server did not run the install command. The account may be limited to a fixed command or a restricted shell.",
        ))
        .with_delete(),
        KeySetupError::NoPosixShell => FailureView::message(i18n(
            "The server has no POSIX shell, for example a Windows server. Key setup supports Linux and other Unix-like servers.",
        ))
        .with_delete(),
        KeySetupError::DeployScriptFailed(step) => {
            FailureView::message(deploy_step_text(*step)).retry().with_delete()
        }
        KeySetupError::SshFailed { code: Some(code) } => {
            FailureView::message(i18n_f("ssh exited with code {}.", &[&code.to_string()]))
                .retry()
                .with_delete()
        }
        KeySetupError::SshFailed { code: None } => {
            FailureView::message(i18n("ssh was stopped by a signal."))
                .retry()
                .with_delete()
        }
        KeySetupError::KeygenMissing => FailureView::message(i18n(
            "ssh-keygen was not found. Install the OpenSSH client.",
        )),
        KeySetupError::SshMissing => {
            FailureView::message(i18n("ssh was not found. Install the OpenSSH client."))
        }
        KeySetupError::KeygenFailed { .. } => {
            FailureView::message(i18n("ssh-keygen could not create the key.")).retry()
        }
        KeySetupError::NoHomeDir => {
            FailureView::message(i18n("Your home folder could not be found."))
        }
        KeySetupError::KeyDir { path, .. } => FailureView::message(i18n_f(
            "Could not use the key folder {}.",
            &[&path.display().to_string()],
        ))
        .retry(),
        KeySetupError::KeyFileExists { path } => FailureView::message(i18n_f(
            "A file already exists at {}.",
            &[&path.display().to_string()],
        ))
        .retry(),
        KeySetupError::NoFreeKeyName { dir } => FailureView::message(i18n_f(
            "There is no free key file name in {}. Remove unused keys from it.",
            &[&dir.display().to_string()],
        )),
        KeySetupError::KeyFile { path, .. } => FailureView::message(i18n_f(
            "Could not read the key file {}.",
            &[&path.display().to_string()],
        ))
        .retry(),
        KeySetupError::RefusedToDelete { path } => FailureView::message(i18n_f(
            "{} was not created by RustConn, so it was not deleted.",
            &[&path.display().to_string()],
        )),
        KeySetupError::InvalidPublicKey(reason)
            if ctx.key_origin == KeyOrigin::Existing
                && *reason == rustconn_core::ssh_key_setup::PublicKeyError::UnsupportedType =>
        {
            FailureView::message(i18n(
                "Key setup supports Ed25519 and RSA keys. Choose another key.",
            ))
        }
        KeySetupError::InvalidPublicKey(_) if ctx.key_origin == KeyOrigin::Existing => {
            FailureView::message(i18n("The public key of this key file is not valid."))
        }
        // The reason is for the log; the user can do nothing with it.
        KeySetupError::InvalidPublicKey(_) => {
            FailureView::message(i18n("The generated public key is not valid.")).with_delete()
        }
        KeySetupError::NotAPrivateKey { path } => FailureView::message(i18n_f(
            "{} is not a private key. Choose the private key file, not the .pub file.",
            &[&path.display().to_string()],
        )),
        KeySetupError::NoPublicKey { path } => FailureView::message(i18n_f(
            "The public key for {} was not found. Put its .pub file next to it, or choose a key in the OpenSSH format.",
            &[&path.display().to_string()],
        )),
        KeySetupError::InvalidTarget => FailureView::message(i18n(
            "This host name or user name cannot be used for key setup.",
        )),
        KeySetupError::AskpassSetup => {
            FailureView::message(i18n("Could not prepare the password helper.")).retry()
        }
        KeySetupError::Spawn { program, .. } => {
            FailureView::message(i18n_f("Could not start {}.", &[program])).retry()
        }
        KeySetupError::Timeout => {
            FailureView::message(i18n("The server did not answer in time."))
                .retry()
                .with_delete()
        }
        KeySetupError::Cancelled => FailureView::message(i18n("Cancelled."))
            .retry()
            .with_delete(),
    }
}

fn network_text(failure: NetworkFailure) -> String {
    match failure {
        NetworkFailure::Refused => {
            i18n("Connection refused. Check the host, the port and that the SSH server is running.")
        }
        NetworkFailure::TimedOut => {
            i18n("The connection timed out. Check that the host is reachable.")
        }
        NetworkFailure::Unreachable => {
            i18n("The host is unreachable. Check the network connection.")
        }
        NetworkFailure::UnknownHost => {
            i18n("The host name could not be resolved. Check the host name.")
        }
        NetworkFailure::ClosedByRemote => i18n("The server closed the connection."),
    }
}

fn deploy_step_text(step: DeployStep) -> String {
    match step {
        DeployStep::CreateSshDir => i18n("Could not create ~/.ssh on the server."),
        DeployStep::CreateAuthorizedKeys => {
            i18n("Could not create ~/.ssh/authorized_keys on the server.")
        }
        DeployStep::ReadKey => i18n("The server did not receive the key."),
        DeployStep::AppendKey => i18n(
            "Could not add the key to ~/.ssh/authorized_keys on the server. Check the disk space and file permissions.",
        ),
    }
}

/// Whether a `Permission denied (…)` method list includes a password-like method.
fn offers_password(methods: &[String]) -> bool {
    methods
        .iter()
        .any(|m| m == "password" || m == "keyboard-interactive")
}

/// The four ways an authentication failure reads, told apart by what the server
/// offers and by whether a password went out.
///
/// A server that offers no password method at all is reported as such even when
/// a password was handed over: `ssh` never tried it, so "the password was not
/// accepted" would send the user to retype something that was never the problem.
fn auth_failed_view(methods: &[String], ctx: FailureContext) -> FailureView {
    if methods.is_empty() {
        return FailureView::message(i18n(
            "Too many authentication attempts. Remove unused keys from the SSH agent and try again.",
        ))
        .retry();
    }
    if !offers_password(methods) {
        return FailureView::message(i18n_f(
            "The server does not allow password sign-in (it offers: {}), so the key cannot be installed this way.",
            &[&methods.join(", ")],
        ));
    }
    if ctx.password_sent {
        // The password row opens so a typed password can replace a stale
        // stored one; without it every retry would send the same wrong password.
        return FailureView::message(i18n(
            "The server did not accept the password. Enter the account password and try again.",
        ))
        .with_action(FailureAction::AskPassword)
        .retry();
    }
    if ctx.password_gated_off {
        return FailureView::message(i18n(
            "The server asks for a password, but this connection's options or proxy prevent RustConn from passing the stored one safely.",
        ));
    }
    FailureView::message(i18n(
        "The server asks for a password. Enter the account password and try again.",
    ))
    .with_action(FailureAction::AskPassword)
    .retry()
}

