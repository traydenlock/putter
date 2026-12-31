//! Toasts: short messages at the bottom of the window, with an optional button.
use crate::gtk4::Window;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastType {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Clone)]
pub struct Toast {
    pub id: u64,
    pub message: String,
    pub kind: ToastType,
    pub action: Option<(String, Rc<dyn Fn()>)>,
}

pub fn show(message: &str, kind: ToastType, action: Option<(String, Rc<dyn Fn()>)>) {
    let message = message.to_string();
    if kind == ToastType::Error {
        tracing::warn!(%message, "error shown to the user");
    }
    crate::ui::post(move |view, _, cx| view.push_toast(message, kind, action, cx));
}
pub fn show_toast_on_window(_: &Window, message: &str, t: ToastType) {
    show(message, t, None);
}
pub fn show_error_toast_on_active_window(m: &str) {
    show(m, ToastType::Error, None);
}
pub fn show_warning_toast_on_active_window(m: &str) {
    show(m, ToastType::Warning, None);
}
pub fn show_info_toast_on_active_window(m: &str) {
    show(m, ToastType::Info, None);
}
pub fn show_info(m: &str) {
    show(m, ToastType::Info, None);
}
pub fn show_error(m: &str) {
    show(m, ToastType::Error, None);
}
pub fn show_success(m: &str) {
    show(m, ToastType::Success, None);
}
/// A toast whose button runs a named window action, such as `win.settings`.
pub fn show_warning_toast_with_action_on_active_window(m: &str, label: &str, action: &str) {
    let action = action.to_string();
    show(
        m,
        ToastType::Warning,
        Some((label.to_string(), Rc::new(move || crate::ui::run_action(&action)))),
    );
}
pub fn show_toast_with_action_on_window(_: &Window, m: &str, label: &str, action: &str) {
    show_warning_toast_with_action_on_active_window(m, label, action);
}
fn show_undo(m: &str, action: String) {
    show(
        m,
        ToastType::Info,
        Some((crate::i18n::i18n("Undo"), Rc::new(move || crate::ui::run_action(&action)))),
    );
}
/// `target` names the deleted item, as `win.undo-delete` reads it.
pub fn show_undo_toast_on_window(_: &Window, m: &str, target: &str) {
    show_undo(m, format!("undo-delete::{target}"));
}
pub fn show_undo_many_toast_on_window(_: &Window, m: &str, target: &str) {
    show_undo(m, format!("undo-delete-many::{target}"));
}
pub fn show_missing_cli_toast(_: &Window, m: &str) {
    show_warning_toast_with_action_on_active_window(
        m,
        &crate::i18n::i18n("Components"),
        "win.flatpak-components",
    );
}

/// The toast area of the main window.
pub struct ToastOverlay;
impl ToastOverlay {
    pub fn show_toast(&self, m: &str) {
        show(m, ToastType::Info, None);
    }
    pub fn show_success(&self, m: &str) {
        show(m, ToastType::Success, None);
    }
    pub fn show_warning(&self, m: &str) {
        show(m, ToastType::Warning, None);
    }
    pub fn show_error(&self, m: &str) {
        show(m, ToastType::Error, None);
    }
    pub fn show_toast_with_type(&self, m: &str, t: ToastType) {
        show(m, t, None);
    }
}
