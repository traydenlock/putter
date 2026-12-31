//! Cross-tab keystroke broadcast (issue #329).
//!
//! Split-view broadcast (see [`crate::window::navigation_actions`]) mirrors
//! keystrokes across the panes of one tab, whose state lives on a per-tab
//! [`crate::split_view::SplitViewBridge`]. A *group* broadcast spans sessions
//! that each live on their own tab, so its state cannot live on any one bridge —
//! it lives on [`GroupBroadcast`], owned by the window.
//!
//! # Model
//!
//! Membership is an **explicit per-session opt-in**, not derived from an
//! existing tab-group label. The user adds a tab to the broadcast set from the
//! tab context menu; the set is a plain `HashSet<Uuid>` of session ids. This is
//! the iTerm2 model, and it avoids the trap iTerm2 itself hit once
//! (<https://gitlab.com/gnachman/iterm2/-/issues/3671>) where a broadcast whose
//! target set was *inferred* rather than explicit silently reached sessions the
//! user did not intend.
//!
//! # Safety
//!
//! A group broadcast is inherently more dangerous than the split one: the target
//! tabs are not all visible at once, so a `rm -rf` typed once lands on hosts the
//! user cannot see. Three guards, all owned here or by the window that drives
//! this type:
//!
//! - typing only mirrors while [`GroupBroadcast::is_active`] — an explicit,
//!   persistently-bannered mode, never on by accident;
//! - every commit re-checks live membership, because the VTE `commit` handler is
//!   wired once and never removed (a tab dropped from the set keeps its handler);
//! - only terminal-backed sessions participate — an embedded RDP/VNC/SPICE
//!   viewer has no PTY to feed and is skipped by the caller.
//!
//! The persistent banner and the large-group confirmation live in the window
//! layer, not here, but they exist because of this type.

use std::cell::Cell;
use std::collections::HashSet;

use super::*;
use crate::i18n::{i18n, i18n_f};

/// Above this many members, enabling the broadcast asks for confirmation first.
///
/// A handful of hosts is the common, intended case; a mistaken toggle onto a
/// large set is where "the same command on every production box" happens. The
/// threshold is a deliberate speed bump, not a hard limit.
pub const GROUP_BROADCAST_CONFIRM_THRESHOLD: usize = 5;

thread_local! {
    /// The one re-entrancy guard every [`GroupBroadcast`] shares.
    ///
    /// The main window has one broadcast and each cluster window its own
    /// (issue #436). A session can sit in two of them at once — added to the
    /// main window's set, then moved to a cluster window — and a keystroke fed
    /// by one broadcast fires `commit` in the other. With a guard per broadcast
    /// the second would mirror the fed text back, so every character arrived
    /// twice. GTK runs on one thread, so a thread-local is the whole scope.
    static BROADCAST_BUSY: Rc<Cell<bool>> = Rc::new(Cell::new(false));
}

/// Window-owned state for cross-tab keystroke broadcast.
///
/// Cheaply cloneable: every field is an `Rc`, so the value can be cloned into
/// the per-session `commit` closures and the window actions that mutate it. All
/// clones share one set of members and one re-entrancy guard — the guard MUST be
/// shared, or each closure's own flag would let the `feed_child → commit →
/// feed_child` cascade double every character.
#[derive(Clone)]
pub struct GroupBroadcast {
    /// Session ids the user has opted into the broadcast set.
    members: Rc<RefCell<HashSet<Uuid>>>,
    /// Whether mirroring is currently on. `false` makes every wired handler a
    /// no-op regardless of membership.
    active: Rc<Cell<bool>>,
    /// Shared re-entrancy guard across all wired commit handlers, and across
    /// every `GroupBroadcast` (see `BROADCAST_BUSY`). Set while a broadcast pass
    /// feeds the other members, so their own `commit` signals do not
    /// re-broadcast.
    busy: Rc<Cell<bool>>,
    /// Sessions whose `commit` handler is already wired, for idempotency.
    wired: Rc<RefCell<HashSet<Uuid>>>,
}

impl Default for GroupBroadcast {
    fn default() -> Self {
        Self::new()
    }
}

