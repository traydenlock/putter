//! Saves changed settings and gives them to the running parts.
use rustconn_core::config::{AppSettings, SecretBackendType, SecretSettings};

use super::super::{ok, reload, win};
use crate::alert::show_error;
use crate::dialogs::settings::secrets_tab::logic::save_pending_keyring_credentials;
use crate::gtk4::Widget;
use crate::i18n::i18n;
use crate::state::{with_state, with_state_mut};
use crate::ui::Look;

pub fn apply(settings: AppSettings) {
    let Some(w) = win() else { return };
    let before = with_state(&w.state, |s| s.settings().clone());
    let ui = settings.ui.clone();
    crate::terminal::apply_settings_to_all(&w, &settings.terminal);
    w.terminal_notebook
        .reapply_highlight_rules(&settings.highlight_rules, !settings.highlight_builtin_defaults_disabled);
    w.monitoring.apply_settings_to_all(&settings.monitoring);
    crate::accel::install(&settings.keybindings);
    if before.ui.color_scheme != ui.color_scheme {
        crate::ui::apply_color_scheme(ui.color_scheme);
    }
    if before.ui.sidebar_width != ui.sidebar_width {
        let width = rustconn_core::config::clamp_sidebar_width(ui.sidebar_width.unwrap_or(320));
        crate::ui::post(move |v, _, _| v.set_sidebar_width(width as f32));
    }
    persist(settings);
}

/// Saves the terminal theme alone and gives it to the open terminals.
pub fn terminal_theme(name: &str) {
    let Some(w) = win() else { return };
    crate::ui::actions::change_settings(&w, |s| s.terminal.color_theme = name.to_string());
    crate::ui::apply_interface_theme();
}

fn persist(settings: AppSettings) {
    let Some(w) = win() else { return };
    let retry = settings.clone();
    let (before, was_synced) = with_state(&w.state, |s| (s.settings().clone(), s.simple_sync_enabled()));
    let secrets = settings.secrets.clone();
    let synced = settings.sync.simple_sync_enabled;
    let route = (before.network != settings.network).then(|| with_state(&w.state, |s| s.remembered_route_snapshot()));
    if let Err(e) = with_state_mut(&w.state, |s| s.update_settings(settings)) {
        return save_error(retry, &e);
    }
    if let Some(r) = route {
        with_state(&w.state, |s| s.absorb_local_route_change(&r));
    }
    crate::vault_ops::forget_global_secret_misses();
    ok(&i18n("Settings saved"));
    crate::app::recheck_secret_backend_on_active_window();
    if !with_state_mut(&w.state, |s| s.take_persistence_failures()).is_empty() {
        show_error(&Widget, &i18n("Passphrase Not Saved on This Computer"), &i18n("The passphrase could not be encrypted for local storage, so it is kept for this session only and you will be asked for it again after a restart. Choose \"System keyring\" instead, or check that RustConn can write to its data directory."));
    }
    verify_portable(secrets.clone());
    save_credentials(before.secrets, secrets);
    if synced && !was_synced {
        let changed = with_state_mut(&w.state, |s| {
            let device = s.settings().sync.device_id;
            if s.sync_manager().should_import_simple_sync(device) {
                return s.simple_sync_import_and_apply().is_ok_and(|r| !r.is_empty());
            }
            if let Err(e) = s.simple_sync_export() {
                tracing::warn!(%e, "first Simple Sync export failed");
            }
            false
        });
        if changed {
            reload();
        }
    }
    crate::ui::refresh();
}

/// Writes credentials that belong in the system keyring, in the background.
pub fn save_credentials(before: SecretSettings, after: SecretSettings) {
    crate::utils::spawn_blocking_with_callback(
        move || save_pending_keyring_credentials(&before, &after),
        |r| {
            if r.write_failures > 0 {
                show_error(&Widget, &i18n("Credentials Not Saved to Keyring"), &i18n("The system keyring did not accept the credentials, so they are kept for this session only and will be gone after a restart. Check that your keyring service is running and unlocked, then save the settings again."));
            }
            if r.revoke_failures > 0 {
                tracing::warn!(count = r.revoke_failures, "some stale keyring entries could not be removed");
            }
        },
    );
}

fn verify_portable(s: SecretSettings) {
    if s.preferred_backend != SecretBackendType::PortableEncryptedFile {
        return;
    }
    let Some(pass) = s.portable_passphrase else { return };
    let path = rustconn_core::secret::resolve_portable_store_path(s.portable_file_path.as_deref());
    if !path.exists() {
        return;
    }
    crate::utils::spawn_blocking_with_callback(
        move || rustconn_core::secret::verify_portable_passphrase(&path, &pass),
        |r| {
            let Err(rustconn_core::error::SecretError::IncorrectPassphrase) = r else { return };
            if let Some(w) = win() {
                // A key that opens nothing must not count as unlocked.
                with_state_mut(&w.state, |s| s.lock_portable_store());
            }
            show_error(
                &Widget,
                &i18n("Passphrase Does Not Open the Portable File"),
                &i18n("The passphrase you saved does not decrypt the portable credential file, so none of the passwords in it can be read. Open Settings ▸ Secrets and enter the passphrase the file was created with."),
            );
        },
    );
}

fn save_error(settings: AppSettings, error: &str) {
    let low = error.to_lowercase();
    let (title, hint) = if low.contains("permission") || low.contains("read-only") {
        (
            "Settings Could Not Be Saved: Access Denied",
            "RustConn is not allowed to write its configuration file. Check the permissions of the configuration folder, then retry.",
        )
    } else if low.contains("valid") {
        (
            "Settings Could Not Be Saved: Invalid Value",
            "A setting has a value that is not allowed. Reopen Settings and correct it.",
        )
    } else {
        (
            "Settings Could Not Be Saved: Write Error",
            "The configuration file could not be written. Check that the disk is not full and that no other process locks the folder, then retry.",
        )
    };
    let details = error.to_string();
    crate::ui::alert(
        &i18n(title),
        &format!("{}\n\n{error}", i18n(hint)),
        vec![
            ("close", i18n("Close"), Look::Default),
            ("copy", i18n("Copy Details"), Look::Default),
            ("retry", i18n("Retry"), Look::Suggested),
        ],
        move |r| match r {
            "retry" => persist(settings),
            "copy" => {
                crate::ui::copy_text(details.clone());
                crate::glib::idle_add_local_once(move || save_error(settings, &details));
            }
            _ => {}
        },
    );
}
