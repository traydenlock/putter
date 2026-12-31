//! Putter: a connection manager with a GPUI front end, based on RustConn.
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
mod glib;
mod gtk4;
mod i18n;
mod launch;
mod monitor_mode;
mod monitoring;
mod screen;
mod script_runner;
mod secret_lock;
mod session;
mod sftp_linux;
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
use std::io::{BufRead, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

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

fn socket_path() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty())?;
    Some(Path::new(&dir).join(format!("{APP_ID}.sock")))
}

/// Hands the arguments to a running instance. True when there is one.
fn hand_over(path: &Path, args: &[OsString]) -> bool {
    let Ok(mut s) = UnixStream::connect(path) else { return false };
    let args: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let cwd = std::env::current_dir().ok();
    let token = std::env::var("XDG_ACTIVATION_TOKEN").ok();
    let Ok(line) = serde_json::to_string(&(args, cwd, token)) else { return false };
    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(3)));
    if writeln!(s, "{line}").is_err() {
        return false;
    }
    let mut answer = String::new();
    std::io::BufReader::new(s).read_line(&mut answer).is_ok_and(|_| answer.trim() == "ok")
}

/// Takes the arguments of later starts.
fn listen(path: &Path) -> Option<async_channel::Receiver<(Vec<launch::LaunchRequest>, Option<String>)>> {
    let _ = std::fs::remove_file(path);
    let l = UnixListener::bind(path)
        .inspect_err(|e| tracing::warn!(%e, "later starts can't be handed to this one"))
        .ok()?;
    let (tx, rx) = async_channel::unbounded();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let mut line = String::new();
            if std::io::BufReader::new(&s).read_line(&mut line).is_err() {
                continue;
            }
            type Sent = (Vec<String>, Option<PathBuf>, Option<String>);
            let Ok((args, cwd, token)) = serde_json::from_str::<Sent>(&line) else { continue };
            let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
            let requests = match launch::parse(&args, cwd.as_deref()) {
                Ok(launch::Invocation::Open(r)) => r,
                _ => vec![],
            };
            let _ = writeln!(&s, "ok");
            if tx.send_blocking((requests, token)).is_err() {
                break;
            }
        }
    });
    Some(rx)
}

fn main() {
    let args: Vec<OsString> = std::env::args_os().collect();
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
    let socket = socket_path().filter(|_| !own);
    if socket.as_deref().is_some_and(|p| hand_over(p, &args)) {
        return;
    }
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
    let later = socket.as_deref().and_then(listen);
    launch::add_pending(requests);
    ui::schemes::load();
    ui::schemes::read_desktop();
    ui::schemes::read_accent();
    run(later);
    if let Some(p) = socket {
        let _ = std::fs::remove_file(p);
    }
}

fn start_logging() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("warn,putter=info,rustconn_core=info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).try_init();
}

fn run(later: Option<async_channel::Receiver<(Vec<launch::LaunchRequest>, Option<String>)>>) {
    use gpui_kit::*;
    gpui_kit::application().with_assets(ui::style::Assets).run(move |cx: &mut App| {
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
            glib::spawn_future_local(async move {
                while let Ok((requests, token)) = rx.recv().await {
                    ui::show_window(token);
                    launch::add_pending(requests);
                    if !app_lock::is_locked() {
                        app::open_pending_launches();
                    }
                }
            });
        }
    });
}