impl GroupBroadcast {
    /// Creates an empty, inactive broadcast group.
    #[must_use]
    pub fn new() -> Self {
        Self {
            members: Rc::new(RefCell::new(HashSet::new())),
            active: Rc::new(Cell::new(false)),
            busy: BROADCAST_BUSY.with(Rc::clone),
            wired: Rc::new(RefCell::new(HashSet::new())),
        }
    }

    /// Returns whether mirroring is currently on.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active.get()
    }

    /// Sets the active flag, returning the new value.
    pub fn set_active(&self, active: bool) -> bool {
        self.active.set(active);
        active
    }

    /// Returns whether `session_id` is in the broadcast set.
    #[must_use]
    pub fn contains(&self, session_id: Uuid) -> bool {
        self.members.borrow().contains(&session_id)
    }

    /// Number of sessions in the broadcast set.
    #[must_use]
    pub fn member_count(&self) -> usize {
        self.members.borrow().len()
    }

    /// Snapshot of the current members (order unspecified).
    #[must_use]
    pub fn members(&self) -> Vec<Uuid> {
        self.members.borrow().iter().copied().collect()
    }

    /// Adds a session to the broadcast set. Returns `true` if it was newly added.
    pub fn add(&self, session_id: Uuid) -> bool {
        self.members.borrow_mut().insert(session_id)
    }

    /// Removes a session from the broadcast set. Returns `true` if it was present.
    ///
    /// Dropping below two members also turns mirroring off: a one-member (or
    /// empty) broadcast has nothing to mirror to, and leaving it "active" would
    /// keep the banner up over a set that does nothing.
    pub fn remove(&self, session_id: Uuid) -> bool {
        let removed = self.members.borrow_mut().remove(&session_id);
        if self.members.borrow().len() < 2 {
            self.active.set(false);
        }
        removed
    }

    /// Toggles membership, returning `true` if the session is now a member.
    pub fn toggle(&self, session_id: Uuid) -> bool {
        if self.contains(session_id) {
            self.remove(session_id);
            false
        } else {
            self.add(session_id)
        }
    }

    /// Forgets a closed session entirely (membership and wired record).
    ///
    /// Called from the page-closed path so a reused `Uuid` can never inherit a
    /// dead session's membership, and the wired set does not grow without bound.
    pub fn forget(&self, session_id: Uuid) {
        self.remove(session_id);
        self.wired.borrow_mut().remove(&session_id);
    }

    /// Records that a session's commit handler has been wired, returning `true`
    /// if this is the first time (so the caller should actually connect it).
    pub fn mark_wired(&self, session_id: Uuid) -> bool {
        self.wired.borrow_mut().insert(session_id)
    }

    /// Runs `pass` with the shared busy guard held, unless it is already held.
    ///
    /// Returns `false` without running `pass` when a broadcast pass is already in
    /// progress — this is the re-entrancy guard that stops fed text from
    /// re-broadcasting.
    pub fn with_busy_guard<F: FnOnce()>(&self, pass: F) -> bool {
        if self.busy.get() {
            return false;
        }
        self.busy.set(true);
        pass();
        self.busy.set(false);
        true
    }
}

/// Resolves the mirror targets for a keystroke originating in `source`.
///
/// Pure and free of GTK so the branching that decides *who receives a
/// broadcast* is unit-testable. Returns the members to feed — everyone in the
/// set except the source — but only when the broadcast is active and the source
/// is itself a member. An inactive broadcast, or input from a non-member tab,
/// resolves to no targets: a non-member tab types only into itself even while a
/// group broadcast is running elsewhere (the iTerm2 asymmetric rule).
#[must_use]
pub fn resolve_broadcast_targets(active: bool, source: Uuid, members: &[Uuid]) -> Vec<Uuid> {
    if !active || !members.contains(&source) {
        return Vec::new();
    }
    members
        .iter()
        .copied()
        .filter(|&sid| sid != source)
        .collect()
}

