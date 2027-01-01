//! Putter: a connection manager with a GPUI front end, based on RustConn.
// A release build opens no console window of its own.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
// The session logic keeps the signatures it has in RustConn.
#![allow(dead_code, unused_imports, unused_variables)]
mod accel;
mod activity_coordinator;
mod adw;
mod alert;
mod app;
mod app_lock;
mod async_utils;
mod audio;
mod automation;
mod command_macros;
mod dialogs;
mod embedded;
mod embedded_rdp;
mod embedded_vnc_types;
mod environment_ui;
mod external_session;
#[cfg(not(target_os = "linux"))]
mod gettextrs;
mod glib;
mod gtk4;
mod i18n;
mod instance;
mod launch;
mod monitor_mode;
mod monitoring;
mod screen;
mod script_runner;
mod secret_lock;
mod session;
#[cfg(target_os = "linux")]
mod sftp_linux;
#[cfg(not(target_os = "linux"))]
mod sftp_opener;
mod shutdown;
mod sidebar;
mod split_view;
mod startup_config;
mod state;
mod terminal;
mod toast;
mod tray;
mod ui;
mod utils;
mod vault_miss_cache;
mod vault_ops;
mod vte4;
mod web_zoom;
mod window;

use std::ffi::OsString;

/// The desktop's name for the application. Also the base name of its desktop
/// file and icon.
pub const APP_ID: &str = "dev.putter.Putter";

const USAGE: &str = "Usage: putter [OPTIONS] [FILE.rdp|FILE.vv|URL]...

Options:
  --shell               Open a local shell on startup
  --connect <NAME|UUID> Connect to a saved connection
  --quick-connect       Open the Quick Connect dialog
  --minimized           Start with the window minimised
  --config-dir <DIR>    Use DIR as the configuration directory (also RUSTCONN_CONFIG_DIR)
  -h, --help            Print this help message
  -V, --version         Print version

Arguments:
  FILE.rdp              Open and connect from an .rdp file
  FILE.vv               Open and connect from a virt-viewer .vv file
  URL                   Open a telnet://, vnc:// or rdp:// link in Quick Connect

If Putter is already running, these open in its window, except with --config-dir,
which starts a separate instance on its own directory. Only the configuration
moves: credential stores, the machine key and recordings are shared.";

/// Windows has no `HOME`, and gives a windowed program no console. Both must be
/// seen to before anything else runs.
#[cfg(windows)]
fn prepare_windows(args: &[OsString]) {
    if std::env::var_os("HOME").is_none()
        && let Ok(home) = std::env::var("USERPROFILE")
    {
        rustconn_env_sys::set_startup_var("HOME", &home);
    }
    rustconn_env_sys::seal_env();
    if args.len() > 1 {
        putter_os_sys::attach_parent_console();
    }
}

fn main() {
    let args: Vec<OsString> = std::env::args_os().collect();
    #[cfg(windows)]
    prepare_windows(&args);
    let cwd = std::env::current_dir().ok();
    if let Ok(Some(dir)) = launch::config_dir_arg(&args, cwd.as_deref()) {
        rustconn_core::config::set_config_dir_override(dir);
    }
    let gettext = i18n::init();
    i18n::apply_language_from_config();
    let checked = match launch::parse(&args, cwd.as_deref()) {
        Ok(launch::Invocation::Help) => {
            println!("{USAGE}");
            return;
        }
        Ok(launch::Invocation::Version) => {
            println!("Putter {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Ok(launch::Invocation::Open(r)) => launch::check_files(&r).map(|()| r),
        Err(e) => Err(e),
    };
    let requests = match checked {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::exit(1);
        }
    };
    // Another configuration directory gets an instance of its own.
    let own = rustconn_core::config::config_dir_override().is_some();
    let address = instance::address().filter(|_| !own);
    if address.as_deref().is_some_and(|p| instance::hand_over(p, &args)) {
        return;
    }
    #[cfg(windows)]
    putter_os_sys::use_hidden_console();
    start_logging();
    if let Err(e) = gettext {
        tracing::warn!(%e, "no translations; the interface stays English");
    }
    rustconn_core::crash_report::install_panic_hook();
    rustconn_core::sftp::start_ssh_agent_in_background();
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Putter: failed to start async runtime: {e}");
            std::process::exit(2);
        }
    };
    let _guard = runtime.enter();
    let later = address.as_deref().and_then(instance::listen);
    launch::add_pending(requests);
    ui::schemes::load();
    ui::schemes::read_desktop();
    ui::schemes::read_accent();
    run(later);
    #[cfg(unix)]
    if let Some(p) = address {
        let _ = std::fs::remove_file(p);
    }
}

fn start_logging() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("warn,putter=info,rustconn_core=info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).try_init();
}

fn run(later: Option<instance::Later>) {
    use gpui_kit::*;
    let app = gpui_kit::application().with_assets(ui::style::Assets);
    #[cfg(target_os = "macos")]
    let opened = opened_by_macos(&app);
    app.run(move |cx: &mut App| {
        gpui_kit::init(cx);
        glib::install(cx.foreground_executor().clone(), cx.background_executor().clone());
        ui::apply_color_scheme(match startup_config::read_ui_string("color_scheme").as_deref() {
            Some("light") => rustconn_core::config::ColorScheme::Light,
            Some("dark") => rustconn_core::config::ColorScheme::Dark,
            _ => rustconn_core::config::ColorScheme::System,
        });
        let ui = rustconn_core::config::ConfigManager::new()
            .and_then(|m| m.load_settings())
            .map(|s| {
                accel::install(&s.keybindings);
                s.ui
            })
            .unwrap_or_default();
        let (w, h) = match (ui.remember_window_geometry, ui.window_width, ui.window_height) {
            (true, Some(w), Some(h)) if w > 0 && h > 0 => (w as f32, h as f32),
            _ => (1200., 800.),
        };
        let maximized = ui.remember_window_geometry && ui.window_maximized;
        ui::open_window(size(px(w.max(400.)), px(h.max(294.))), maximized, cx, || {
            app_lock::guard_startup(|| match app::start() {
                Ok(w) => ui::post(move |v, window, cx| v.install(w, window, cx)),
                Err(e) => alert::show_error(&gtk4::Widget, &i18n::i18n("Initialization Error"), &e),
            });
        });
        if let Some(rx) = later {
            glib::spawn_future_local(open_later(rx));
        }
        #[cfg(target_os = "macos")]
        glib::spawn_future_local(open_later(opened));
    });
}

async fn open_later(rx: instance::Later) {
    while let Ok((requests, token)) = rx.recv().await {
        ui::show_window(token);
        launch::add_pending(requests);
        if !app_lock::is_locked() {
            app::open_pending_launches();
        }
    }
}

/// The files and links that macOS passes to the running app, and clicks on its
/// icon in the Dock.
#[cfg(target_os = "macos")]
fn opened_by_macos(app: &gpui_kit::Application) -> instance::Later {
    let (tx, rx) = async_channel::unbounded();
    let clicked = tx.clone();
    app.on_open_urls(move |urls| {
        let args: Vec<OsString> = std::iter::once("putter".to_string()).chain(urls).map(Into::into).collect();
        if let Ok(launch::Invocation::Open(requests)) = launch::parse(&args, None) {
            let _ = tx.try_send((requests, None));
        }
    });
    app.on_reopen(move |_| {
        let _ = clicked.try_send((vec![], None));
    });
    rx
}
