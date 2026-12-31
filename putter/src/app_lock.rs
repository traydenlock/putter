//! App Lock: a password that hides the window and drops cached passwords. The
//! main view draws the lock page while `is_locked`.
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Once;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rustconn_core::config::{AppLock, ConfigManager};
use secrecy::SecretString;

use crate::glib;
use crate::i18n::{i18n, i18n_f};

thread_local! {
    static CONFIG: RefCell<Option<AppLock>> = const { RefCell::new(None) };
    static LOCKED: Cell<bool> = const { Cell::new(false) };
    static MESSAGE: RefCell<Option<String>> = const { RefCell::new(None) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static START: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    static LAST_INPUT: Cell<Instant> = Cell::new(Instant::now());
    static IDLE_TIMER: RefCell<Option<glib::SourceId>> = const { RefCell::new(None) };
    static FAILURES: Cell<u32> = const { Cell::new(0) };
    static ON_LOCK: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
}
static LOCK_WITH_SCREEN: AtomicBool = AtomicBool::new(false);
static SUBSCRIBED: Once = Once::new();

/// Wait after a wrong password, so that guessing is slow.
fn retry_delay(failures: u32) -> Duration {
    Duration::from_secs(match failures {
        0 => 0,
        1 => 1,
        2 => 2,
        _ => 4,
    })
}

pub fn on_lock(f: impl Fn() + 'static) {
    ON_LOCK.set(Some(Rc::new(f)));
}
pub fn is_locked() -> bool {
    LOCKED.get()
}
pub fn config() -> Option<AppLock> {
    CONFIG.with_borrow(Clone::clone)
}
pub fn message() -> Option<String> {
    MESSAGE.with_borrow(Clone::clone)
}
pub fn is_busy() -> bool {
    BUSY.get()
}
pub fn note_input() {
    LAST_INPUT.set(Instant::now());
}

/// Runs `start` now, or after the password when App Lock is on.
pub fn guard_startup(start: impl FnOnce() + 'static) {
    let loaded = match ConfigManager::new() {
        Ok(m) => m.load_app_lock(),
        Err(_) => Ok(None),
    };
    match loaded {
        Ok(None) => {
            start();
            return;
        }
        Ok(Some(lock)) => CONFIG.set(Some(lock)),
        Err(e) => {
            BUSY.set(true);
            MESSAGE.set(Some(i18n_f("The App Lock settings cannot be read: {}", &[&e.to_string()])));
        }
    }
    START.set(Some(Box::new(start)));
    LOCKED.set(true);
    crate::ui::refresh();
}

pub fn set_config(lock: Option<AppLock>) {
    CONFIG.set(lock);
    sync();
}

fn sync() {
    let with_screen = config().is_some_and(|c| c.lock_with_screen);
    LOCK_WITH_SCREEN.store(with_screen, Ordering::Relaxed);
    if with_screen {
        SUBSCRIBED.call_once(|| {
            let (tx, rx) = async_channel::unbounded::<std::sync::mpsc::Sender<()>>();
            rustconn_core::lock_events::subscribe(move |_| {
                if LOCK_WITH_SCREEN.load(Ordering::Relaxed) {
                    let (done, locked) = std::sync::mpsc::channel();
                    let _ = tx.try_send(done);
                    let _ = locked.recv_timeout(Duration::from_secs(1));
                }
            });
            glib::spawn_future_local(async move {
                while let Ok(done) = rx.recv().await {
                    lock();
                    let _ = done.send(());
                }
            });
        });
    }
    LAST_INPUT.set(Instant::now());
    restart_idle_timer();
}

fn restart_idle_timer() {
    if let Some(t) = IDLE_TIMER.take() {
        t.remove();
    }
    let minutes = CONFIG.with_borrow(|c| c.as_ref().map_or(0, |c| c.idle_minutes));
    if minutes == 0 || is_locked() {
        return;
    }
    let left =
        Duration::from_secs(u64::from(minutes) * 60).saturating_sub(LAST_INPUT.get().elapsed());
    if left.is_zero() {
        lock();
        return;
    }
    IDLE_TIMER.set(Some(glib::timeout_add_local_once(left, || {
        IDLE_TIMER.set(None);
        restart_idle_timer();
    })));
}

pub fn lock() {
    if is_locked() || config().is_none() {
        return;
    }
    LOCKED.set(true);
    MESSAGE.set(None);
    std::thread::spawn(rustconn_core::ssh_agent::evict_own_keys);
    if let Some(f) = ON_LOCK.with_borrow(Clone::clone) {
        f();
    }
    rustconn_core::secret::stop_serve_on_lock();
    crate::ui::refresh();
}

/// Says on the lock page why the app can't quit now.
pub fn refuse_quit() {
    MESSAGE.set(Some(i18n("Sessions are open. Unlock RustConn to quit.")));
    crate::ui::refresh();
    crate::app::present_main_window();
}

pub fn report_refused_save() {
    thread_local!(static REPORTED: Cell<bool> = const { Cell::new(false) });
    if is_locked() || !rustconn_core::config::take_refused_save() || REPORTED.replace(true) {
        return;
    }
    crate::alert::show_error(
        &crate::gtk4::Widget,
        &i18n("Changes Are Not Being Saved"),
        &i18n("The configuration files were encrypted after this RustConn started. Restart RustConn and enter the App Lock password. Changes made until then are lost."),
    );
}

pub fn check_password(typed: String) {
    let Some(lock) = config().filter(|_| !typed.is_empty() && !BUSY.get()) else { return };
    BUSY.set(true);
    MESSAGE.set(None);
    crate::ui::refresh();
    let password = SecretString::from(typed);
    crate::utils::spawn_blocking_with_callback(
        move || {
            ConfigManager::new()
                .and_then(|m| m.unlock_app(&lock, &password))
                .map_err(|e| e.to_string())
        },
        |r| match r {
            Ok(true) => unlock(),
            other => {
                MESSAGE.set(Some(if other.is_ok() {
                    FAILURES.set(FAILURES.get().saturating_add(1));
                    i18n("Incorrect password")
                } else {
                    i18n("Verification failed")
                }));
                glib::timeout_add_local_once(retry_delay(FAILURES.get()), || {
                    BUSY.set(false);
                    crate::ui::refresh();
                });
            }
        },
    );
}

fn unlock() {
    BUSY.set(false);
    LOCKED.set(false);
    FAILURES.set(0);
    if let Some(start) = START.take() {
        start();
    }
    sync();
    crate::ui::refresh();
    crate::app::open_pending_launches();
}
