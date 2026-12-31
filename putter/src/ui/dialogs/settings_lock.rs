//! The App Lock row of the Secrets page and its dialog.
use rustconn_core::config::{AppLock, SavedAppLock};
use secrecy::SecretString;

use super::super::parts::Job;
use crate::dialogs::settings::app_lock_change::{Action, Change, ChangeError, apply};
use crate::gtk4::Widget;
use crate::i18n::{i18n, i18n_f};
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};

pub fn row(f: &mut Form) {
    let (sub, label) = if crate::app_lock::config().is_some() {
        ("A password is needed to start and to unlock RustConn", "Change…")
    } else {
        ("Ask for a password before RustConn can be used", "Set Up…")
    };
    let mut hit = false;
    f.group("", "", |f| hit = f.row_button("App Lock", sub, label));
    if hit {
        let lock = crate::app_lock::config();
        crate::ui::open(LockDialog {
            current: String::new(),
            new: String::new(),
            confirm: String::new(),
            idle: lock.as_ref().map_or(0, |l| l.idle_minutes),
            screen: lock.as_ref().is_some_and(|l| l.lock_with_screen),
            encrypt: lock.as_ref().is_some_and(AppLock::encrypts),
            lock,
            error: String::new(),
            job: Job::default(),
            turning_off: false,
        });
    }
}
struct LockDialog {
    lock: Option<AppLock>,
    current: String,
    new: String,
    confirm: String,
    idle: u32,
    screen: bool,
    encrypt: bool,
    error: String,
    job: Job<Result<Option<SavedAppLock>, ChangeError>>,
    turning_off: bool,
}
impl LockDialog {
    fn start(&mut self, off: bool) {
        let current = match &self.lock {
            None => None,
            Some(_) if self.current.is_empty() => {
                self.error = i18n("Enter the current password");
                return;
            }
            Some(l) => Some((l.clone(), SecretString::from(self.current.clone()))),
        };
        if !off {
            if self.new.is_empty() && current.is_none() {
                self.error = i18n("Enter a new password");
                return;
            }
            if !self.new.is_empty() && self.new.chars().count() < AppLock::MIN_PASSWORD_CHARS {
                self.error = i18n_f("Use at least {} characters", &[&AppLock::MIN_PASSWORD_CHARS.to_string()]);
                return;
            }
            if self.new != self.confirm {
                self.error = i18n("The passwords do not match");
                return;
            }
        }
        let action = if off {
            Action::TurnOff
        } else {
            Action::Save {
                password: (!self.new.is_empty()).then(|| SecretString::from(self.new.clone())),
                idle_minutes: self.idle,
                lock_with_screen: self.screen,
                encrypt: self.encrypt,
            }
        };
        self.error.clear();
        self.turning_off = off;
        self.job.start(move || apply(Change { current, action }));
    }
}
impl Dialog for LockDialog {
    fn size(&self) -> (f32, f32) {
        (480., 0.)
    }
    fn can_close(&mut self) -> bool {
        !self.job.busy
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("App Lock"));
        match self.job.done() {
            None => {}
            Some(Ok(saved)) => {
                let was_encrypted = self.lock.as_ref().is_some_and(AppLock::encrypts);
                let (lock, unfinished) = saved.map_or((None, None), |s| (Some(s.lock), s.unfinished));
                let encrypts = lock.as_ref().is_some_and(AppLock::encrypts);
                crate::app_lock::set_config(lock);
                if let Some(e) = unfinished {
                    crate::alert::show_error(
                        &Widget,
                        &i18n("Some Files Are Not Encrypted Yet"),
                        &i18n_f("App Lock is on. RustConn tries these files again the next time it is unlocked. The first problem was: {}", &[&e.to_string()]),
                    );
                } else if encrypts && !was_encrypted {
                    crate::alert::show_alert(
                        &Widget,
                        &i18n("Make a Settings Backup Now"),
                        &i18n("The key to the encrypted files is in app_lock.toml, and a settings backup keeps a copy of it. Make one with Backup Settings in Settings > Interface, and keep it away from this computer."),
                    );
                }
                f.close = true;
                return;
            }
            Some(Err(ChangeError::WrongPassword)) => self.error = i18n("Incorrect password"),
            Some(Err(ChangeError::Failed(e))) => {
                self.error = i18n_f("Could not save the App Lock settings: {}", &[&e]);
            }
        }
        let busy = self.job.busy;
        f.cancel_button();
        let label = if busy && !self.turning_off { "Saving…" } else { "Save" };
        let mut save = f.header_end(label, !busy);
        let mut off = false;
        f.enabled(!busy, |f| {
            if !self.error.is_empty() {
                f.status(&self.error, true);
            }
            let mut about = i18n("A forgotten password cannot be recovered. App Lock protects the RustConn windows and rustconn-cli, but not external viewers.");
            if self.lock.is_some() {
                about.push(' ');
                about.push_str(&i18n("Leave the new password empty to keep the current one."));
                if self.lock.as_ref().is_some_and(AppLock::encrypts) {
                    about.push(' ');
                    about.push_str(&i18n("A new password does not change the key of the files. If the old password has leaked, turn encryption off and on again."));
                }
            }
            f.group("", &about, |f| {
                if self.lock.is_some() {
                    f.password("Current password", &mut self.current);
                }
                f.password("New password", &mut self.new);
                save |= f.password_enter("Confirm new password", &mut self.confirm);
            });
            f.group("", "", |f| {
                f.number("Lock after inactivity", "Minutes without input in RustConn; 0 never locks", &mut self.idle, (0, 1440), 1);
                f.switch("Lock with the screen", "Also when the computer suspends", &mut self.screen);
                f.switch("Encrypt connections and settings", "The files on disk can only be read with the password. If you forget it, your connections are lost.", &mut self.encrypt);
            });
            if self.lock.is_some() {
                let label = if busy && self.turning_off { "Turning Off…" } else { "Turn Off App Lock" };
                off = f.button(label, Look::Destructive);
            }
        });
        if save && !busy {
            self.start(false);
        } else if off && !busy {
            self.start(true);
        }
    }
}
