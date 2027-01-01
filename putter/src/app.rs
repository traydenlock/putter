//! Starting and stopping: loading the state, the background work of the main
//! window, the state of the secret store, and quitting.
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rustconn_core::config::{SecretBackendType, UnlockMode};
use uuid::Uuid;

use crate::glib;
use crate::i18n::{i18n, i18n_f, ni18n_f};
use crate::state::{SharedAppState, with_state, with_state_mut};
use crate::window::{MainWindow, main_window};

static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

pub fn is_shutting_down() -> bool {
    SHUTTING_DOWN.load(Ordering::Relaxed)
}
pub fn mark_shutting_down() {
    SHUTTING_DOWN.store(true, Ordering::Relaxed);
}
pub fn present_main_window() {
    crate::ui::post(|_, w, _| w.activate_window());
}
pub fn open_pending_launches() {
    let requests = crate::launch::take_pending();
    if !requests.is_empty()
        && let Some(w) = main_window()
    {
        w.open_launch_requests(requests);
    }
}

/// Loads the settings and starts everything that runs beside the window.
/// Called once the App Lock, if any, is open.
pub fn start() -> Result<Rc<MainWindow>, String> {
    let state = crate::state::create_shared_state()?;
    setup_history_flush(&state);
    let started = std::time::SystemTime::now();
    std::thread::spawn(move || {
        rustconn_core::ssh_agent::prune_stale_agent_keys();
        rustconn_core::sweep_gui_owned_files(started);
        rustconn_core::sweep_dead_owner_files();
        rustconn_core::cli_download::recover_interrupted_updates(started);
        rustconn_core::protocol::remove_stale_browser_profiles();
        crate::embedded_rdp::detect::warm_version_cache();
    });
    crate::ui::apply_color_scheme(with_state(&state, |s| s.settings().ui.color_scheme));
    let bitwarden_opens_itself = with_state(&state, |s| {
        let s = &s.settings().secrets;
        s.preferred_backend == SecretBackendType::Bitwarden
            && !rustconn_core::secret::lock_state::can_unlock_here(s)
    });
    crate::secret_lock::set_unlocking(bitwarden_opens_itself);
    rustconn_core::rdp_client::openh264_download::set_openh264_enabled(with_state(&state, |s| {
        s.settings().connection.use_openh264
    }));

    let w = MainWindow::install(state.clone());
    crate::app_lock::on_lock({
        let state = state.clone();
        move || crate::state::forget_all_cached_credentials(&state)
    });
    if with_state(&state, |s| s.settings().ui.enable_tray_icon) {
        crate::tray::start(&w);
    }
    crate::shutdown::quit_on_termination_signals(quit_now);
    rustconn_core::lock_events::subscribe(|_| {
        rustconn_core::ssh_agent::evict_own_keys();
    });
    rustconn_core::lock_events::subscribe(|_| {
        rustconn_core::secret::stop_serve_on_lock();
    });
    #[cfg(target_os = "linux")]
    rustconn_core::lock_events::start();
    #[cfg(not(target_os = "linux"))]
    watch_screen_lock();

    let requests = crate::launch::take_pending();
    if requests.is_empty() {
        let action = with_state(&state, |s| s.settings().ui.startup_action.clone());
        w.execute_startup_action(&action);
    } else {
        w.open_launch_requests(requests);
    }
    w.start_standalone_tunnels();
    w.restore_previous_sessions();
    glib::idle_add_local_once({
        let w = w.clone();
        move || startup_sync(&w)
    });
    export_loop(&w);
    watch_config(&w);
    glib::timeout_add_local(Duration::from_secs(1), || {
        crate::app_lock::report_refused_save();
        glib::ControlFlow::Continue
    });
    glib::idle_add_local_once({
        let w = w.clone();
        move || open_secrets(&w)
    });
    Ok(w)
}

fn setup_history_flush(state: &SharedAppState) {
    let (tx, rx) = async_channel::unbounded::<()>();
    state.borrow_mut().set_history_dirty_sender(tx.clone());
    let weak = Rc::downgrade(state);
    glib::spawn_future_local(async move {
        while rx.recv().await.is_ok() {
            glib::sleep(Duration::from_secs(2)).await;
            while rx.try_recv().is_ok() {}
            let Some(state) = weak.upgrade() else { break };
            let Ok(s) = state.try_borrow() else {
                let _ = tx.try_send(());
                continue;
            };
            let snapshot = s.take_history_snapshot_if_dirty();
            drop(s);
            if let Some((config, entries)) = snapshot {
                std::thread::spawn(move || {
                    if let Err(e) = config.save_history(&entries) {
                        tracing::error!(%e, "could not save the connection history");
                    }
                });
            }
        }
    });
}

