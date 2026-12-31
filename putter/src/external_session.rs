//! External viewer session registry (issue #209).
//!
//! Tracks VNC/RDP/SPICE sessions whose display is fully delegated to a separate
//! external viewer process (TigerVNC, xfreerdp, remote-viewer/virt-viewer). Such
//! sessions have no notebook tab; they are surfaced in the sidebar via a session
//! count and an external-viewer emblem, and their child processes are watched by
//! a single shared poll timer so the sidebar state clears when the viewer closes.
//!
//! This module is intentionally separate from [`crate::detached_window`], which
//! hosts RustConn's own in-process session widgets in extra windows — a
//! different concept.
//!
//! The registry keeps no direct sidebar/state coupling: the launch path injects
//! two callbacks ([`ExternalSessionCallbacks`]) that bridge into the sidebar
//! session count and the connection history.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::process::Child;
use std::rc::Rc;
use std::time::Duration;

use crate::glib;
use uuid::Uuid;

/// Drops `held` once `child` exits, for a process no registry entry watches.
///
/// GLib reaps the child and runs the drop on the main loop. If the child's PID
/// cannot be watched, the child is killed and reaped and `held` is dropped at
/// once, so a SOCKS relay among it stops and zeroes its password and a browser
/// profile is removed. That branch is unreachable on Linux and macOS, where
/// `pid_t` is `i32`; it fails closed rather than leaking.
pub fn drop_when_exits(mut child: Child, held: impl Any) {
    let Ok(pid) = i32::try_from(child.id()) else {
        let _ = child.kill();
        let _ = child.wait();
        drop(held);
        return;
    };
    let _ = pid;
    let mut held = Some(held);
    glib::timeout_add_local(Duration::from_millis(500), move || match child.try_wait() {
        Ok(None) => glib::ControlFlow::Continue,
        _ => {
            drop(held.take());
            glib::ControlFlow::Break
        }
    });
}

/// Poll interval for watching external viewer child processes.
///
/// 2000 ms mirrors the legacy per-tab RDP monitor (design R4.1): long enough to
/// stay cheap, short enough that the sidebar state clears within one cycle after
/// the viewer window is closed.
const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// A tracked external viewer session.
struct ExternalSession {
    /// The connection this session belongs to.
    connection_id: Uuid,
    /// `None` = a viewer RustConn does not own (a detaching viewer) — it cannot
    /// be killed and is never auto-closed by the poll timer (R5.7).
    child: Option<Child>,
    /// History entry recorded at launch, replayed to `record_connection_end`.
    history_entry_id: Option<Uuid>,
    /// Guards the exactly-once `on_ended` firing (defence against re-entrancy;
    /// the primary guard is removing the entry from the map).
    ended: bool,
    /// Values that must live exactly as long as the viewer, such as a browser
    /// profile directory; dropped once the child has exited (see [`ExternalSessionRegistry::hold`]).
    held: Vec<Box<dyn Any>>,
}

/// Callbacks into sidebar/state, injected at construction so the registry stays
/// free of direct sidebar/state coupling (same pattern as other coordinators).
pub struct ExternalSessionCallbacks {
    /// Fired once when a session is registered: increment session count, show
    /// the external-viewer emblem (`record_connection_start` is done at the
    /// launch site and its entry id passed into `register`).
    pub on_registered: Box<dyn Fn(Uuid /* session_id */, Uuid /* connection_id */)>,
    /// Fired exactly once when a session ends (viewer exit, Disconnect, or Stop
    /// tracking): decrement session count, clear the emblem, record history end.
    pub on_ended: Box<
        dyn Fn(
            Uuid,         /* session_id */
            Uuid,         /* connection_id */
            Option<Uuid>, /* history_entry_id */
        ),
    >,
}

