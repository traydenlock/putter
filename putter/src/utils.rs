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

/// Options for a new file that the user alone may read. On Windows the user's
/// own temporary folder, where such files go, sees to that.
#[must_use]
pub fn private_file_options() -> std::fs::OpenOptions {
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

/// A desktop notification, for events while the window is in the background.
pub fn notify_desktop(text: &str) {
    let text = text.to_string();
    std::thread::spawn(move || {
        if let Err(e) = notification(&text).status() {
            tracing::debug!(%e, "no desktop notification");
        }
    });
}

#[cfg(target_os = "linux")]
fn notification(text: &str) -> std::process::Command {
    let mut cmd = std::process::Command::new("notify-send");
    cmd.args(["--app-name=Putter", "--icon=dev.putter.Putter", "--", text]);
    cmd
}

#[cfg(target_os = "macos")]
fn notification(text: &str) -> std::process::Command {
    let mut cmd = std::process::Command::new("osascript");
    for line in [
        "on run argv",
        "display notification (item 1 of argv) with title \"Putter\"",
        "end run",
    ] {
        cmd.args(["-e", line]);
    }
    cmd.args(["--", text]);
    cmd
}

/// Windows shows a notification only for a name that it knows, so the script
/// registers the name for this user first.
#[cfg(windows)]
fn notification(text: &str) -> std::process::Command {
    const SCRIPT: &str = "$ErrorActionPreference = 'Stop'
$id = 'dev.putter.Putter'
$key = \"HKCU:\\Software\\Classes\\AppUserModelId\\$id\"
if (-not (Test-Path $key)) { New-Item $key -Force | Out-Null }
Set-ItemProperty $key DisplayName 'Putter'
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
$xml = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText01)
$xml.GetElementsByTagName('text').Item(0).AppendChild($xml.CreateTextNode($env:PUTTER_NOTIFICATION)) | Out-Null
$toast = [Windows.UI.Notifications.ToastNotification]::new($xml)
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($id).Show($toast)";
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("PUTTER_NOTIFICATION", text);
    cmd
}

#[cfg(all(test, not(target_os = "linux")))]
mod notification_tests {
    use std::prelude::v1::test;

    #[test]
    fn the_system_takes_a_notification() {
        let out = super::notification("It's a \"test\" & more").output().expect("start");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
}
