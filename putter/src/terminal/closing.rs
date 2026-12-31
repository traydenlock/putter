//! Closing tabs, with a question when that would end something.
use uuid::Uuid;

use super::{LOCAL_SHELL_PROTOCOL, TerminalNotebook};
use crate::adw::{AlertDialog, ResponseAppearance};
use crate::i18n::{i18n, i18n_f};

const MAX_NAMES_SHOWN: usize = 3;

/// Why closing a session asks first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseAsk {
    Connected,
    RunningTask(Option<String>),
}

fn names_text(names: &[String]) -> String {
    let list = names.iter().take(MAX_NAMES_SHOWN).map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", ");
    match names.len().saturating_sub(MAX_NAMES_SHOWN) {
        0 => list,
        rest => i18n_f("{} and {} more", &[&list, &rest.to_string()]),
    }
}

/// Heading, text and button of the question before one session is closed.
pub fn close_texts(ask: &CloseAsk, name: &str) -> (String, String, String) {
    let (h, b) = match ask {
        CloseAsk::RunningTask(Some(c)) => (
            i18n("Close Terminal With a Running Task?"),
            i18n_f("'{}' is still running '{}'. Closing this tab ends it.", &[name, c]),
        ),
        CloseAsk::RunningTask(None) => (
            i18n("Close Terminal With a Running Task?"),
            i18n_f("'{}' is still running a task. Closing this tab ends it.", &[name]),
        ),
        CloseAsk::Connected => (
            i18n("Close Connected Tab?"),
            i18n_f("'{}' is connected. Closing this tab ends the session.", &[name]),
        ),
    };
    (h, b, i18n("Close Tab"))
}

impl TerminalNotebook {
    fn session_name(&self, id: Uuid) -> String {
        self.get_session_info(id).map(|i| i.name).unwrap_or_default()
    }
    pub fn close_ask(&self, id: Uuid) -> Option<CloseAsk> {
        let ask = crate::window::main_window()
            .and_then(|w| w.state.try_borrow().ok().map(|s| s.settings().ui.confirm_close_connected_tab))
            .unwrap_or(true);
        if !ask || self.is_session_disconnected(id) {
            return None;
        }
        let local = self.get_session_info(id).is_some_and(|i| i.protocol == LOCAL_SHELL_PROTOCOL);
        if local {
            return self.has_foreground_job(id).then(|| {
                let command = self
                    .pty_relays
                    .borrow()
                    .get(&id)
                    .and_then(super::pty_relay::PtyRelay::foreground_pgrp)
                    .and_then(|p| std::fs::read_to_string(format!("/proc/{p}/comm")).ok())
                    .map(|c| c.trim().to_string())
                    .filter(|c| !c.is_empty());
                CloseAsk::RunningTask(command)
            });
        }
        self.is_session_established(id).then_some(CloseAsk::Connected)
    }

    /// Closes tabs as the user asked for it.
    pub fn request_close(self: &std::rc::Rc<Self>, keys: Vec<u64>) {
        let mut splits = vec![];
        let (mut connected, mut running) = (vec![], vec![]);
        for t in keys.iter().filter_map(|k| self.tab(*k)) {
            let s = t.sessions();
            if s.len() > 1 {
                splits.push((t.key, s));
                continue;
            }
            for id in s {
                match self.close_ask(id) {
                    Some(CloseAsk::Connected) => connected.push(id),
                    Some(CloseAsk::RunningTask(_)) => running.push(id),
                    None => {}
                }
            }
        }
        let nb = self.clone();
        let close = move || {
            for k in &keys {
                nb.close_whole_tab(*k);
            }
        };
        if splits.is_empty() && connected.is_empty() && running.is_empty() {
            close();
            return;
        }
        let names = |ids: &[Uuid]| names_text(&ids.iter().map(|i| self.session_name(*i)).collect::<Vec<_>>());
        let single = splits.len() + connected.len() + running.len() == 1;
        let guests: Vec<Uuid> = splits.iter().flat_map(|s| s.1[1..].iter().copied()).collect();
        let (heading, body, accept) = if single && let Some((_, s)) = splits.first() {
            (
                i18n("Close Split Tab?"),
                i18n_f(
                    "This tab belongs to '{}'. Its split view also shows {}.\n\nRemove Split keeps every session open in its own tab. Close All Sessions disconnects all of them.",
                    &[&self.session_name(s[0]), &names(&guests)],
                ),
                i18n("Close All Sessions"),
            )
        } else if single {
            let id = connected.first().or(running.first()).copied().unwrap_or_default();
            let name = self.session_name(id);
            close_texts(&self.close_ask(id).unwrap_or(CloseAsk::Connected), &name)
        } else {
            let mut notes = vec![];
            if !connected.is_empty() {
                notes.push(i18n_f(
                    "These tabs have a live connection: {}. Closing them ends their sessions.",
                    &[&names(&connected)],
                ));
            }
            if !running.is_empty() {
                notes.push(i18n_f(
                    "These terminals are still running a task: {}. Closing them ends it.",
                    &[&names(&running)],
                ));
            }
            if !splits.is_empty() {
                notes.push(i18n_f(
                    "Some of these tabs hold a split view. Closing them also disconnects the other sessions shown there: {}.",
                    &[&names(&guests)],
                ));
            }
            let h = if !splits.is_empty() {
                "Close Tabs With Split Views?"
            } else if connected.is_empty() {
                "Close Terminals With Running Tasks?"
            } else {
                "Close Connected Tabs?"
            };
            (i18n(h), notes.join("\n\n"), i18n("Close All Sessions"))
        };
        let d = AlertDialog::new(Some(&heading), Some(&body));
        d.add_response("cancel", &i18n("Cancel"));
        if single && !splits.is_empty() {
            d.add_response("unsplit", &i18n("Remove Split"));
        }
        d.add_response("close", &accept);
        d.set_response_appearance("close", ResponseAppearance::Destructive);
        d.set_default_response(Some("cancel"));
        d.set_close_response("cancel");
        let nb = self.clone();
        let split = splits.first().map(|s| s.0);
        d.connect_response(None, move |_, r| match r {
            "close" => close(),
            "unsplit" => {
                if let Some(t) = split.and_then(|k| nb.tab(k)) {
                    nb.unsplit(&t);
                }
            }
            _ => {}
        });
        d.present(None::<&()>);
    }
    /// Gives every session of a split a tab of its own.
    pub fn unsplit(&self, t: &std::rc::Rc<super::Tab>) {
        while t.is_split() {
            let super::TabKind::Panes(n) = &t.kind else { break };
            let last = n.borrow().leaves().last().map(|l| l.0);
            let Some(p) = last else { break };
            self.close_pane(t, p);
        }
    }
}