fn startup_sync(w: &Rc<MainWindow>) {
    let reports = with_state_mut(&w.state, |s| s.run_startup_sync());
    if reports.iter().any(|r| r.has_changes()) {
        MainWindow::reload_sidebar_preserving_state(&w.state, &w.sidebar);
    }
    let Ok(s) = w.state.try_borrow() else { return };
    if !s.simple_sync_enabled() {
        return;
    }
    let w2 = w.clone();
    s.start_simple_sync_import(w.state.clone(), move |outcome| {
        let Some(Ok(r)) = outcome else { return };
        if !r.is_empty() {
            MainWindow::reload_sidebar_preserving_state(&w2.state, &w2.sidebar);
        }
        if r.has_failures() {
            let n = r.failed;
            w2.toast_overlay.show_warning(&ni18n_f(
                "{} synced change could not be applied",
                "{} synced changes could not be applied",
                n as u32,
                &[&n.to_string()],
            ));
        }
        if r.deleted_variables > 0 {
            let n = r.deleted_variables;
            w2.toast_overlay.show_toast(&ni18n_f(
                "{} variable was deleted on another device",
                "{} variables were deleted on another device",
                n as u32,
                &[&n.to_string()],
            ));
        }
    });
}

/// Writes changed Master groups and Simple Sync to their files.
fn export_loop(w: &Rc<MainWindow>) {
    let secs = with_state_mut(&w.state, |s| {
        let tx = s.sync_manager_mut().setup_export_channel();
        s.connection_manager().set_export_sender(tx);
        s.sync_manager().export_debounce_secs()
    });
    let retry: Rc<RefCell<HashSet<Uuid>>> = Rc::default();
    let running: Rc<RefCell<HashSet<Uuid>>> = Rc::default();
    let w = w.clone();
    glib::timeout_add_local(Duration::from_secs(u64::from(secs.max(1))), move || {
        let Ok(mut s) = w.state.try_borrow_mut() else { return glib::ControlFlow::Continue };
        let mut pending: HashSet<Uuid> = HashSet::new();
        while let Some(id) = s.sync_manager_mut().try_recv_export() {
            pending.insert(id);
        }
        let masters: HashMap<Uuid, String> = s
            .list_groups()
            .iter()
            .filter(|g| g.sync_mode == rustconn_core::sync::SyncMode::Master)
            .map(|g| (g.id, g.name.clone()))
            .collect();
        pending.extend(retry.borrow_mut().drain().filter(|id| masters.contains_key(id)));
        for id in pending {
            if !running.borrow_mut().insert(id) {
                retry.borrow_mut().insert(id);
                continue;
            }
            let (w2, retry, running) = (w.clone(), retry.clone(), running.clone());
            let name = masters.get(&id).cloned().unwrap_or_else(|| id.to_string());
            s.start_group_export(w.state.clone(), id, move |r| {
                running.borrow_mut().remove(&id);
                match r {
                    Ok(_) => w2.sync_banner.set_revealed(false),
                    Err(e) => {
                        retry.borrow_mut().insert(id);
                        w2.show_sync_error(&name, &e);
                    }
                }
            });
        }
        if s.simple_sync_enabled() {
            let w2 = w.clone();
            s.start_simple_sync_export(move |r| match r {
                Ok(()) => w2.sync_banner.set_revealed(false),
                Err(e) => w2.show_sync_error("Simple Sync", &e),
            });
        }
        glib::ControlFlow::Continue
    });
}

/// Takes over changes that the command line tool or another process saved.
fn watch_config(w: &Rc<MainWindow>) {
    let dir = with_state(&w.state, |s| {
        // The folder isn't there yet on a first start, and only a folder that exists can be watched.
        if let Err(e) = s.config_manager().ensure_config_dir() {
            tracing::warn!(%e, "could not make the settings folder");
        }
        s.config_manager().config_dir().to_path_buf()
    });
    let watcher = match rustconn_core::config::watch::ConfigWatcher::new(&dir) {
        Ok(x) => x,
        Err(e) => {
            tracing::warn!(%e, "changes made by other programs won't show until restart");
            return;
        }
    };
    let (w, retry) = (w.clone(), Cell::new(false));
    glib::timeout_add_local(Duration::from_secs(1), move || {
        if !watcher.take_changed(Duration::from_millis(700)) && !retry.get() {
            return glib::ControlFlow::Continue;
        }
        let r = w.state.try_borrow_mut().ok().map(|mut s| s.connection_manager().reload_from_disk());
        retry.set(match r {
            None => true,
            Some(Ok(o)) => {
                if !o.skipped && o.any_changed() {
                    MainWindow::reload_sidebar_preserving_state(&w.state, &w.sidebar);
                }
                o.skipped
            }
            Some(Err(e)) => {
                tracing::warn!(%e, "could not read the changed connections");
                false
            }
        });
        glib::ControlFlow::Continue
    });
}

