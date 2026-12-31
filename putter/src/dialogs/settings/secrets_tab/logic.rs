//! What the Secrets page does besides drawing: signing in, checking what was
//! typed, and keeping credentials in the system keyring.
use rustconn_core::config::SecretSettings;
use secrecy::SecretString;

use super::detection::*;
use super::keyring::*;
use crate::i18n::i18n;

/// What the Unlock button needs to sign an account in with its API key.
pub struct ApiSignIn {
    /// The server to point the account at first, if not bitwarden.com.
    pub server: Option<String>,
    /// The backend's keyring scope, where saved API credentials are read.
    pub scope: Option<String>,
    /// The client id and secret typed on the page; `None` reads the saved
    /// ones from the keyring.
    pub typed: Option<(SecretString, SecretString)>,
}

/// `id` and `secret` as secrets, when both are filled in.
pub fn non_empty_pair(id: &str, secret: &str) -> Option<(SecretString, SecretString)> {
    let (id, secret) = (id.trim(), secret.trim());
    (!id.is_empty() && !secret.is_empty()).then(|| {
        (
            SecretString::from(id.to_owned()),
            SecretString::from(secret.to_owned()),
        )
    })
}

/// Signs the account in `dir` in with its API key, when it is not signed in.
///
/// Points it at `sign_in.server` first, so a Vaultwarden or EU account never
/// reaches bitwarden.com. Blocking: runs on a worker thread.
pub fn sign_in_with_api_key(dir: Option<&std::path::Path>, sign_in: ApiSignIn) -> Result<(), String> {
    let bw_cmd = rustconn_core::secret::get_bw_cmd();
    if check_bitwarden_status_sync(&bw_cmd, dir) != BwVaultStatus::Unauthenticated {
        return Ok(());
    }
    crate::async_utils::with_runtime(|rt| {
        rt.block_on(async {
            let (id, secret) = match sign_in.typed {
                Some(pair) => pair,
                None => rustconn_core::secret::get_api_credentials_from_keyring_scoped(
                    sign_in.scope.as_deref(),
                )
                .await
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "no client id and secret".to_string())?,
            };
            if let Some(server) = sign_in.server.as_deref() {
                rustconn_core::secret::configure_server_in(dir, server.trim())
                    .await
                    .map_err(|e| e.to_string())?;
            }
            rustconn_core::secret::login_with_api_key_in(dir, &id, &secret)
                .await
                .map_err(|e| e.to_string())
        })
    })?
}

/// Reports whether a typed portable passphrase will be discarded when saving.
///
/// A confirmation that is merely blank is accepted for a store that already
/// exists — the passphrase is checked against the file itself there, and "I did
/// not retype it" is the same answer the other backends accept. For a store that
/// does not exist yet there is nothing to check against and the first write
/// makes whatever was typed the key forever, so the confirmation is required.
///
/// Returns `false` when nothing was typed. That case used to reach the same
/// refusal branch as a real mismatch, so opening Preferences on a machine with
/// no portable file and closing it again logged a warning about a passphrase the
/// user had never entered.
///
/// [`collect_secret_settings`] and the dialog's close handler both call this, so
/// the value that is dropped and the message that reports it cannot disagree.
pub fn portable_passphrase_is_unconfirmed(
    store_path: &std::path::Path,
    pass_text: &str,
    confirm_text: &str,
) -> bool {
    if pass_text.is_empty() {
        return false;
    }
    let confirmed = if store_path.exists() {
        confirm_text.is_empty() || confirm_text == pass_text
    } else {
        !confirm_text.is_empty() && confirm_text == pass_text
    };
    !confirmed
}

// Shared by the two branches that can report a weak passphrase, so the wording
// cannot drift between "weak" alone and "weak and unconfirmed".
pub fn passphrase_weakness_message(strength: rustconn_core::secret::PassphraseStrength) -> String {
    if matches!(
        strength,
        rustconn_core::secret::PassphraseStrength::TooShort
    ) {
        i18n(
            "A passphrase this short can be guessed quickly. This file is meant to be copied to your other computers, so the passphrase is the only thing protecting it.",
        )
    } else {
        i18n(
            "This passphrase would not take long to guess. Several unrelated words make a much stronger one, and are easier to remember than symbols.",
        )
    }
}

/// Outcome of the deferred keyring writes and revocations.
#[derive(Debug, Clone, Copy, Default)]
pub struct KeyringSaveOutcome {
    /// Credentials that could not be written to the system keyring.
    ///
    /// Non-zero means the secret exists in memory only and will be gone after a
    /// restart, so the user has to be told (issue #272 follow-up).
    pub write_failures: u32,
    /// Stale keyring entries that could not be removed.
    pub revoke_failures: u32,
}

/// Saves credentials to the system keyring based on the storage choices in
/// `current`, and revokes entries that `current` no longer stores there
/// (compared against `previous`, the settings in force before the save).
///
/// Call this **asynchronously** after collecting settings (e.g. via
/// `glib::spawn_future_local` + `gio::spawn_blocking`) to avoid blocking the GTK
/// main loop.
pub fn save_pending_keyring_credentials(
    previous: &SecretSettings,
    current: &SecretSettings,
) -> KeyringSaveOutcome {
    let mut outcome = save_pending_for_backend(previous, current);
    // Each backend profile the same way, against its own previous settings: a
    // new profile has none, so whatever it keeps in the keyring is written.
    for profile in &current.backend_profiles {
        let before = previous
            .backend_profiles
            .iter()
            .find(|p| p.id == profile.id)
            .map_or_else(SecretSettings::default, |p| p.settings.clone());
        let one = save_pending_for_backend(&before, &profile.settings);
        outcome.write_failures += one.write_failures;
        outcome.revoke_failures += one.revoke_failures;
    }
    // A removed profile leaves nothing behind in the keyring: compared with
    // settings that keep nothing there, all its entries are revoked.
    for gone in previous
        .backend_profiles
        .iter()
        .filter(|p| !current.backend_profiles.iter().any(|c| c.id == p.id))
    {
        let nothing = SecretSettings {
            keyring_scope: gone.settings.keyring_scope.clone(),
            bitwarden_data_dir: gone.settings.bitwarden_data_dir.clone(),
            kdbx_save_to_keyring: false,
            bitwarden_save_to_keyring: false,
            onepassword_save_to_keyring: false,
            passbolt_save_to_keyring: false,
            portable_save_to_keyring: false,
            ..SecretSettings::default()
        };
        outcome.revoke_failures += revoke_stale_keyring_credentials(&gone.settings, &nothing);
    }
    outcome
}

