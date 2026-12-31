//! Sets, changes and turns off App Lock.
use rustconn_core::config::{AppLock, ConfigManager, SavedAppLock};
use secrecy::SecretString;

/// What the dialog asks the worker to do.
pub struct Change {
    /// The lock in force and the password typed for it; `None` on first setup.
    pub current: Option<(AppLock, SecretString)>,
    pub action: Action,
}

pub enum Action {
    TurnOff,
    Save {
        /// `None` keeps the current password.
        password: Option<SecretString>,
        idle_minutes: u32,
        lock_with_screen: bool,
        encrypt: bool,
    },
}

pub enum ChangeError {
    WrongPassword,
    Failed(String),
}

impl From<rustconn_core::error::ConfigError> for ChangeError {
    fn from(e: rustconn_core::error::ConfigError) -> Self {
        Self::Failed(e.to_string())
    }
}

/// Checks the current password and writes the change. Runs Argon2id up to twice
/// and may rewrite every configuration file, so never on the GTK thread.
pub fn apply(change: Change) -> Result<Option<SavedAppLock>, ChangeError> {
    let manager = ConfigManager::new()?;
    if let Some((lock, typed)) = &change.current
        && !manager.unlock_app(lock, typed)?
    {
        return Err(ChangeError::WrongPassword);
    }
    match change.action {
        Action::TurnOff => {
            manager.remove_app_lock()?;
            Ok(None)
        }
        Action::Save {
            password,
            idle_minutes,
            lock_with_screen,
            encrypt,
        } => {
            // Neither on first setup leaves an empty password, which is refused.
            let password = password
                .or_else(|| change.current.map(|(_, typed)| typed))
                .unwrap_or_default();
            Ok(Some(manager.set_app_lock(
                &password,
                idle_minutes,
                lock_with_screen,
                encrypt,
            )?))
        }
    }
}