/// Wires a session's VTE `commit` signal into the group broadcast chain.
///
/// Idempotent: a session is wired at most once (tracked by
/// [`GroupBroadcast::mark_wired`]), so it is safe to call from every path that
/// can add a tab to the set. The handler stays connected for the session's
/// life — there is no unwire step — so it re-checks membership and the active
/// flag on every keystroke via [`resolve_broadcast_targets`], and does nothing
/// unless this session is a member of an active broadcast.
///
/// Only terminal-backed sessions are wired; an embedded RDP/VNC/SPICE viewer
/// has no PTY to mirror to and is skipped.
pub fn wire_group_broadcast_for_session(
    group: &GroupBroadcast,
    notebook: &SharedNotebook,
    sid: Uuid,
) {
    if notebook.get_terminal(sid).is_none() {
        tracing::debug!(%sid, "group broadcast: skipping non-terminal session");
        return;
    }
    if !group.mark_wired(sid) {
        return; // already wired
    }

    let group_for_cb = group.clone();
    let notebook_for_cb = notebook.clone();
    notebook.connect_commit(sid, move |text| {
        // Text RustConn sends itself (auto-login, expect answers, macros,
        // snippets) is not what the user typed and must not reach the others.
        if crate::terminal::script_recorder::in_automated_send() {
            return;
        }
        let targets =
            resolve_broadcast_targets(group_for_cb.is_active(), sid, &group_for_cb.members());
        if targets.is_empty() {
            return;
        }
        group_for_cb.with_busy_guard(|| {
            for target in targets {
                notebook_for_cb.send_text_to_session(target, text);
            }
        });
    });
}

/// How many of `sessions` belong to a production connection.
pub fn production_session_count(notebook: &SharedNotebook, sessions: &[Uuid]) -> usize {
    let Some(w) = main_window() else { return 0 };
    let Ok(state) = w.state.try_borrow() else { return 0 };
    let groups = state.list_groups_owned();
    sessions
        .iter()
        .filter_map(|sid| notebook.get_session_info(*sid))
        .filter_map(|info| state.get_connection(info.connection_id))
        .filter(|c| rustconn_core::models::effective_environment(c, &groups).is_production())
        .count()
}

/// Whether enabling a broadcast to `sessions` must ask first: more than
/// [`GROUP_BROADCAST_CONFIRM_THRESHOLD`] of them, or any production
/// one. One check for every broadcast entry point.
#[must_use]
pub fn broadcast_needs_confirmation(notebook: &SharedNotebook, sessions: &[Uuid]) -> bool {
    counts_need_confirmation(sessions.len(), production_session_count(notebook, sessions))
}

/// The decision behind [`broadcast_needs_confirmation`], on plain counts.
const fn counts_need_confirmation(sessions: usize, production: usize) -> bool {
    sessions > GROUP_BROADCAST_CONFIRM_THRESHOLD
        || rustconn_core::models::broadcast_needs_production_confirmation(production)
}

/// Whether adding a tab to a broadcast that is already live must ask first.
///
/// Only when the addition changes the answer: the set had no Production tab
/// and now has one, or it was within [`GROUP_BROADCAST_CONFIRM_THRESHOLD`] and
/// now exceeds it. A set the user already confirmed does not ask again for
/// every further tab.
const fn adding_needs_confirmation(
    sessions_before: usize,
    production_before: usize,
    production_after: usize,
) -> bool {
    let sessions_after = sessions_before + 1;
    counts_need_confirmation(sessions_after, production_after)
        && !counts_need_confirmation(sessions_before, production_before)
}

/// Asks before broadcasting to more than [`GROUP_BROADCAST_CONFIRM_THRESHOLD`]
/// sessions or to any production one; runs `on_accept` only when the
/// user enables it.
///
/// Shared by the main window's group broadcast and a cluster window's
/// broadcast (issue #436), so both ask the same question the same way.
pub fn confirm_large_group_broadcast<F>(
    window: &adw::ApplicationWindow,
    count: usize,
    production: usize,
    on_accept: F,
) where
    F: Fn() + 'static,
{
    let mut body = i18n_f(
        "Keystrokes will be sent to {} sessions at once, including tabs that are not visible. A mistyped command runs on all of them.",
        &[&count.to_string()],
    );
    if production > 0 {
        body.push_str("\n\n");
        body.push_str(&i18n_f(
            "{} of them are production sessions.",
            &[&production.to_string()],
        ));
    }
    let dialog = adw::AlertDialog::new(Some(&i18n("Broadcast to all these tabs?")), Some(&body));
    dialog.add_response("cancel", &i18n("Cancel"));
    dialog.add_response("enable", &i18n("Enable Broadcast"));
    dialog.set_response_appearance("enable", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.connect_response(None, move |_, response| {
        if response == "enable" {
            on_accept();
        }
    });
    dialog.present(Some(window));
}