/// [`save_pending_keyring_credentials`] for one backend: the default, or one
/// profile, each under its own keyring scope.
pub fn save_pending_for_backend(
    previous: &SecretSettings,
    current: &SecretSettings,
) -> KeyringSaveOutcome {
    use secrecy::ExposeSecret;
    let mut outcome = KeyringSaveOutcome::default();
    let scope = current.keyring_scope.as_deref();
    let bw_scope = current.keyring_scope.as_deref();

    if current.kdbx_save_to_keyring
        && current.kdbx_use_password
        && let Some(ref pw) = current.kdbx_password
        && !save_kdbx_password_to_keyring(scope, pw.expose_secret())
    {
        outcome.write_failures += 1;
    }
    if current.bitwarden_save_to_keyring
        && let Some(ref pw) = current.bitwarden_password
        && !save_bw_password_to_keyring(bw_scope, pw.expose_secret())
    {
        outcome.write_failures += 1;
    }
    // The API key pair follows the Bitwarden storage choice: with the keyring
    // selected no encrypted blob is written to disk, so the keyring is the only
    // place these can live.
    if current.bitwarden_save_to_keyring
        && current.bitwarden_use_api_key
        && let (Some(id), Some(secret)) = (
            current.bitwarden_client_id.as_ref(),
            current.bitwarden_client_secret.as_ref(),
        )
        && !save_bw_api_credentials_to_keyring(bw_scope, id, secret)
    {
        outcome.write_failures += 1;
    }
    if current.onepassword_save_to_keyring
        && let Some(ref token) = current.onepassword_service_account_token
        && !save_op_token_to_keyring(scope, token.expose_secret())
    {
        outcome.write_failures += 1;
    }
    if current.passbolt_save_to_keyring
        && let Some(ref pp) = current.passbolt_passphrase
        && !save_pb_passphrase_to_keyring(scope, pp.expose_secret())
    {
        outcome.write_failures += 1;
    }
    if current.portable_save_to_keyring
        && let Some(ref pp) = current.portable_passphrase
        && !save_portable_passphrase_to_keyring(scope, pp.expose_secret())
    {
        outcome.write_failures += 1;
    }

    outcome.revoke_failures = revoke_stale_keyring_credentials(previous, current);

    outcome
}

/// Removes keyring entries whose backend no longer stores its secret there.
///
/// Returns the number of deletions that failed. Switching a backend to
/// "Encrypted file" / "Don't save" (or turning it off) previously left the
/// keyring entry behind forever, so a stored secret could never be revoked.
pub fn revoke_stale_keyring_credentials(previous: &SecretSettings, current: &SecretSettings) -> u32 {
    let revocations = current.keyring_revocations(previous);
    if !revocations.any() {
        return 0;
    }

    let mut failures = 0u32;
    let scope = previous.keyring_scope.as_deref();
    let bw_scope = previous.keyring_scope.as_deref();
    if revocations.kdbx_password && !delete_kdbx_password_from_keyring(scope) {
        failures += 1;
    }
    if revocations.bitwarden_password && !delete_bw_password_from_keyring(bw_scope) {
        failures += 1;
    }
    if revocations.bitwarden_api_credentials && !delete_bw_api_credentials_from_keyring(bw_scope) {
        failures += 1;
    }
    if revocations.onepassword_token && !delete_op_token_from_keyring(scope) {
        failures += 1;
    }
    if revocations.passbolt_passphrase && !delete_pb_passphrase_from_keyring(scope) {
        failures += 1;
    }
    if revocations.portable_passphrase && !delete_portable_passphrase_from_keyring(scope) {
        failures += 1;
    }
    failures
}

/// External terminals to try for an interactive `program subcommand` (`op
/// signin`, `pass-cli login`), desktop-native choice first.
/// `xdg-terminal-exec` follows the user's configured default; the rest are the
/// terminals shipped by GNOME (ptyxis, gnome-terminal), KDE (konsole), XFCE and
/// the common standalone ones. Each takes the command in its own syntax.
pub fn terminal_launchers(program: &str, subcommand: &str) -> Vec<(&'static str, Vec<String>)> {
    let own = |args: &[&str]| args.iter().map(|a| (*a).to_string()).collect::<Vec<_>>();
    let (p, sub) = (program, subcommand);
    vec![
        ("xdg-terminal-exec", own(&[p, sub])),
        ("ptyxis", own(&["--", p, sub])),
        ("kitty", own(&[p, sub])),
        ("foot", own(&[p, sub])),
        ("alacritty", own(&["-e", p, sub])),
        ("gnome-terminal", own(&["--", p, sub])),
        ("konsole", own(&["-e", p, sub])),
        // xfce4-terminal takes the whole command line as one string.
        (
            "xfce4-terminal",
            vec!["-e".to_string(), format!("{p} {sub}")],
        ),
        ("xterm", own(&["-e", p, sub])),
    ]
}