/// Lightweight registry of active external viewer sessions.
///
/// A single shared 2 s poll timer watches all owned child processes; it starts
/// on the first owned registration and stops when no owned children remain.
pub struct ExternalSessionRegistry {
    sessions: Rc<RefCell<HashMap<Uuid /* session_id */, ExternalSession>>>,
    callbacks: Rc<ExternalSessionCallbacks>,
    timer_running: Rc<Cell<bool>>,
    /// The poll timer's source, so dropping the registry removes it. GLib attaches
    /// `timeout_add_local` to the global default context, and a source left there
    /// panics when another thread dispatches it (seen as a test-process abort).
    timer: RefCell<Option<glib::SourceId>>,
}

impl Drop for ExternalSessionRegistry {
    fn drop(&mut self) {
        if let Some(id) = self.timer.take() {
            id.remove();
        }
    }
}

impl ExternalSessionRegistry {
    /// Creates a new registry with the given sidebar/state callbacks.
    #[must_use]
    pub fn new(callbacks: ExternalSessionCallbacks) -> Rc<Self> {
        Rc::new(Self {
            sessions: Rc::new(RefCell::new(HashMap::new())),
            callbacks: Rc::new(callbacks),
            timer_running: Rc::new(Cell::new(false)),
            timer: RefCell::new(None),
        })
    }

    /// Registers a spawned viewer, fires `on_registered`, and ensures the poll
    /// timer runs for owned children.
    ///
    /// Pass `child: None` for a detaching viewer RustConn does not own; such a
    /// session is never killed and never auto-closed by the poll timer (R5.7).
    pub fn register(
        self: &Rc<Self>,
        session_id: Uuid,
        connection_id: Uuid,
        child: Option<Child>,
        history_entry_id: Option<Uuid>,
    ) {
        self.sessions.borrow_mut().insert(
            session_id,
            ExternalSession {
                connection_id,
                child,
                history_entry_id,
                ended: false,
                held: Vec::new(),
            },
        );
        // Fire the callback after the borrow is released (avoids BorrowMutError
        // if a callback re-enters the registry).
        (self.callbacks.on_registered)(session_id, connection_id);
        self.ensure_timer();
    }

    /// Keeps `value` alive until the session's viewer has exited.
    ///
    /// It drops when the poll timer reaps the child, after a Disconnect or at
    /// shutdown (both kill the child first). A session that is only stopped
    /// being tracked hands it to [`drop_when_exits`] with the child, so a
    /// browser that keeps running keeps its profile. Without a matching session
    /// the value drops at once.
    pub fn hold(&self, session_id: Uuid, value: impl Any) {
        if let Some(session) = self.sessions.borrow_mut().get_mut(&session_id) {
            session.held.push(Box::new(value));
        }
    }

    /// Deregisters a session and fires `on_ended`, dropping the child handle
    /// WITHOUT killing it (R5.4). Dropping [`std::process::Child`] does not kill
    /// the process, so the viewer keeps running.
    pub fn stop_tracking(&self, session_id: Uuid) {
        // Whatever the session holds belongs to a viewer that is still running.
        let handover = self
            .sessions
            .borrow_mut()
            .get_mut(&session_id)
            .filter(|session| !session.held.is_empty())
            .and_then(|session| Some((session.child.take()?, std::mem::take(&mut session.held))));
        self.finish(session_id);
        if let Some((child, held)) = handover {
            drop_when_exits(child, held);
        }
    }

