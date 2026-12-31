//! The read-only TFTP server.
use std::cell::{Cell, RefCell};
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use rustconn_core::transfer::priv_bind::{self, PrivBindError, TFTP_PORT};
use rustconn_core::transfer::tftp::{TftpError, TftpServer};

use super::dialogs::fail;
use super::form::{Dialog, Form};
use super::share::{Access, access_choices, pick_access, runtime};
use super::{Look, alert};
use crate::glib;
use crate::i18n::{i18n, i18n_f};
use crate::utils::spawn_blocking_with_callback;

thread_local! {
    static ACTIVE: RefCell<Option<TftpServer>> = const { RefCell::new(None) };
    static LATEST: Cell<u64> = const { Cell::new(0) };
}

pub fn is_running() -> bool {
    ACTIVE.with(|a| a.borrow().is_some())
}
pub fn stop() {
    if let Some(s) = ACTIVE.with(|a| a.borrow_mut().take()) {
        stop_server(s);
        crate::toast::show_success(&i18n("TFTP server stopped"));
    }
}
fn stop_server(server: TftpServer) {
    match runtime() {
        Ok(rt) => {
            rt.spawn(server.stop());
        }
        Err(e) => tracing::warn!(%e, "tftp: no runtime to stop the server"),
    }
}

pub fn start() {
    let pick = LATEST.with(|l| {
        l.set(l.get() + 1);
        l.get()
    });
    super::choose_paths(true, false, move |paths| {
        let Some(path) = paths.into_iter().next() else { return };
        let checked = path.clone();
        spawn_blocking_with_callback(
            move || is_sensitive_folder(&checked),
            move |sensitive| {
                if LATEST.with(Cell::get) != pick {
                    return;
                }
                if sensitive {
                    confirm_sensitive(path);
                } else {
                    choose_bind(path);
                }
            },
        );
    });
}
fn is_sensitive_folder(path: &Path) -> bool {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let is_home = dirs::home_dir()
        .and_then(|home| home.canonicalize().ok())
        .is_some_and(|home| home == canonical);
    is_home || canonical.join(".ssh").exists() || canonical.components().any(|c| c.as_os_str() == ".ssh")
}
fn confirm_sensitive(root: PathBuf) {
    alert(
        &i18n("Share this folder?"),
        &i18n_f(
            "{} is your home folder or holds your SSH keys. Anyone who can reach the server could read private files in it. Choose a folder that has only the files you want to share.",
            &[&root.display().to_string()],
        ),
        vec![
            ("cancel", i18n("Cancel"), Look::Default),
            ("share", i18n("Share Anyway"), Look::Destructive),
        ],
        move |r| {
            if r == "share" {
                choose_bind(root);
            }
        },
    );
}