/// Loads passwords for the secret store and unlocks Bitwarden when set up to.
fn open_secrets(w: &Rc<MainWindow>) {
    let bitwarden = with_state(&w.state, |s| {
        s.settings().secrets.preferred_backend == SecretBackendType::Bitwarden
    });
    if bitwarden {
        with_state_mut(&w.state, |s| {
            let s = &mut s.settings_mut().secrets;
            if s.bitwarden_password_encrypted.is_some() {
                s.decrypt_bitwarden_password();
            }
            if s.bitwarden_use_api_key {
                s.decrypt_bitwarden_api_credentials();
            }
        });
    }
    let jobs = with_state_mut(&w.state, |s| s.take_startup_keyring_jobs());
    if jobs.any() {
        let rx = crate::state::startup_secrets::load_in_background(jobs);
        let state = w.state.clone();
        glib::spawn_future_local(async move {
            let loaded = rx.await.unwrap_or_default();
            let failed = with_state_mut(&state, |s| {
                s.finish_startup_keyring(loaded);
                s.take_kdbx_keyring_failed()
            });
            recheck_secret_backend_on_active_window();
            if failed {
                crate::toast::show_warning_toast_with_action_on_active_window(
                    &i18n("KeePass password not loaded from keyring — re-enter it in Settings"),
                    &i18n("Settings"),
                    "win.settings",
                );
            }
        });
    }
    if !bitwarden {
        recheck_secrets(w);
        prompt_unlock_at_startup(&w.state);
        return;
    }
    let settings = with_state(&w.state, |s| s.settings().secrets.clone());
    let (tx, rx) = tokio::sync::oneshot::channel::<bool>();
    crate::secret_lock::set_unlocking(true);
    std::thread::spawn(move || {
        let _ = rustconn_core::secret::resolve_bw_cmd();
        let Ok(rt) = tokio::runtime::Runtime::new() else { return };
        let limit = Duration::from_secs(30);
        let unlocked =
            rt.block_on(async { tokio::time::timeout(limit, rustconn_core::secret::auto_unlock(&settings)).await });
        match unlocked {
            Ok(Ok(backend)) => {
                let _ = tx.send(true);
                let _ = rt.block_on(async { tokio::time::timeout(limit, backend.sync_if_due()).await });
            }
            _ => {
                let _ = tx.send(false);
            }
        }
    });
    let w = w.clone();
    glib::spawn_future_local(async move {
        let unlocked = matches!(rx.await, Ok(true));
        crate::secret_lock::set_unlocking(false);
        if unlocked {
            crate::vault_ops::forget_global_secret_misses();
        }
        recheck_secrets(&w);
        prompt_unlock_at_startup(&w.state);
    });
}

fn prompt_unlock_at_startup(state: &SharedAppState) {
    let wanted = with_state(state, |s| {
        let secrets = &s.settings().secrets;
        secrets.unlock_mode == UnlockMode::AtStartup
            && rustconn_core::secret::lock_state::can_unlock_here(secrets)
            && crate::secret_lock::state_of(secrets, s.portable_store_unlocked(), true).is_locked()
    });
    if wanted {
        crate::secret_lock::present_unlock(&crate::gtk4::Widget, state, None);
    }
}

pub fn recheck_secret_backend_on_active_window() {
    if let Some(w) = main_window() {
        glib::idle_add_local_once(move || recheck_secrets(&w));
    }
}

/// Finds out whether the default secret store works, for the sidebar button
/// and the banner.
pub fn recheck_secrets(w: &Rc<MainWindow>) {
    use crate::dialogs::settings::secrets_tab::detection::{
        LocalBackendState, backend_needs_probe, backend_readiness, detect_secret_backends,
    };
    refresh_secret_state(w);
    let Ok(secrets) = w.state.try_borrow().map(|s| s.settings().secrets.clone()) else { return };
    let backend = secrets.preferred_backend;
    let w = w.clone();
    let done = move |readiness, vault: Option<_>| {
        crate::secret_lock::record_probe(backend, &readiness, vault.as_ref());
        refresh_secret_state(&w);
        show_secret_banner(&w, backend, &readiness);
    };
    if !backend_needs_probe(backend) {
        done(backend_readiness(None, backend, &LocalBackendState::from_settings(&secrets)), None);
        return;
    }
    crate::utils::spawn_blocking_with_callback(
        move || {
            let d = detect_secret_backends(
                secrets.pass_store_dir.as_ref().map(|d| d.display().to_string()),
            );
            let local = LocalBackendState::from_settings(&secrets);
            (backend_readiness(Some(&d), backend, &local), d.bitwarden_vault.clone())
        },
        move |(readiness, vault)| done(readiness, vault),
    );
}

