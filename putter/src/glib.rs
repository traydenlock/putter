//! Main-thread scheduling helpers with the shape of the GLib calls that the
//! session logic taken from RustConn uses, backed by GPUI's foreground executor.
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::{BackgroundExecutor, ForegroundExecutor};

thread_local! {
    static EXEC: RefCell<Option<(ForegroundExecutor, BackgroundExecutor)>> = const { RefCell::new(None) };
}

/// Installs the executors. Called once on the main thread at startup.
pub fn install(fg: ForegroundExecutor, bg: BackgroundExecutor) {
    EXEC.with(|e| *e.borrow_mut() = Some((fg, bg)));
}

fn exec() -> Option<(ForegroundExecutor, BackgroundExecutor)> {
    EXEC.with(|e| e.borrow().clone())
}

/// Runs `fut` on the main thread.
pub fn spawn_future_local<F: Future<Output = ()> + 'static>(fut: F) {
    match exec() {
        Some((fg, _)) => fg.spawn(fut).detach(),
        None => tracing::warn!("main loop not ready; dropped a scheduled task"),
    }
}

/// Runs `f` on the main thread once the current event is finished.
pub fn idle_add_local_once(f: impl FnOnce() + 'static) {
    spawn_future_local(async move { f() });
}

/// Waits without blocking the main thread.
pub async fn sleep(d: Duration) {
    if let Some((_, bg)) = exec() {
        bg.timer(d).await;
    }
}

pub fn timeout_add_local_once(d: Duration, f: impl FnOnce() + 'static) -> SourceId {
    let live = Rc::new(Cell::new(true));
    let l = live.clone();
    spawn_future_local(async move {
        sleep(d).await;
        if l.replace(false) {
            f();
        }
    });
    SourceId(live)
}

/// Whether a repeating timer goes on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ControlFlow {
    Continue,
    Break,
}

impl ControlFlow {
    pub fn is_break(self) -> bool {
        self == Self::Break
    }
}

/// Handle to a scheduled callback.
#[derive(Clone, Debug)]
pub struct SourceId(Rc<Cell<bool>>);

impl SourceId {
    pub fn remove(self) {
        self.0.set(false);
    }
}

pub fn timeout_add_local(d: Duration, mut f: impl FnMut() -> ControlFlow + 'static) -> SourceId {
    let live = Rc::new(Cell::new(true));
    let l = live.clone();
    spawn_future_local(async move {
        loop {
            sleep(d).await;
            if !l.get() || f() == ControlFlow::Break {
                l.set(false);
                break;
            }
        }
    });
    SourceId(live)
}

/// Resolves to `Err(())` when `fut` takes longer than `d`.
pub async fn future_with_timeout<T>(d: Duration, fut: impl Future<Output = T>) -> Result<T, ()> {
    use futures::future::{Either, select};
    let fut = std::pin::pin!(fut);
    let timer = std::pin::pin!(sleep(d));
    match select(fut, timer).await {
        Either::Left((v, _)) => Ok(v),
        Either::Right(_) => Err(()),
    }
}

/// A handle with the shape of a weak reference to a window handle. The handles
/// it is used for are either empty or cheap shared state.
#[derive(Clone, Default)]
pub struct WeakRef<T>(pub T);
impl<T: Clone> WeakRef<T> {
    pub fn upgrade(&self) -> Option<T> {
        Some(self.0.clone())
    }
}
pub use crate::vte4::SignalHandlerId;

/// Escapes text for places that would read it as markup. GPUI shows plain text.
pub fn markup_escape_text(s: &str) -> String {
    s.to_string()
}
