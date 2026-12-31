//! The search bar over a terminal.
use std::cell::RefCell;

use gpui_kit::component::input::Input;
use gpui_kit::*;
use rustconn_core::CompiledHighlightRules;
use rustconn_core::models::HighlightRule;
use uuid::Uuid;

use super::win;
use crate::i18n::i18n;
use crate::ui::form::{Form, Mem};
use crate::ui::style::{R_CONTROL, check_view, icon, pal, tip};
use crate::ui::{MainView, flat_button, post};
use crate::vte4::Terminal;

thread_local! {
    /// The bar as drawn, until its session takes it.
    static DRAWN: RefCell<Option<(Uuid, AnyElement)>> = const { RefCell::new(None) };
}
/// The bar, if it belongs to this session.
pub fn shown(session: Uuid) -> Option<AnyElement> {
    DRAWN.with(|d| {
        let mut d = d.borrow_mut();
        if d.as_ref().is_some_and(|x| x.0 == session) { d.take().map(|x| x.1) } else { None }
    })
}

pub struct Bar {
    session: Uuid,
    terminal: Terminal,
    mem: Mem,
    query: String,
    case: bool,
    regex: bool,
    all: bool,
    label: &'static str,
    field: Option<FocusHandle>,
    fresh: bool,
}
impl Bar {
    pub fn focused(&self, window: &Window) -> bool {
        self.field.as_ref().is_some_and(|f| f.is_focused(window))
    }
    fn pattern(&self) -> String {
        let body = if self.regex { self.query.clone() } else { regex::escape(&self.query) };
        if self.case { body } else { format!("(?i){body}") }
    }
    fn mark(&self, on: bool) {
        let rules = on.then(|| {
            let mut rule = HighlightRule::new("search".to_string(), self.pattern());
            rule.background_color = Some("#f6d32d".to_string());
            CompiledHighlightRules::compile_with_options(&[rule], &[], false)
        });
        *self.terminal.0.search_all.borrow_mut() = rules;
    }
    fn search(&mut self) {
        if self.query.is_empty() {
            self.label = "Enter text to search";
            self.mark(false);
            self.terminal.set_search(None);
            return;
        }
        if self.terminal.set_search(Some(&self.pattern())) {
            self.mark(self.all);
            self.label = if self.terminal.search_step(false) { "Found matches" } else { "No matches found" };
        } else {
            self.mark(false);
            self.label = if self.regex { "Invalid regex pattern" } else { "Search error" };
        }
    }
    fn end(&self) {
        self.mark(false);
        self.terminal.set_search(None);
    }
    fn draw(&mut self, window: &mut Window, cx: &mut Context<MainView>) -> (AnyElement, bool) {
        let p = pal();
        let mut mem = std::mem::take(&mut self.mem);
        let (_, (element, focus), close) = Form::run(window, cx, &mut mem, |f| {
            let id = f.id("query");
            let (state, typed) = f.input(id, &mut self.query, &i18n("Search text…"), false);
            let enter = f.submitted(id);
            let mut again = typed;
            let mut button = |f: &mut Form, key: &'static str, name: &str, hint: &str| {
                let id = f.id(key);
                let b = flat_button((key, id), name).tooltip(tip(i18n(hint))).on_click(f.on_click(id));
                (f.clicked(id), b)
            };
            let (up, up_b) = button(f, "up", "chevron-up", "Previous match");
            let (down, down_b) = button(f, "down", "chevron-down", "Next match");
            let (x, x_b) = button(f, "x", "x", "Close");
            f.close = x;
            let mut checks = vec![];
            for (i, (t, on)) in
                [("Case sensitive", &mut self.case), ("Regex", &mut self.regex), ("Highlight All", &mut self.all)]
                    .into_iter()
                    .enumerate()
            {
                let id = f.id(("check", i));
                if f.clicked(id) {
                    *on = !*on;
                    again = true;
                }
                checks.push(
                    div()
                        .id(("find-check", i))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .cursor_pointer()
                        .child(check_view(*on))
                        .child(i18n(t))
                        .on_click(f.on_click(id)),
                );
            }
            if again {
                self.search();
            }
            if up {
                self.terminal.search_step(false);
            }
            if down || enter {
                self.terminal.search_step(true);
            }
            let field = state.read(f.cx).focus_handle(f.cx);
            let e = div()
                .flex()
                .flex_none()
                .flex_col()
                .gap(px(6.))
                .p(px(6.))
                .bg(p.header)
                .border_b_1()
                .border_color(p.line)
                .occlude()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .items_center()
                                .h(px(34.))
                                .px(px(10.))
                                .gap(px(8.))
                                .rounded(R_CONTROL)
                                .bg(p.button)
                                .child(icon("search", 16., p.dim))
                                .child(Input::new(&state).appearance(false).cleanable(true).w_full().px(px(0.))),
                        )
                        .child(up_b)
                        .child(down_b)
                        .child(x_b),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(16.))
                        .px(px(6.))
                        .children(checks)
                        .child(div().text_color(p.dim).child(i18n(self.label))),
                )
                .into_any_element();
            (e, field)
        });
        self.mem = mem;
        if std::mem::take(&mut self.fresh) {
            focus.focus(window, cx);
        }
        self.field = Some(focus);
        (element, close)
    }
}

impl MainView {
    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(b) = self.find.take() {
            b.end();
            self.focus_session(window, cx);
        }
    }
    /// A key press while the search field has the keyboard.
    pub(crate) fn find_key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> Option<bool> {
        let b = self.find.as_mut()?;
        if k.key == "escape" {
            self.close_find(window, cx);
            return Some(true);
        }
        if k.key == "enter" && k.modifiers.shift {
            b.terminal.search_step(false);
            cx.notify();
            return Some(true);
        }
        let m = &k.modifiers;
        if !m.control && !m.alt && !m.platform || k.key.len() == 1 && m.control && "acvxz".contains(&k.key) {
            return Some(false);
        }
        None
    }
    pub(crate) fn draw_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        DRAWN.with(|d| d.borrow_mut().take());
        let Some(mut b) = self.find.take() else { return };
        let nb = win().map(|w| w.terminal_notebook.clone());
        if nb.is_none_or(|nb| nb.get_terminal(b.session).is_none()) {
            return;
        }
        let (e, close) = b.draw(window, cx);
        self.find = Some(b);
        if close {
            self.close_find(window, cx);
        } else if let Some(b) = &self.find {
            DRAWN.with(|d| *d.borrow_mut() = Some((b.session, e)));
        }
    }
}

/// Opens the search bar over the terminal in use.
pub fn open() {
    post(|v, window, cx| {
        let Some(nb) = win().map(|w| w.terminal_notebook.clone()) else { return };
        let Some(session) = nb.get_active_session_id() else { return };
        let Some(terminal) = nb.get_terminal(session) else { return };
        if let Some(b) = v.find.as_mut().filter(|b| b.session == session) {
            b.fresh = true;
        } else {
            if let Some(b) = v.find.take() {
                b.end();
            }
            v.find = Some(Bar {
                session,
                terminal,
                mem: Mem::default(),
                query: String::new(),
                case: false,
                regex: false,
                all: true,
                label: "Enter text to search",
                field: None,
                fresh: true,
            });
        }
        let _ = window;
        cx.notify();
    });
}
