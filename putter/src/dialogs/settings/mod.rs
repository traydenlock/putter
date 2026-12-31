//! What the settings pages check and detect.
use crate::i18n::i18n;
use rustconn_core::sftp::SocketPathValidation;

pub mod app_lock_change;
pub mod clients;
pub mod secrets_tab {
    pub mod detection;
    pub mod keyring;
    pub mod logic;
}

/// Why an ssh-agent socket path will not work, in words for the user.
/// `None` for an empty or valid path.
#[must_use]
pub fn socket_validation_message(validation: SocketPathValidation) -> Option<String> {
    match validation {
        SocketPathValidation::Empty | SocketPathValidation::Valid => None,
        SocketPathValidation::NotAbsolute => Some(i18n(
            "The path must be absolute (for example /run/user/1000/ssh-agent.sock) or start with ~/.",
        )),
        SocketPathValidation::NotFound if rustconn_core::flatpak::is_flatpak() => Some(i18n(
            "Nothing exists at this path. In Flatpak the app only sees paths it has access to, such as the runtime directory.",
        )),
        SocketPathValidation::NotFound => Some(i18n(
            "Nothing exists at this path. Check that the agent is running and the path is correct.",
        )),
        SocketPathValidation::NotSocket => Some(i18n("This path exists but it is not a socket.")),
        SocketPathValidation::NotOwned => Some(i18n("This socket belongs to another user.")),
    }
}