struct Bind {
    root: PathBuf,
    access: Vec<(String, Access)>,
    at: usize,
    port: usize,
}
impl Dialog for Bind {
    fn size(&self) -> (f32, f32) {
        (480., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.alert = true;
        f.title(i18n("TFTP server"));
        f.text(i18n_f(
            "Serve {} read-only. Choose the port and the interface a device will reach.",
            &[&self.root.display().to_string()],
        ));
        f.group("", "", |f| {
            pick_access(f, "Bind loopback or the interface a device connects to.", &mut self.at, &self.access);
            f.combo(
                "Port",
                "Port 69 is the standard; Linux, macOS and FreeBSD require elevated rights for it.",
                &mut self.port,
                &[i18n("6969 — unprivileged"), i18n("69 — standard TFTP (needs privileges)")],
            );
        });
        if f.footer_button("Cancel", Look::Default, true) || f.wants_close() {
            f.close = true;
        }
        if f.footer_button("Start Server", Look::Suggested, true) {
            f.close = true;
            let port = if self.port == 1 { TFTP_PORT } else { 6969 };
            let bind = match self.access[self.at].1 {
                Access::Interface(ip) => SocketAddr::new(ip, port),
                _ => SocketAddr::from(([127, 0, 0, 1], port)),
            };
            start_server(self.root.clone(), bind);
        }
    }
}
fn choose_bind(root: PathBuf) {
    super::open(Bind { root, access: access_choices(false), at: 0, port: 0 });
}
fn start_server(root: PathBuf, bind: SocketAddr) {
    match runtime() {
        Ok(rt) => finish_start(rt.spawn(TftpServer::start(bind, root.clone())), bind, Some(root)),
        Err(e) => fail("Could not start TFTP server", &e),
    }
}
fn finish_start(
    started: tokio::task::JoinHandle<Result<TftpServer, TftpError>>,
    bind: SocketAddr,
    root: Option<PathBuf>,
) {
    glib::spawn_future_local(async move {
        match started.await {
            Ok(Ok(server)) => {
                let address = server.local_addr().to_string();
                if let Some(old) = ACTIVE.with(|a| a.borrow_mut().replace(server)) {
                    stop_server(old);
                }
                show_running(address);
            }
            Ok(Err(TftpError::Bind(e)))
                if e.kind() == ErrorKind::PermissionDenied && bind.port() == TFTP_PORT && root.is_some() =>
            {
                if let Some(root) = root {
                    offer_elevated(root, bind);
                }
            }
            Ok(Err(e)) => fail("Could not start TFTP server", &bind_error(&e, bind.port())),
            Err(e) => fail("Could not start TFTP server", &e.to_string()),
        }
    });
}
fn offer_elevated(root: PathBuf, bind: SocketAddr) {
    alert(
        &i18n("Port 69 needs administrator rights"),
        &i18n("RustConn can ask for administrator rights once to open port 69. Only the port is opened with those rights; files are still served with your own permissions."),
        vec![
            ("cancel", i18n("Cancel"), Look::Default),
            ("elevate", i18n("Start with Administrator Rights"), Look::Suggested),
        ],
        move |r| {
            if r == "elevate" {
                start_elevated(root, bind);
            }
        },
    );
}
fn start_elevated(root: PathBuf, bind: SocketAddr) {
    if let Err(e) = priv_bind::check_helper() {
        return fail("Could not open port 69", &elevated_error(&e));
    }
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return fail("Could not open port 69", &e),
    };
    // The running server may hold the port that is asked for.
    let stopped = ACTIVE.with(|a| a.borrow_mut().take()).map(|s| rt.spawn(s.stop()));
    glib::spawn_future_local(async move {
        if let Some(s) = stopped {
            let _ = s.await;
        }
        spawn_blocking_with_callback(
            move || priv_bind::request_bound_socket(bind),
            move |result| match result {
                Ok(socket) => finish_start(rt.spawn(TftpServer::start_bound(socket, root)), bind, None),
                Err(e) => fail("Could not open port 69", &elevated_error(&e)),
            },
        );
    });
}
fn elevated_error(error: &PrivBindError) -> String {
    match error {
        PrivBindError::Denied => i18n("Administrator rights were not granted. Approve the prompt, or choose port 6969."),
        PrivBindError::Timeout => i18n("The administrator prompt did not answer in time. Try again or choose port 6969."),
        PrivBindError::Unavailable => i18n("No administrator prompt is available here. Choose port 6969 or start RustConn with the needed rights."),
        PrivBindError::HelperMissing => i18n("The rustconn-cli helper is missing from this installation. Reinstall RustConn, or choose port 6969."),
        PrivBindError::HelperUntrusted => i18n("Administrator rights are only offered for a system-wide RustConn installation (for example a distribution package). Choose port 6969 or install RustConn system-wide."),
        other => i18n_f("The administrator helper failed: {}", &[&other.to_string()]),
    }
}
fn bind_error(error: &TftpError, port: u16) -> String {
    if port == TFTP_PORT
        && let TftpError::Bind(e) = error
        && e.kind() == ErrorKind::PermissionDenied
    {
        return i18n("Port 69 needs elevated rights. Start RustConn as root/administrator, grant CAP_NET_BIND_SERVICE on Linux, or choose port 6969.");
    }
    error.to_string()
}
fn show_running(address: String) {
    alert(
        &i18n("TFTP server running"),
        &i18n_f("Read-only TFTP is listening on {} for the chosen folder.", &[&address]),
        vec![
            ("close", i18n("Close"), Look::Default),
            ("copy", i18n("Copy Address"), Look::Default),
            ("stop", i18n("Stop Server"), Look::Destructive),
        ],
        move |r| match r {
            "copy" => super::copy_text(address),
            "stop" => stop(),
            _ => {}
        },
    );
}