    /// Terminates an owned viewer child and deregisters it (R5.2/5.3).
    ///
    /// Returns `false` without doing anything for a session RustConn does not own
    /// (`child: None`, a detaching viewer, R5.5); the session is left unchanged.
    ///
    /// This never blocks the GTK main thread: it sends the kill signal and leaves
    /// the reap to the shared poll timer. In the common case the child has already
    /// exited by the immediate [`Self::try_reap`] below, so the sidebar clears at
    /// once; otherwise the emblem clears within one poll cycle (≤2 s, R4.3).
    #[must_use]
    pub fn disconnect(self: &Rc<Self>, session_id: Uuid) -> bool {
        {
            let mut map = self.sessions.borrow_mut();
            let Some(session) = map.get_mut(&session_id) else {
                return false;
            };
            // Not owned (detaching viewer) — cannot terminate (R5.5). Leave it.
            let Some(child) = session.child.as_mut() else {
                return false;
            };
            // `kill()` is SIGKILL, and that is the decision rather than a
            // limitation of the API. This used to carry a ponytail note offering
            // "upgrade to nix::sys::signal if a SIGTERM→SIGKILL escalation is ever
            // needed", which read as an unexplored option long after it had been
            // explored: `nix` is a dependency of this crate and
            // `terminal::child_teardown` already does exactly that escalation,
            // process group and PID-reuse guard included, one module away.
            //
            // A session child gets the grace period because it may be a shell
            // running an editor with unsaved work. An external viewer is a window
            // onto a desktop that lives on the remote host and holds no local state
            // a clean exit would flush, so a SIGTERM step would delay every
            // teardown by its length and flush nothing. `embedded_rdp`'s
            // `terminate_external_process` says the same for the same reason.
            if let Err(e) = child.kill() {
                tracing::warn!(
                    %session_id,
                    error = %e,
                    "Failed to signal external viewer; reaping anyway"
                );
            }
        }

        // SIGKILL is usually reaped within a millisecond: try once (non-blocking)
        // so the sidebar clears immediately. If the child has not exited yet, the
        // shared poll timer reaps it and fires `on_ended` within one cycle.
        if self.try_reap(session_id) {
            self.finish(session_id);
        } else {
            self.ensure_timer();
        }
        true
    }

    /// Non-blocking reap of a session's owned child.
    ///
    /// Returns `true` only if the child had already exited (and was reaped by the
    /// `try_wait` here). Never blocks and never removes the session entry.
    fn try_reap(&self, session_id: Uuid) -> bool {
        let mut map = self.sessions.borrow_mut();
        match map.get_mut(&session_id).and_then(|s| s.child.as_mut()) {
            Some(child) => matches!(child.try_wait(), Ok(Some(_))),
            None => false,
        }
    }

