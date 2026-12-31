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
#[cfg(test)]
mod flatpak_stub;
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

fn main() {}