fn refresh_secret_state(w: &Rc<MainWindow>) {
    let Ok(s) = w.state.try_borrow() else { return };
    let secrets = &s.settings().secrets;
    let lock = crate::secret_lock::state_of(secrets, s.portable_store_unlocked(), true);
    let name = crate::vault_ops::backend_display_name(secrets.preferred_backend);
    *w.sidebar.secret_state.borrow_mut() = Some((lock, name));
    crate::ui::refresh();
}

fn show_secret_banner(
    w: &Rc<MainWindow>,
    backend: SecretBackendType,
    readiness: &crate::dialogs::settings::secrets_tab::detection::BackendReadiness,
) {
    let name = crate::vault_ops::backend_display_name(backend);
    let locked = with_state(&w.state, |s| {
        let secrets = &s.settings().secrets;
        crate::secret_lock::state_of(secrets, s.portable_store_unlocked(), true)
            .is_locked()
            .then_some(secrets.unlock_mode)
    });
    let b = &w.secret_banner;
    match locked {
        Some(UnlockMode::OnDemand | UnlockMode::AtStartup) => b.set_revealed(false),
        Some(UnlockMode::Manual) => b.show(
            i18n_f("{} is locked. Unlock it to use the saved passwords.", &[&name]),
            i18n("Unlock…"),
            Some("win.unlock-default-backend"),
        ),
        None if readiness.is_usable() => b.set_revealed(false),
        None => b.show(
            i18n_f(
                "{} is selected, but it cannot store passwords yet: {}. Open Settings, then Secrets.",
                &[&name, &readiness.label()],
            ),
            i18n("Open Settings"),
            Some("win.settings-secrets"),
        ),
    }
}

/// Asks before open sessions are cut, then quits.
pub fn request_quit() {
    if crate::app_lock::is_locked() {
        if main_window().is_some_and(|w| w.open_sessions() > 0) {
            crate::app_lock::refuse_quit();
        } else {
            quit_now();
        }
        return;
    }
    let open = main_window().map_or(0, |w| w.open_sessions());
    if open == 0 {
        quit_now();
        return;
    }
    use crate::ui::Look;
    crate::ui::alert(
        &i18n("Close RustConn?"),
        &i18n_f(
            "{} session tab(s) are open. Active connections will be disconnected.",
            &[&open.to_string()],
        ),
        vec![("cancel", i18n("Cancel"), Look::Default), ("close", i18n("Close"), Look::Destructive)],
        |r| {
            if r == "close" {
                quit_now();
            }
        },
    );
}

pub fn quit_now() {
    let Some(w) = main_window() else {
        crate::ui::quit();
        return;
    };
    crate::ui::save_geometry(&w);
    let expanded = w.sidebar.expanded.borrow().clone();
    if let Ok(mut s) = w.state.try_borrow_mut() {
        let _ = s.update_expanded_groups(expanded);
    }
    crate::window::session_restore::save_snapshot(&w.state, &w.terminal_notebook);
    crate::window::shutdown_sessions_for_exit(&w.terminal_notebook);
    crate::tray::stop();
    rustconn_core::secret::stop_serve_on_lock();
    let close_sockets = || {
        if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() {
            rt.block_on(rustconn_core::close_all_control_sockets());
        }
    };
    let evict = || {
        rustconn_core::ssh_agent::evict_own_keys();
    };
    crate::shutdown::run(
        close_sockets,
        evict,
        || {
            if let Ok(mut s) = w.state.try_borrow_mut()
                && let Err(e) = s.flush_persistence()
            {
                tracing::error!(%e, "could not save on quit");
            }
        },
        rustconn_core::crash_report::discard_this_run_reports,
        crate::shutdown::STEP_BUDGET,
    );
    crate::ui::quit();
}

/// Tells the lock handlers when the screen locks. Neither Windows nor macOS
/// tells a program without extra set-up, so they are asked.
#[cfg(not(target_os = "linux"))]
fn watch_screen_lock() {
    use rustconn_core::lock_events::{LockEvent, notify};
    std::thread::spawn(|| {
        let mut before = putter_os_sys::screen_locked();
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let now = putter_os_sys::screen_locked();
            if now == Some(true) && before != now {
                notify(LockEvent::ScreenLocked);
            }
            before = now;
        }
    });
}
