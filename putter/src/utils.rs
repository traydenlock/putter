//! Background-thread helpers for the main thread.
pub fn extract_variables(template: &str) -> Vec<String> {
    rustconn_core::variables::extract_variable_names(template)
}

/// Scale of the display that shows the window, in percent.
pub fn active_display_scale_percent() -> u16 {
    crate::ui::scale_percent()
}

/// Runs `operation` on a thread of its own, then `callback` on the main thread.
pub fn spawn_blocking_with_callback<T, F, C>(operation: F, callback: C)
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
    C: FnOnce(T) + 'static,
{
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            operation,
        )));
    });
    crate::glib::spawn_future_local(async move {
        if let Ok(Ok(result)) = rx.await {
            callback(result);
        } else {
            crate::toast::show_error_toast_on_active_window(&crate::i18n::i18n(
                "An internal error interrupted the operation",
            ));
        }
        crate::ui::refresh();
    });
}

/// Like [`spawn_blocking_with_callback`], but gives up waiting after `timeout`.
pub fn spawn_blocking_with_timeout<T, F, C>(operation: F, timeout: std::time::Duration, callback: C)
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
    C: FnOnce(Option<T>) + 'static,
{
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(operation());
    });
    crate::glib::spawn_future_local(async move {
        callback(match crate::glib::future_with_timeout(timeout, rx).await {
            Ok(Ok(v)) => Some(v),
            _ => None,
        });
        crate::ui::refresh();
    });
}

/// Converts a progress ratio to a 0.0-1.0 fraction
///
/// Used for GTK progress bars which expect a fraction.
///
/// # Arguments
///
/// * `current` - Current progress value
/// * `total` - Total value (must be > 0)
///
/// # Returns
///
/// Fraction as f64 clamped to 0.0-1.0 range.
///
/// # Safety Justification
///
/// The `cast_precision_loss` warning is suppressed because precision loss
/// is acceptable for progress display purposes.
#[must_use]
pub fn progress_fraction(current: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    (current as f64 / total as f64).clamp(0.0, 1.0)
}

/// A desktop notification, for events while the window is in the background.
pub fn notify_desktop(text: &str) {
    let text = text.to_string();
    std::thread::spawn(move || {
        let _ = std::process::Command::new("notify-send")
            .args(["--app-name=Putter", "--icon=dev.putter.Putter", "--", &text])
            .status();
    });
}
