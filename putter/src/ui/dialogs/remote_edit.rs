//! Edits a file of the other computer in the local text editor.
use std::cell::RefCell;
use std::sync::Arc;

use rustconn_core::models::Connection;
use rustconn_core::remote_editor::{RemoteEditor, RemoteEditorError, RemoteTarget, SaveOutcome};
use uuid::Uuid;

use super::{ask_text, fail, read, win, write};
use crate::i18n::{i18n, i18n_f};
use crate::toast::{self, ToastType};
use crate::ui::{Look, alert};
use crate::utils::spawn_blocking_with_callback;

type Editor = Arc<RemoteEditor>;
thread_local! {
    /// Copies whose upload failed and that were kept: dropping one deletes it.
    static KEPT: RefCell<Vec<Editor>> = const { RefCell::new(Vec::new()) };
}

fn block_on_worker<F: std::future::Future>(future: F) -> Result<F::Output, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map(|rt| rt.block_on(future))
        .map_err(|e| e.to_string())
}
fn flatten<T>(result: Result<Result<T, RemoteEditorError>, String>) -> Result<T, String> {
    result.and_then(|r| r.map_err(|e| e.to_string()))
}

pub fn open_session(id: Uuid) {
    let session = win().and_then(|w| w.terminal_notebook.get_session_info(id));
    let Some(session) = session else {
        toast::show(&i18n("Select an SSH terminal before editing a remote file"), ToastType::Warning, None);
        return;
    };
    open_connection(session.connection_id);
}
pub fn open_connection(id: Uuid) {
    let Some(connection) = write(|s| s.connection_manager().get_connection(id).cloned()).flatten() else {
        fail("Remote file editor", &i18n("Connection not found"));
        return;
    };
    ask_text(
        i18n("Edit remote file"),
        i18n("The file is downloaded to a temporary copy and uploaded when you choose Upload."),
        i18n("Edit"),
        "",
        |t| if t.is_empty() { Err(String::new()) } else { Ok(()) },
        move |path| download(&connection, path),
    );
}
fn download(connection: &Connection, path: String) {
    let target = read(|s| {
        RemoteTarget::from_connection(
            connection,
            &s.list_connections_owned(),
            &s.list_groups_owned(),
            &s.settings().network,
            s.settings().ssh_agent_socket.as_deref(),
        )
    });
    let target = match target {
        Some(Ok(t)) => t,
        Some(Err(e)) => return fail("Could not open the remote file", &e.to_string()),
        None => return,
    };
    toast::show(&i18n("Downloading…"), ToastType::Info, None);
    spawn_blocking_with_callback(
        move || block_on_worker(RemoteEditor::open(target, &path)),
        |result| match flatten(result) {
            Ok(editor) => {
                let editor = Arc::new(editor);
                open_in_text_editor(&editor);
                ask_upload(editor);
            }
            Err(e) => fail("Could not open the remote file", &e),
        },
    );
}
/// The desktop's editor for plain text, or whatever it opens this file with.
fn open_in_text_editor(editor: &Editor) {
    let path = editor.local_path().to_path_buf();
    std::thread::spawn(move || {
        if !cfg!(target_os = "linux") {
            let (program, arg) = if cfg!(windows) { ("notepad.exe", None) } else { ("open", Some("-t")) };
            if let Err(e) = std::process::Command::new(program).args(arg).arg(&path).status() {
                tracing::warn!(%e, "no text editor could be started");
            }
            return;
        }
        let app = std::process::Command::new("xdg-mime")
            .args(["query", "default", "text/plain"])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|n| !n.is_empty());
        if let Some(app) = app {
            let started = std::process::Command::new("gtk-launch").arg(&app).arg(&path).status();
            if started.is_ok_and(|s| s.success()) {
                return;
            }
        }
        if let Err(e) = std::process::Command::new("xdg-open").arg(&path).status() {
            tracing::warn!(%e, "no text editor could be started");
        }
    });
}
fn ask_upload(editor: Editor) {
    alert(
        &i18n("Remote file opened"),
        &i18n_f(
            "Editing {}. Press Upload when the file is saved.",
            &[&editor.local_path().display().to_string()],
        ),
        vec![
            ("cancel", i18n("Cancel"), Look::Default),
            ("upload", i18n("Upload"), Look::Suggested),
        ],
        move |r| {
            if r == "upload" {
                upload(editor);
            }
        },
    );
}
fn upload(editor: Editor) {
    toast::show(&i18n("Uploading…"), ToastType::Info, None);
    let worker = editor.clone();
    spawn_blocking_with_callback(
        move || block_on_worker(worker.save()),
        move |result| match flatten(result) {
            Ok(SaveOutcome::Unchanged) => toast::show(&i18n("The file was not changed"), ToastType::Info, None),
            Ok(SaveOutcome::Uploaded) => super::ok("Remote file uploaded"),
            Err(e) => upload_failed(editor, e),
        },
    );
}
fn upload_failed(editor: Editor, reason: String) {
    let path = editor.local_path().display().to_string();
    alert(
        &i18n("Could not upload the remote file"),
        &format!("{reason}\n\n{}", i18n_f("Your edited copy is kept at {}.", &[&path])),
        vec![
            ("keep", i18n("Close"), Look::Default),
            ("discard", i18n("Discard"), Look::Destructive),
            ("copy", i18n("Save a Copy…"), Look::Default),
            ("retry", i18n("Retry"), Look::Suggested),
        ],
        move |r| match r {
            "retry" => upload(editor),
            "copy" => save_copy(editor, reason),
            "discard" => {}
            _ => {
                toast::show(&i18n_f("Edited copy kept at {}", &[&path]), ToastType::Warning, None);
                KEPT.with(|k| k.borrow_mut().push(editor));
            }
        },
    );
}
fn save_copy(editor: Editor, reason: String) {
    let name = editor.local_path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // Asked again underneath the file dialog, so that cancelling it loses nothing.
    upload_failed(editor.clone(), reason);
    crate::ui::choose_new_path(&name, move |dest| {
        let to = dest.clone();
        spawn_blocking_with_callback(
            move || editor.save_copy(&to),
            move |result| match result {
                Ok(()) => toast::show_success(&i18n_f("Copy saved to {}", &[&dest.display().to_string()])),
                Err(e) => fail("Could not save the copy", &e.to_string()),
            },
        );
    });
}
