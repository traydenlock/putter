//! Titles, groups, notices and pins of sessions.
use super::*;

/// Tab icon of a protocol, as a symbolic icon name.
pub fn protocol_icon(protocol: &str) -> &'static str {
    rustconn_core::protocol::get_protocol_icon_by_name(protocol)
}

impl TerminalNotebook {
    pub(super) fn connection_icon_for(&self, connection: Uuid) -> String {
        self.icon_provider.borrow().as_ref().map(|f| f(connection)).unwrap_or_default()
    }
    pub(super) fn retitle(&self, id: Uuid) {
        let (Some(page), Some(info)) = (self.page(id), self.get_session_info(id)) else { return };
        let (_, head) = {
            let title = page.title();
            let (rest, head) = leading_marker_run(&title, &all_title_markers());
            (rest.to_string(), head)
        };
        page.set_title(&format!("{head}{}", tab_title(&info.name, info.tab_group.as_deref())));
        let mut tip = info.name.clone();
        if let Some(h) = info.host.as_deref().filter(|h| !h.is_empty()) {
            tip = format!("{tip}\n{h}");
        }
        if let Some(g) = &info.tab_group {
            tip = format!("{tip}\n{}", i18n_f("Group: {}", &[g]));
        }
        page.set_tooltip(&tip);
    }
    pub fn set_tab_group(&self, id: Uuid, group: &str) {
        if let Some(i) = self.session_info.borrow_mut().get_mut(&id) {
            i.tab_group = Some(group.to_string()).filter(|g| !g.is_empty());
        }
        self.retitle(id);
    }
    pub fn get_tab_group(&self, id: Uuid) -> Option<String> {
        self.session_info.borrow().get(&id).and_then(|i| i.tab_group.clone())
    }
    pub fn tab_groups(&self) -> Vec<String> {
        let mut v: Vec<String> =
            self.session_info.borrow().values().filter_map(|i| i.tab_group.clone()).collect();
        v.sort();
        v.dedup();
        v
    }
    /// Names a tab. A `custom` label stays when the connection is renamed.
    pub fn set_session_label(&self, id: Uuid, label: &str, custom: bool) {
        if let Some(i) = self.session_info.borrow_mut().get_mut(&id) {
            i.name = label.to_string();
            i.custom_label = custom;
        }
        self.retitle(id);
    }
    pub fn set_session_caption(&self, id: Uuid, caption: &str) {
        if let Some(i) = self.session_info.borrow_mut().get_mut(&id) {
            i.name = caption.to_string();
            i.custom_label = true;
        }
        self.retitle(id);
    }
    pub fn rename_connection_sessions(&self, connection: Uuid, name: &str) {
        let ids: Vec<Uuid> = self
            .session_info
            .borrow_mut()
            .values_mut()
            .filter(|i| i.connection_id == connection && !i.custom_label)
            .map(|i| {
                i.name = name.to_string();
                i.id
            })
            .collect();
        for id in ids {
            if let Some(p) = self.page(id) {
                p.set_icon(&self.connection_icon_for(connection));
            }
            self.retitle(id);
        }
    }
    fn mark(&self, id: Uuid, marker: &str, on: bool) {
        if let Some(p) = self.page(id) {
            p.set_title(&with_title_marker(&p.title(), marker, on, &all_title_markers()));
        }
    }
    pub fn set_broadcast_member_marker(&self, id: Uuid, on: bool) {
        self.mark(id, BROADCAST_TITLE_MARKER, on);
    }
    pub fn set_shared_marker(&self, id: Uuid, on: bool) {
        self.mark(id, SHARED_TITLE_MARKER, on);
    }
    pub fn set_view_only_marker(&self, id: Uuid, on: bool) {
        self.mark(id, VIEW_ONLY_TITLE_MARKER, on);
    }
    pub fn set_tab_notification(&self, id: Uuid, icon: &str, tooltip: &str) {
        if let Some(p) = self.page(id) {
            *p.0.notice.borrow_mut() = Some((icon.to_string(), tooltip.to_string()));
            crate::ui::refresh();
        }
    }
    pub fn clear_tab_notification(&self, id: Uuid) {
        if let Some(p) = self.page(id) {
            p.0.notice.borrow_mut().take();
            p.set_needs_attention(false);
        }
    }
    pub fn is_session_pinned(&self, id: Uuid) -> bool {
        self.page(id).is_some_and(|p| p.is_pinned())
    }
    pub fn set_session_pinned(&self, id: Uuid, on: bool) {
        if let Some(p) = self.page(id) {
            p.set_pinned(on);
        }
        // Pinned tabs stand first, in their order.
        self.tabs.borrow_mut().sort_by_key(|t| !self.tab_pinned(t));
    }
    pub fn tab_pinned(&self, tab: &Tab) -> bool {
        tab.sessions().iter().any(|s| self.is_session_pinned(*s))
    }
}
