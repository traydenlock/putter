//! State of sessions that ended, and the bar that offers to reconnect.
use super::*;

/// The bar below a session that ended.
#[derive(Clone, Debug, Default)]
pub struct Banner {
    /// Set when the command itself could not start.
    pub message: Option<String>,
    pub status: Option<String>,
    pub login: Option<CloudLogin>,
    /// Enter was pressed once; the next one runs the suggested action.
    pub armed: bool,
}

const LEAVE_ALTERNATE_SCREEN: &[u8] = b"\x1b[?1049l";

fn rule_line(label: &str) -> String {
    format!("── {label} ──")
}

impl TerminalNotebook {
    pub fn prepare_for_reconnect(&self, id: Uuid) -> bool {
        if !self.is_session_disconnected(id) || self.page(id).is_none() {
            return false;
        }
        self.cancel_poll(id);
        self.remove_reconnect_banner(id);
        if let Some(t) = self.get_terminal(id) {
            if self.keep_history_on_reconnect.get() {
                t.feed(LEAVE_ALTERNATE_SCREEN);
                let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
                let line = rule_line(&i18n_f("Reconnected at {}", &[&stamp]));
                t.feed(format!("\x1b[0m\r\n\x1b[2m{line}\x1b[0m\r\n").as_bytes());
                self.kept_history_rules.borrow_mut().insert(id, line);
                self.cursor_row_base
                    .borrow_mut()
                    .insert(id, output_start::OutputStart::Row(t.cursor_position().1));
            } else {
                t.reset(true);
                self.cursor_row_base.borrow_mut().remove(&id);
                self.kept_history_rules.borrow_mut().remove(&id);
            }
        }
        self.disconnected_sessions.borrow_mut().remove(&id);
        if let Some(i) = self.session_info.borrow_mut().get_mut(&id) {
            i.reconnected_at = Some(chrono::Utc::now());
            i.title_host = None;
        }
        self.automation_sessions.borrow_mut().remove(&id);
        self.session_themes.borrow_mut().remove(&id);
        self.vte_child_pids.borrow_mut().remove(&id);
        true
    }
    pub fn register_poll_cancel(&self, key: Uuid, c: std::sync::Arc<std::sync::atomic::AtomicBool>) {
        self.poll_cancel_tokens.borrow_mut().insert(key, c);
    }
    pub fn cancel_poll(&self, key: Uuid) {
        if let Some(c) = self.poll_cancel_tokens.borrow_mut().remove(&key) {
            c.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
    pub fn record_short_lived_reconnect(&self, id: Uuid, was_reconnect: bool, lifetime: i64) -> u32 {
        let mut map = self.short_lived_reconnects.borrow_mut();
        let previous = map.get(&id).copied().unwrap_or(0);
        let streak =
            rustconn_core::connection::next_short_lived_streak(previous, was_reconnect, lifetime);
        map.insert(id, streak);
        streak
    }
    pub fn set_auto_reconnect_eligible(&self, id: Uuid, on: bool) {
        let mut set = self.auto_reconnect_eligible.borrow_mut();
        if on {
            set.insert(id);
        } else {
            set.remove(&id);
        }
    }
    pub fn is_auto_reconnect_eligible(&self, id: Uuid) -> bool {
        self.auto_reconnect_eligible.borrow().contains(&id)
    }
    pub fn mark_tab_disconnected(&self, id: Uuid) {
        self.disconnected_sessions.borrow_mut().insert(id);
        self.connecting.borrow_mut().remove(&id);
        self.clear_session_established(id);
        if let Some(p) = self.page(id) {
            p.set_loading(false);
            if self.tab_of(id).is_none_or(|t| self.selected.get() != Some(t.key)) {
                p.set_needs_attention(true);
            }
        }
        if let Some(t) = self.get_terminal(id) {
            t.feed(LEAVE_ALTERNATE_SCREEN);
            t.feed(b"\x1b[?25h\x1b[0m");
        }
        crate::ui::refresh();
    }
    pub fn mark_tab_connected(&self, id: Uuid) {
        self.disconnected_sessions.borrow_mut().remove(&id);
        crate::ui::refresh();
    }
    pub(super) fn show_start_failure(&self, id: Uuid, message: String) {
        self.banners.borrow_mut().insert(id, Banner { message: Some(message), ..Banner::default() });
    }
    pub fn show_reconnect_overlay(&self, id: Uuid) {
        let Some(info) = self.get_session_info(id) else { return };
        // Screens draw their own reconnect button.
        if matches!(info.protocol.as_str(), "rdp" | "vnc" | "spice") {
            return;
        }
        self.banners.borrow_mut().entry(id).or_default();
        crate::ui::refresh();
    }
    pub fn update_reconnect_banner_status(&self, id: Uuid, active: bool) {
        if let Some(b) = self.banners.borrow_mut().get_mut(&id) {
            if !active {
                b.status = None;
            } else if b.status.is_none() {
                b.status = Some(i18n("Auto-reconnecting…"));
            }
        }
        crate::ui::refresh();
    }
    pub fn update_reconnect_banner_attempt(&self, id: Uuid, attempt: u32, max: u32) {
        if let Some(b) = self.banners.borrow_mut().get_mut(&id) {
            b.status = Some(i18n_f(
                "Auto-reconnecting (attempt {}/{})",
                &[&attempt.to_string(), &max.to_string()],
            ));
        }
        crate::ui::refresh();
    }
    pub fn remove_reconnect_banner(&self, id: Uuid) {
        self.banners.borrow_mut().remove(&id);
        crate::ui::refresh();
    }
    pub fn offer_cloud_login(&self, id: Uuid, login: CloudLogin) {
        if let Some(b) = self.banners.borrow_mut().get_mut(&id) {
            b.login.get_or_insert(login);
        }
        crate::ui::refresh();
    }
    pub fn reconnect_now(&self, id: Uuid) {
        let Some(info) = self.get_session_info(id) else { return };
        if let Some(cb) = &*self.on_reconnect.borrow() {
            cb(id, info.connection_id);
        }
    }
    /// The button that Enter runs: signing in again when that is offered.
    pub fn run_suggested(&self, id: Uuid) {
        let login = self.banners.borrow().get(&id).and_then(|b| b.login.clone());
        match (login, self.get_session_info(id)) {
            (Some(login), Some(info)) => {
                if let Some(cb) = &*self.on_cloud_login.borrow() {
                    cb(id, info.connection_id, login);
                }
            }
            _ => self.reconnect_now(id),
        }
    }
    /// Keys on an ended session: R, Q, and Enter twice. True when used up.
    pub fn ended_session_key(&self, id: Uuid, key: &str, modified: bool) -> bool {
        if !self.is_session_disconnected(id) || !self.banners.borrow().contains_key(&id) {
            return false;
        }
        let arm = |on| {
            if let Some(b) = self.banners.borrow_mut().get_mut(&id) {
                b.armed = on;
            }
            crate::ui::refresh();
        };
        if modified {
            arm(false);
            return false;
        }
        let armed = self.banners.borrow().get(&id).is_some_and(|b| b.armed);
        match key {
            "r" => self.reconnect_now(id),
            "q" => self.close_tab(id),
            "enter" if armed => {
                arm(false);
                self.run_suggested(id);
            }
            "enter" => arm(true),
            _ => {
                arm(false);
                return false;
            }
        }
        true
    }
}