    /// Terminates every owned viewer child and finalizes all tracked sessions.
    ///
    /// Called on application shutdown (window close / `app.quit`): owned children
    /// are SIGKILLed so they do not outlive RustConn as orphans, and `on_ended`
    /// fires exactly once per session so each open history entry is closed.
    /// Detaching viewers (`child: None`) keep running — RustConn cannot terminate
    /// them (R5.7) — but their tracking and history entry are still closed.
    ///
    /// Idempotent: a second call finds an empty registry and does nothing, so it
    /// is safe if both the `close_request` and `app.quit` paths run.
    pub fn shutdown(&self) {
        let ids: Vec<Uuid> = self.sessions.borrow().keys().copied().collect();
        for id in ids {
            // Best-effort kill of an owned child, scoped so the borrow is
            // released before `finish` (which borrows the map again). Errors are
            // ignored: the child may have already exited. We then reap it so it
            // does not linger as a zombie while the app finishes quitting — and
            // so an idempotent second shutdown (or a `close_request` path that
            // does not actually exit) stays clean. `wait` returns almost
            // immediately because SIGKILL is delivered promptly.
            {
                let mut map = self.sessions.borrow_mut();
                if let Some(child) = map.get_mut(&id).and_then(|s| s.child.as_mut()) {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
            self.finish(id);
        }
    }

    /// Returns the number of active tracked sessions (owned and detaching).
    ///
    /// Used by the close-confirmation dialog so a window holding only tabless
    /// external-viewer sessions still warns before quitting (issue #209).
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.sessions.borrow().values().filter(|s| !s.ended).count()
    }

    /// Returns whether the connection has at least one active external session.
    #[must_use]
    pub fn has_active_session(&self, connection_id: Uuid) -> bool {
        self.sessions
            .borrow()
            .values()
            .any(|s| s.connection_id == connection_id && !s.ended)
    }

    /// Returns whether the connection has an active external session whose
    /// liveness RustConn can actually verify.
    ///
    /// Only *owned* viewers qualify: their `Child` is polled by the shared timer,
    /// so the entry disappears within one cycle of the viewer exiting. A
    /// detaching viewer (`child: None`, see `DETACHING_VIEWERS`) is registered
    /// without a handle and is only ever cleared by "Stop Tracking", so its
    /// entry outlives the viewer window. Answering "yes, still running" from
    /// such an entry made the smart double-click refuse to open the connection
    /// for the rest of the session (issue #242).
    #[must_use]
    pub fn has_verifiable_active_session(&self, connection_id: Uuid) -> bool {
        self.sessions
            .borrow()
            .values()
            .any(|s| s.connection_id == connection_id && !s.ended && s.child.is_some())
    }

    /// Returns the session ids of the connection's active external sessions.
    #[must_use]
    pub fn active_session_ids(&self, connection_id: Uuid) -> Vec<Uuid> {
        self.sessions
            .borrow()
            .iter()
            .filter(|(_, s)| s.connection_id == connection_id && !s.ended)
            .map(|(id, _)| *id)
            .collect()
    }

    /// Removes a session and fires `on_ended` exactly once.
    ///
    /// Returns whether the callback fired (i.e. the session existed and had not
    /// already ended). Removal is the primary exactly-once guard; the `ended`
    /// flag defends against re-entrant firing.
    fn finish(&self, session_id: Uuid) -> bool {
        let removed = self.sessions.borrow_mut().remove(&session_id);
        match removed {
            Some(session) if !session.ended => {
                (self.callbacks.on_ended)(
                    session_id,
                    session.connection_id,
                    session.history_entry_id,
                );
                true
            }
            _ => false,
        }
    }

    /// Returns whether any tracked session still owns a live child process.
    fn has_owned_child(&self) -> bool {
        self.sessions
            .borrow()
            .values()
            .any(|s| s.child.is_some() && !s.ended)
    }

    /// Starts the shared poll timer if it is not already running and there is at
    /// least one owned child to watch (R4.6).
    fn ensure_timer(self: &Rc<Self>) {
        if self.timer_running.get() || !self.has_owned_child() {
            return;
        }
        self.timer_running.set(true);
        // A weak handle: the source must not keep the registry alive, or `Drop`
        // could never remove it.
        let this = Rc::downgrade(self);
        let id = glib::timeout_add_local(POLL_INTERVAL, move || {
            let Some(registry) = this.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let flow = registry.poll_once();
            if flow.is_break() {
                // GLib removes the source when it returns `Break`; forget the id
                // so `Drop` does not remove it a second time.
                registry.timer.borrow_mut().take();
            }
            flow
        });
        // A `poll_once` called directly (the tests do) can stop the timer without
        // GLib removing its source; remove that one before starting another.
        if let Some(stale) = self.timer.borrow_mut().replace(id) {
            stale.remove();
        }
    }

    /// One poll cycle: reap exited owned children, fire `on_ended` for each, and
    /// stop the timer when no owned children remain (R4.2/4.3/4.7).
    fn poll_once(&self) -> glib::ControlFlow {
        // Phase 1: collect exited session ids under a short borrow. try_wait needs
        // &mut Child, so borrow_mut here — but never hold the borrow across the
        // on_ended callbacks fired in phase 2.
        let exited: Vec<Uuid> = {
            let mut map = self.sessions.borrow_mut();
            map.iter_mut()
                .filter_map(|(id, session)| {
                    let child = session.child.as_mut()?;
                    match child.try_wait() {
                        Ok(Some(_status)) => Some(*id),
                        Ok(None) => None,
                        Err(e) => {
                            tracing::warn!(
                                session_id = %id,
                                error = %e,
                                "try_wait failed for external viewer; dropping tracking"
                            );
                            Some(*id)
                        }
                    }
                })
                .collect()
        };
        for id in exited {
            self.finish(id);
        }

        // Phase 2: stop once no owned children remain (detaching child: None
        // sessions do not keep the timer alive, R5.7).
        if self.has_owned_child() {
            glib::ControlFlow::Continue
        } else {
            self.timer_running.set(false);
            glib::ControlFlow::Break
        }
    }
}
