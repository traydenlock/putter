//! Windows that show sessions outside the main window: one session each, or a
//! group of them as tabs or side by side.
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use uuid::Uuid;

use super::center::{Press, remote_of, session_view};
use super::form::text_button;
use super::remote::Remote;
use super::sidebar::connection_icon;
use super::style::{R_CARD, R_CONTROL, R_DIALOG, fade, icon, pal, tip};
use super::{Look, drag_area, flat_button, post, resize_edges, round_button, run_action, term, with_accel};
use crate::glib;
use crate::i18n::{i18n, i18n_f};
use crate::terminal::{CloseAsk, LOCAL_SHELL_PROTOCOL};
use crate::toast::{self, ToastType};
use crate::vte4::Terminal;
use crate::window::group_broadcast::{
    GroupBroadcast, broadcast_needs_confirmation, production_session_count, wire_group_broadcast_for_session,
};
use crate::window::main_window;

type View = WeakEntity<SessionWindow>;
thread_local! {
    static OPEN: RefCell<HashMap<Uuid, (View, AnyWindowHandle)>> = RefCell::new(HashMap::new());
    static IN_USE: Cell<bool> = const { Cell::new(false) };
    /// Connections whose next session belongs in one of these windows.
    static EXPECTED: RefCell<HashMap<Uuid, (Uuid, Instant)>> = RefCell::new(HashMap::new());
}
/// Whether the user is working in one of these windows.
pub fn active() -> bool {
    IN_USE.get()
}

// ---- opening -------------------------------------------------------------------

/// Moves a session to a window of its own.
pub fn open(id: Uuid) {
    let Some(w) = main_window() else { return };
    let nb = &w.terminal_notebook;
    if nb.is_detached(id) {
        return toast::show(&i18n("This session already has its own window."), ToastType::Warning, None);
    }
    let external = match remote_of(&w, id) {
        Some(Remote::Rdp(x)) => x.is_connected() && !x.is_embedded(),
        Some(Remote::Vnc(x)) => x.is_external(),
        None => nb.get_terminal(id).is_none(),
    };
    if external {
        let t = i18n("This session is displayed by a separate viewer, which already runs in its own window.");
        return toast::show(&t, ToastType::Warning, None);
    }
    nb.detach(id);
    let name = nb.get_session_info(id).map(|i| i.name).unwrap_or_default();
    create(Uuid::new_v4(), name, vec![id], false);
}
/// Moves a session to the window of its cluster.
pub fn join(group: Uuid, name: &str, id: Uuid) {
    let name = name.to_string();
    post(move |_, _, cx| {
        let Some(w) = main_window() else { return };
        w.terminal_notebook.detach(id);
        add_to(group, name, id, true, cx);
    });
}
fn add_to(group: Uuid, name: String, id: Uuid, tabs: bool, cx: &mut App) {
    // The window may still be opening for the member before this one.
    let waiting = PENDING.with(|p| p.borrow_mut().get_mut(&group).map(|v| v.push(id)).is_some());
    if waiting {
        return;
    }
    let known = OPEN.with(|o| o.borrow().get(&group).cloned());
    match known.and_then(|(v, _)| v.upgrade()) {
        Some(v) => v.update(cx, |v, cx| {
            v.add(id);
            cx.notify();
        }),
        None => create(group, name, vec![id], tabs),
    }
}
/// A session of this connection was asked for from one of these windows.
pub fn claim(connection: Uuid, id: Uuid) {
    let Some((group, asked)) = EXPECTED.with(|e| e.borrow_mut().remove(&connection)) else { return };
    if asked.elapsed() < Duration::from_secs(60) && OPEN.with(|o| o.borrow().contains_key(&group)) {
        join(group, "", id);
    }
}
/// Brings the window of a session to the front.
pub fn show(id: Uuid) {
    post(move |_, _, cx| {
        let all: Vec<_> = OPEN.with(|o| o.borrow().values().cloned().collect());
        for (v, h) in all {
            let Some(v) = v.upgrade() else { continue };
            let here = v.update(cx, |v, _| {
                let here = v.sessions.contains(&id);
                if here {
                    v.selected = id;
                }
                here
            });
            if here {
                let _ = h.update(cx, |_, window, _| window.activate_window());
            }
        }
    });
}
thread_local! {
    static PENDING: RefCell<HashMap<Uuid, Vec<Uuid>>> = RefCell::new(HashMap::new());
}
fn options(size: Size<Pixels>, title: &str, cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size, cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(title.to_string().into()),
            appears_transparent: true,
            ..TitlebarOptions::default()
        }),
        window_min_size: Some(gpui_kit::size(px(360.), px(300.))),
        app_id: Some("dev.putter.Putter".into()),
        window_decorations: Some(WindowDecorations::Client),
        ..WindowOptions::default()
    }
}
fn create(group: Uuid, name: String, sessions: Vec<Uuid>, tabs: bool) {
    PENDING.with(|p| p.borrow_mut().insert(group, vec![]));
    post(move |_, _, cx| {
        let size = if tabs { size(px(1100.), px(720.)) } else { size(px(900.), px(650.)) };
        let title = i18n_f("{} — RustConn", &[&name]);
        let first = sessions[0];
        let ids = sessions.clone();
        let opened = gpui_kit::open_window(options(size, &title, cx), cx, move |window, cx| {
            let view = cx.new(|cx| SessionWindow::new(group, name, sessions, tabs, cx));
            view.read(cx).focus.clone().focus(window, cx);
            let handle = window.window_handle();
            let weak = view.downgrade();
            OPEN.with(|o| o.borrow_mut().insert(group, (weak.clone(), handle)));
            let keys = weak.clone();
            let sub = cx.intercept_keystrokes(move |e, window, cx| {
                if window.window_handle() == handle {
                    let used = keys.update(cx, |v, cx| v.key(&e.keystroke, window, cx)).unwrap_or(false);
                    if used {
                        cx.stop_propagation();
                    }
                }
            });
            view.update(cx, |v, cx| {
                v.subs.push(sub);
                v.subs.push(cx.observe_window_activation(window, |v, window, cx| {
                    IN_USE.set(window.is_window_active());
                    if !window.is_window_active() {
                        v.release_input();
                    }
                    cx.notify();
                }));
            });
            window.on_window_should_close(cx, move |window, cx| {
                weak.update(cx, |v, cx| v.close_request(window, cx)).unwrap_or(true)
            });
            view
        });
        cx.spawn(async move |view, cx| {
            let opened = opened.await;
            let late = PENDING.with(|p| p.borrow_mut().remove(&group)).unwrap_or_default();
            match opened {
                Ok((handle, window)) => {
                    let _ = view.update(cx, |v, _| v.detached.push((first, handle)));
                    window.update(cx, |v, cx| {
                        late.into_iter().for_each(|id| v.add(id));
                        cx.notify();
                    });
                }
                Err(e) => {
                    tracing::error!(%e, "the window of a session could not be opened");
                    if let Some(w) = main_window() {
                        ids.into_iter().chain(late).for_each(|id| w.terminal_notebook.attach(id));
                    }
                    let t = i18n("Could not move the session to its own window.");
                    toast::show(&t, ToastType::Error, None);
                }
            }
        })
        .detach();
    });
}
/// Opens a window for `view`. `closed` runs once it is gone; `start` gets a
/// function that redraws it and tells whether it still exists.
pub fn open_plain<V: Render>(
    title: String,
    size: Size<Pixels>,
    view: V,
    closed: impl Fn() + 'static,
    start: impl FnOnce(Box<dyn Fn() -> bool>) + 'static,
) {
    post(move |_, _, cx| {
        let opened = gpui_kit::open_window(options(size, &title, cx), cx, move |window, cx| {
            window.on_window_should_close(cx, move |_, _| {
                closed();
                true
            });
            cx.new(|_| view)
        });
        cx.spawn(async move |_, cx| match opened.await {
            Ok((_, v)) => {
                let (weak, cx) = (v.downgrade(), cx.clone());
                drop(v);
                start(Box::new(move || weak.update(&mut cx.clone(), |_, cx| cx.notify()).is_ok()));
            }
            Err(e) => tracing::error!(%e, "the window could not be opened"),
        })
        .detach();
    });
}

// ---- the frame -------------------------------------------------------------------

fn controls(window: &Window) -> Option<AnyElement> {
    if matches!(window.window_decorations(), Decorations::Server) && !window.is_fullscreen() {
        return None;
    }
    let b = |id: &'static str, name: &str, hint: &str| {
        round_button(id, name)
            .tooltip(tip(i18n(hint)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    };
    let full = window.is_fullscreen();
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .pl(px(8.))
            .pr(px(6.))
            .child(b("w-min", "minus", "Minimize").on_click(|_, w, _| w.minimize_window()))
            .child(if full {
                b("w-max", "minimize-2", "Leave Fullscreen").on_click(|_, w, _| w.toggle_fullscreen())
            } else {
                b("w-max", "square", if window.is_maximized() { "Restore" } else { "Maximize" })
                    .on_click(|_, w, _| w.zoom_window())
            })
            .child(b("w-close", "x", "Close").on_click(|_, w, cx| {
                w.dispatch_action(Box::new(CloseThis), cx);
            }))
            .into_any_element(),
    )
}
actions!(detached, [CloseThis]);

/// A window with a title bar over its content.
pub fn frame(
    window: &mut Window,
    title: &str,
    subtitle: &str,
    start: Vec<AnyElement>,
    end: Vec<AnyElement>,
    content: AnyElement,
) -> AnyElement {
    window.set_rem_size(px(14.));
    let p = pal();
    let full = window.is_fullscreen();
    let round = !window.is_maximized() && !full && matches!(window.window_decorations(), Decorations::Client { .. });
    let header = drag_area("detached-header")
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(47.))
        .px(px(6.))
        .bg(p.header)
        .border_b_1()
        .border_color(p.line)
        .children(start)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .items_center()
                .child(div().max_w_full().truncate().font_weight(FontWeight::BOLD).child(title.to_string()))
                .when(!subtitle.is_empty(), |d| {
                    d.child(div().text_size(px(11.5)).line_height(px(14.)).text_color(p.dim).child(subtitle.to_string()))
                }),
        )
        .children(end)
        .children(controls(window));
    div()
        .id("detached-root")
        .relative()
        .size_full()
        .flex()
        .flex_col()
        .bg(p.window)
        .text_color(p.fg)
        .text_size(px(14.))
        .line_height(px(20.))
        .overflow_hidden()
        .when(round, |d| d.border_1().border_color(p.line))
        .child(header)
        .child(div().flex_1().min_h_0().child(content))
        .children(resize_edges(window))
        .into_any_element()
}

// ---- the window --------------------------------------------------------------------

type Run = Rc<dyn Fn(&mut SessionWindow, &mut Window, &mut Context<SessionWindow>)>;
struct Question {
    heading: String,
    body: String,
    yes: String,
    done: Run,
}
struct Find {
    session: Uuid,
    terminal: Terminal,
    query: String,
    found: Option<bool>,
}
impl Find {
    fn search(&mut self) {
        if self.query.is_empty() {
            self.terminal.set_search(None);
            self.found = None;
        } else {
            let pattern = format!("(?i){}", regex::escape(&self.query));
            self.found = Some(self.terminal.set_search(Some(&pattern)) && self.terminal.search_step(false));
        }
    }
}
pub struct SessionWindow {
    group: Uuid,
    name: String,
    /// Shown as tabs even while there is one session.
    tabs: bool,
    sessions: Vec<Uuid>,
    selected: Uuid,
    tiled: bool,
    broadcast: GroupBroadcast,
    excluded: HashSet<Uuid>,
    focus: FocusHandle,
    menu: Option<(Point<Pixels>, Vec<Option<(String, Run)>>)>,
    question: Option<Question>,
    note: Option<(String, Instant)>,
    find: Option<Find>,
    peek: bool,
    mods: Modifiers,
    held: HashSet<String>,
    subs: Vec<Subscription>,
}
impl SessionWindow {
    fn new(group: Uuid, name: String, sessions: Vec<Uuid>, tabs: bool, cx: &mut Context<Self>) -> Self {
        let mut v = Self {
            group,
            name,
            tabs,
            selected: sessions[0],
            sessions,
            tiled: false,
            broadcast: GroupBroadcast::new(),
            excluded: HashSet::new(),
            focus: cx.focus_handle(),
            menu: None,
            question: None,
            note: None,
            find: None,
            peek: false,
            mods: Modifiers::default(),
            held: HashSet::new(),
            subs: vec![],
        };
        v.members_changed();
        v
    }
    fn add(&mut self, id: Uuid) {
        if !self.sessions.contains(&id) {
            self.sessions.push(id);
            self.tabs = true;
        }
        self.selected = id;
        self.members_changed();
    }
    fn say(&mut self, text: String) {
        self.note = Some((text, Instant::now()));
    }

    // ---- broadcast ----

    fn hosted(&self) -> Vec<Uuid> {
        let Some(w) = main_window() else { return vec![] };
        self.sessions.iter().copied().filter(|s| w.terminal_notebook.get_terminal(*s).is_some()).collect()
    }
    fn members_changed(&mut self) {
        let Some(w) = main_window() else { return };
        let hosted = self.hosted();
        self.excluded.retain(|s| hosted.contains(s));
        let was = self.broadcast.is_active();
        for s in self.broadcast.members() {
            if !hosted.contains(&s) || self.excluded.contains(&s) {
                self.broadcast.remove(s);
            }
        }
        for s in hosted.iter().filter(|s| !self.excluded.contains(s)) {
            if self.broadcast.add(*s) {
                wire_group_broadcast_for_session(&self.broadcast, &w.terminal_notebook, *s);
            }
        }
        if was && !self.broadcast.is_active() {
            self.said_off();
        }
    }
    fn said_off(&mut self) {
        self.say(i18n("Tab Broadcast disabled — keystrokes go to the focused tab only"));
    }
    fn toggle_broadcast(&mut self) {
        if self.broadcast.is_active() {
            self.broadcast.set_active(false);
            self.said_off();
            return;
        }
        let members = self.broadcast.members();
        if members.len() < 2 {
            return;
        }
        let Some(w) = main_window() else { return };
        if !broadcast_needs_confirmation(&w.terminal_notebook, &members) {
            self.broadcast.set_active(true);
            return;
        }
        let mut body = i18n_f("Keystrokes will be sent to {} sessions at once, including tabs that are not visible. A mistyped command runs on all of them.", &[&members.len().to_string()]);
        let production = production_session_count(&w.terminal_notebook, &members);
        if production > 0 {
            body.push_str("\n\n");
            body.push_str(&i18n_f("{} of them are production sessions.", &[&production.to_string()]));
        }
        self.question = Some(Question {
            heading: i18n("Broadcast to all these tabs?"),
            body,
            yes: i18n("Enable Broadcast"),
            done: Rc::new(|v, _, _| {
                v.broadcast.set_active(true);
            }),
        });
    }

    // ---- closing ----

    fn ask(&self, ask: &CloseAsk, id: Uuid, done: Run) -> Question {
        let name = main_window()
            .and_then(|w| w.terminal_notebook.get_session_info(id))
            .map(|i| i.name)
            .unwrap_or_default();
        let (heading, body, yes) = crate::terminal::close_texts(ask, &name);
        Question { heading, body, yes, done }
    }
    fn close_tab(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(w) = main_window() else { return };
        if let Some(a) = w.terminal_notebook.close_ask(id) {
            self.question = Some(self.ask(&a, id, Rc::new(move |v, window, cx| v.end(id, window, cx))));
            cx.notify();
        } else {
            self.end(id, window, cx);
        }
    }
    fn end(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(w) = main_window() {
            w.terminal_notebook.close_tab(id);
        }
        self.leave(id, window, cx);
    }
    /// Forgets a session that ended or moved away; the last one closes the window.
    fn leave(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.sessions.iter().position(|s| *s == id).unwrap_or(0);
        self.sessions.retain(|s| *s != id);
        if self.sessions.is_empty() {
            return self.remove(window);
        }
        if self.selected == id {
            self.selected = self.sessions[at.min(self.sessions.len() - 1)];
        }
        self.tiled &= self.sessions.len() > 1;
        self.members_changed();
        cx.notify();
    }
    fn remove(&mut self, window: &mut Window) {
        IN_USE.set(false);
        OPEN.with(|o| o.borrow_mut().remove(&self.group));
        let handle = window.window_handle();
        post(move |v, _, _| v.detached.retain(|d| d.1 != handle));
        window.remove_window();
    }
    fn end_all(&mut self, window: &mut Window) {
        if let Some(w) = main_window() {
            for id in std::mem::take(&mut self.sessions) {
                w.terminal_notebook.close_tab(id);
            }
        }
        self.remove(window);
    }
    fn close_request(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(w) = main_window() else { return true };
        let all: Run = Rc::new(|v, window, _| v.end_all(window));
        if let [only] = self.sessions[..] {
            match w.terminal_notebook.close_ask(only) {
                Some(a) => self.question = Some(self.ask(&a, only, all)),
                None => self.end_all(window),
            }
        } else {
            let n = self.sessions.len().to_string();
            self.question = Some(Question {
                heading: i18n("Close this window?"),
                body: i18n_f("This ends all {} sessions in this window.", &[&n]),
                yes: i18n("Close All Sessions"),
                done: all,
            });
        }
        cx.notify();
        false
    }
    fn attach(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        self.release_input();
        if let Some(w) = main_window() {
            w.terminal_notebook.attach(id);
        }
        self.leave(id, window, cx);
        post(|v, window, cx| {
            window.activate_window();
            v.focus_session(window, cx);
        });
    }
    fn duplicate(&self, id: Uuid) {
        let connection = main_window().and_then(|w| w.terminal_notebook.get_session_info(id)).map(|i| i.connection_id);
        if let Some(c) = connection {
            EXPECTED.with(|e| e.borrow_mut().insert(c, (self.group, Instant::now())));
            run_action(&format!("open-new-session-by-id::{c}"));
        }
    }
    fn step(&mut self, forward: bool) {
        let n = self.sessions.len();
        let at = self.sessions.iter().position(|s| *s == self.selected).unwrap_or(0);
        self.selected = self.sessions[(at + if forward { 1 } else { n - 1 }) % n];
    }

    // ---- keys ----

    fn remote(&self) -> Option<Remote> {
        let w = main_window()?;
        remote_of(&w, self.selected)
    }
    fn release_input(&mut self) {
        if let Some(r) = self.remote() {
            r.release_keys();
        }
        self.mods = Modifiers::default();
        self.held.clear();
    }
    fn sync_modifiers(&mut self, r: &Remote, now: Modifiers) {
        super::send_modifiers(r, self.mods, now);
        self.mods = now;
    }
    fn end_find(&mut self) {
        if let Some(f) = self.find.take() {
            f.terminal.set_search(None);
        }
    }
    fn find_key(&mut self, k: &Keystroke) -> bool {
        let Some(f) = &mut self.find else { return false };
        match k.key.as_str() {
            "escape" => self.end_find(),
            "enter" => {
                f.terminal.search_step(!k.modifiers.shift);
            }
            "backspace" => {
                f.query.pop();
                f.search();
            }
            _ => match k.key_char.as_ref().filter(|_| !k.modifiers.control && !k.modifiers.alt) {
                Some(c) => {
                    f.query.push_str(c);
                    f.search();
                }
                None => return false,
            },
        }
        true
    }
    fn key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        crate::app_lock::note_input();
        cx.notify();
        if crate::app_lock::is_locked() {
            return true;
        }
        if self.menu.is_some() {
            if k.key == "escape" {
                self.menu = None;
            }
            return true;
        }
        if self.question.is_some() {
            if k.key == "escape" {
                self.question = None;
            } else if k.key == "tab" {
                window.focus_next(cx);
            }
            return true;
        }
        if self.find_key(k) {
            return true;
        }
        let id = self.selected;
        let bound = crate::accel::action_for(k);
        if let Some(a) = bound.as_deref().map(|a| a.trim_start_matches("win.").trim_start_matches("app."))
            && !super::passthrough()
            && self.run(a, window, cx)
        {
            return true;
        }
        let Some(w) = main_window() else { return false };
        let nb = &w.terminal_notebook;
        if let Some(r) = self.remote() {
            if !r.accepts_input() {
                return false;
            }
            self.sync_modifiers(&r, k.modifiers);
            r.key(k, true);
            self.held.insert(k.key.clone());
            return true;
        }
        let Some(t) = nb.get_terminal(id) else { return false };
        nb.ended_session_key(id, &k.key, k.modifiers.modified()) || term::key(&t, k)
    }
    /// The actions that these windows have. True if `name` is one of them.
    fn run(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(w) = main_window() else { return false };
        let t = w.terminal_notebook.get_terminal(self.selected);
        match name {
            "next-tab" => self.step(true),
            "prev-tab" => self.step(false),
            "close-tab" => self.close_tab(self.selected, window, cx),
            "toggle-detach" => self.attach(self.selected, window, cx),
            "toggle-group-broadcast" => self.toggle_broadcast(),
            "toggle-fullscreen" => {
                window.toggle_fullscreen();
                self.peek = false;
                if !window.is_fullscreen() {
                    self.say(i18n("Move the pointer to the top edge to leave fullscreen"));
                }
            }
            "copy" => match (t, self.remote()) {
                (Some(t), _) => term::copy(&t),
                (_, Some(r)) => r.copy_remote_clipboard(),
                _ => return false,
            },
            "paste" => match (t, self.remote()) {
                (Some(t), _) => crate::terminal::safe_paste::paste_into_terminal(&t),
                (_, Some(r)) => r.paste_local_clipboard(),
                _ => return false,
            },
            "zoom-in" | "zoom-out" | "zoom-reset" => {
                let Some(t) = t else { return false };
                term::zoom(&t, if name == "zoom-in" { 1. } else if name == "zoom-out" { -1. } else { 0. });
            }
            "terminal-search" => {
                let Some(terminal) = t else { return false };
                self.end_find();
                self.find = Some(Find { session: self.selected, terminal, query: String::new(), found: None });
            }
            "settings" | "shortcuts" | "help" | "about" | "quit" => run_action(name),
            _ => return false,
        }
        true
    }

    // ---- drawing ----

    fn open_menu(&mut self, at: Point<Pixels>, items: Vec<Option<(String, Run)>>, cx: &mut Context<Self>) {
        self.release_input();
        self.menu = Some((at, items));
        cx.notify();
    }
    fn main_menu(&self) -> Vec<Option<(String, Run)>> {
        let id = self.selected;
        let go = |label: &str, action: &'static str| -> Option<(String, Run)> {
            Some((i18n(label), Rc::new(move |_, _, _| run_action(action))))
        };
        vec![
            Some((i18n("Duplicate Tab"), Rc::new(move |v, _, _| v.duplicate(id)))),
            None,
            go("Settings", "settings"),
            None,
            go("Keyboard Shortcuts", "shortcuts"),
            go("Help", "help"),
            go("About RustConn", "about"),
        ]
    }
    fn tab_menu(&self, id: Uuid) -> Vec<Option<(String, Run)>> {
        let act = |label: &str, action: &str| -> Option<(String, Run)> {
            let a = format!("{action}::{id}");
            Some((i18n(label), Rc::new(move |_, _, _| run_action(&a))))
        };
        let mut v: Vec<Option<(String, Run)>> = vec![
            Some((i18n("Move to Main Window"), Rc::new(move |v, w, cx| v.attach(id, w, cx)))),
            Some((i18n("Duplicate Tab"), Rc::new(move |v, _, _| v.duplicate(id)))),
            act("Rename…", "rename-tab"),
            None,
            act("Record Script…", "record-script-for"),
        ];
        v.push(if super::share::is_shared(id) {
            Some((i18n("Stop Sharing"), Rc::new(|_, _, _| run_action("stop-sharing"))))
        } else {
            act("Share Session (read-only)", "share-session-for")
        });
        v.push(None);
        v.push(Some((i18n("Close"), Rc::new(move |v, w, cx| v.close_tab(id, w, cx)))));
        v
    }
    fn draw_menu(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = pal();
        let (at, items) = self.menu.as_ref()?;
        let x = at.x.min(window.viewport_size().width - px(250.)).max(px(4.));
        let rows = items.iter().enumerate().map(|(i, item)| match item {
            None => div().h(px(1.)).my(px(5.)).bg(p.line).into_any_element(),
            Some((label, run)) => {
                let run = run.clone();
                div()
                    .id(("item", i))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(R_CONTROL)
                    .hover(|s| s.bg(p.hover))
                    .child(label.clone())
                    .on_click(cx.listener(move |v, _, window, cx| {
                        cx.stop_propagation();
                        v.menu = None;
                        run(v, window, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            }
        });
        Some(
            div()
                .id("menu-shade")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(|v, _, _, cx| {
                    v.menu = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("menu")
                        .absolute()
                        .left(x)
                        .top(at.y)
                        .w(px(246.))
                        .p(px(6.))
                        .rounded(R_CARD)
                        .bg(p.card)
                        .border_1()
                        .border_color(p.line)
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .children(rows),
                )
                .into_any_element(),
        )
    }
    fn draw_question(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = pal();
        let q = self.question.as_ref()?;
        let done = q.done.clone();
        Some(
            div()
                .id("question")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(fade(gpui_kit::black(), 0.4))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .w(px(340.))
                        .p(px(20.))
                        .rounded(R_DIALOG)
                        .bg(p.card)
                        .shadow_xl()
                        .child(
                            div()
                                .text_center()
                                .text_size(px(18.))
                                .font_weight(FontWeight::EXTRA_BOLD)
                                .child(q.heading.clone()),
                        )
                        .child(div().text_center().child(q.body.clone()))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(text_button(0, &i18n("Cancel"), Look::Default, true).flex_1().on_click(
                                    cx.listener(|v, _, _, cx| {
                                        v.question = None;
                                        cx.notify();
                                    }),
                                ))
                                .child(text_button(1, &q.yes, Look::Destructive, true).flex_1().on_click(
                                    cx.listener(move |v, _, window, cx| {
                                        v.question = None;
                                        done(v, window, cx);
                                        cx.notify();
                                    }),
                                )),
                        ),
                )
                .into_any_element(),
        )
    }
    fn draw_find(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = pal();
        let f = self.find.as_ref()?;
        let label = match f.found {
            None => "Enter text to search",
            Some(true) => "Found matches",
            Some(false) => "No matches found",
        };
        let step = |id: &'static str, name: &str, forward: bool| {
            let t = f.terminal.clone();
            flat_button(id, name).on_click(cx.listener(move |_, _, _, cx| {
                t.search_step(forward);
                cx.notify();
            }))
        };
        let shown = if f.query.is_empty() { i18n("Search text…") } else { format!("{}▏", f.query) };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .p(px(6.))
                .bg(p.header)
                .border_b_1()
                .border_color(p.line)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .gap(px(8.))
                        .h(px(34.))
                        .px(px(10.))
                        .rounded(R_CONTROL)
                        .bg(p.button)
                        .child(icon("search", 16., p.dim))
                        .child(div().truncate().when(f.query.is_empty(), |d| d.text_color(p.dim)).child(shown)),
                )
                .child(div().text_color(p.dim).child(i18n(label)))
                .child(step("up", "chevron-up", false))
                .child(step("down", "chevron-down", true))
                .child(flat_button("x", "x").on_click(cx.listener(|v, _, _, cx| {
                    v.end_find();
                    cx.notify();
                })))
                .into_any_element(),
        )
    }
    /// The state that a tab shows, and its name.
    fn face(&self, id: Uuid) -> Vec<AnyElement> {
        let p = pal();
        let Some(w) = main_window() else { return vec![] };
        let nb = &w.terminal_notebook;
        let Some(i) = nb.get_session_info(id) else { return vec![] };
        let protocol = if i.protocol == LOCAL_SHELL_PROTOCOL { "local".to_string() } else { i.protocol };
        let custom = nb.page(id).map(|p| p.icon()).unwrap_or_default();
        let mut v = vec![connection_icon(&custom, &protocol, 15., p.fg)];
        if nb.is_session_disconnected(id) {
            v.push(icon("circle-x", 14., p.error).into_any_element());
        }
        if remote_of(&w, id).is_some_and(|r| r.view_only()) {
            v.push(icon("eye", 13., p.warn).into_any_element());
        }
        v.push(div().flex_1().min_w_0().truncate().child(i.name).into_any_element());
        v
    }
    fn tab_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = pal();
        let strip = self.sessions.iter().enumerate().map(|(i, id)| {
            let id = *id;
            let on = id == self.selected;
            div()
                .id(("tab", i))
                .group("tab")
                .flex()
                .flex_1()
                .items_center()
                .gap(px(7.))
                .h(px(34.))
                .min_w(px(110.))
                .max_w(px(260.))
                .px(px(10.))
                .rounded(R_CONTROL)
                .when(on, |d| d.bg(p.button))
                .when(!on, |d| d.text_color(p.dim).hover(|s| s.bg(p.hover)))
                .children(self.face(id))
                .child(
                    div()
                        .id(("tab-x", i))
                        .rounded(R_CONTROL)
                        .p(px(3.))
                        .hover(|s| s.bg(p.hover))
                        .when(!on, |d| d.invisible().group_hover("tab", |s| s.visible()))
                        .child(icon("x", 13., p.fg))
                        .on_click(cx.listener(move |v, _, window, cx| {
                            cx.stop_propagation();
                            v.close_tab(id, window, cx);
                        })),
                )
                .on_click(cx.listener(move |v, _, window, cx| {
                    v.release_input();
                    v.selected = id;
                    v.focus.focus(window, cx);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |v, _, window, cx| v.close_tab(id, window, cx)),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        v.selected = id;
                        let items = v.tab_menu(id);
                        v.open_menu(e.position, items, cx);
                    }),
                )
        });
        div()
            .id("tabs")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(3.))
            .h(px(40.))
            .px(px(6.))
            .bg(p.header)
            .border_b_1()
            .border_color(p.line)
            .overflow_x_scroll()
            .children(strip)
            .into_any_element()
    }
    fn session(&self, id: Uuid, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(w) = main_window() else { return div().into_any_element() };
        let weak = cx.entity().downgrade();
        let press: Press = Rc::new(move |window, cx| {
            let _ = weak.update(cx, |v, cx| {
                if v.selected != id {
                    v.release_input();
                    v.selected = id;
                }
                v.focus.focus(window, cx);
                cx.notify();
            });
        });
        session_view(&w, id, focused, press)
    }
    /// All sessions side by side, halving the largest place each time.
    fn tiles(&self, window: &Window, active: bool, cx: &mut Context<Self>) -> AnyElement {
        enum Tile {
            One(usize),
            Two(bool, Box<Tile>, Box<Tile>),
        }
        fn split(t: Tile, target: usize, new: usize, stacked: bool) -> Tile {
            match t {
                Tile::One(i) if i == target => {
                    Tile::Two(stacked, Box::new(Tile::One(i)), Box::new(Tile::One(new)))
                }
                Tile::Two(s, a, b) => Tile::Two(
                    s,
                    Box::new(split(*a, target, new, stacked)),
                    Box::new(split(*b, target, new, stacked)),
                ),
                t => t,
            }
        }
        fn place(t: Tile, cells: &mut Vec<Option<AnyElement>>) -> AnyElement {
            match t {
                Tile::One(i) => cells[i].take().unwrap_or_else(|| div().into_any_element()),
                Tile::Two(stacked, a, b) => {
                    let (a, b) = (place(*a, cells), place(*b, cells));
                    let half = |e| div().flex_1().min_w_0().min_h_0().size_full().child(e);
                    div()
                        .flex()
                        .size_full()
                        .gap(px(2.))
                        .bg(pal().line)
                        .when(stacked, |d| d.flex_col())
                        .child(half(a))
                        .child(half(b))
                        .into_any_element()
                }
            }
        }
        let p = pal();
        let size = window.viewport_size();
        let plan = rustconn_core::split::balanced_split_plan(
            f64::from(size.width),
            f64::from(size.height) - 48.,
            self.sessions.len() - 1,
        );
        let mut tree = Tile::One(0);
        for (i, s) in plan.iter().enumerate() {
            tree = split(tree, s.target, i + 1, s.horizontal);
        }
        let checks = self.broadcast.is_active() && self.hosted().len() >= 3;
        let mut cells: Vec<Option<AnyElement>> = self
            .sessions
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let id = *id;
                let here = id == self.selected;
                let included = !self.excluded.contains(&id);
                let cell = div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .bg(p.window)
                    .border_1()
                    .border_color(if here { p.accent } else { gpui_kit::transparent_black() })
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.))
                            .h(px(24.))
                            .px(px(8.))
                            .bg(p.header)
                            .text_size(px(12.))
                            .children(self.face(id))
                            .when(checks, |d| {
                                d.child(
                                    div()
                                        .id(("tile-check", i))
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .child(icon(if included { "square-check" } else { "square" }, 13., p.fg))
                                        .child(i18n("Broadcast"))
                                        .tooltip(tip(i18n("Untick to keep this pane out of the keystroke broadcast")))
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            if !v.excluded.remove(&id) {
                                                v.excluded.insert(id);
                                            }
                                            v.members_changed();
                                            cx.notify();
                                        })),
                                )
                            }),
                    )
                    .child(div().flex_1().min_h_0().child(self.session(id, active && here, cx)));
                Some(cell.into_any_element())
            })
            .collect();
        place(tree, &mut cells)
    }
}
impl Focusable for SessionWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for SessionWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal();
        let Some(w) = main_window() else { return div().into_any_element() };
        let nb = w.terminal_notebook.clone();
        // Sessions can end or be moved from elsewhere.
        let before = self.sessions.len();
        self.sessions.retain(|s| nb.is_detached(*s) && nb.get_session_info(*s).is_some());
        if self.sessions.is_empty() {
            let handle = window.window_handle();
            let group = self.group;
            OPEN.with(|o| o.borrow_mut().remove(&group));
            glib::idle_add_local_once(move || {
                IN_USE.set(false);
                post(move |v, _, cx| {
                    v.detached.retain(|d| d.1 != handle);
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                });
            });
            return div().into_any_element();
        }
        if self.sessions.len() != before {
            self.members_changed();
        }
        if !self.sessions.contains(&self.selected) {
            self.selected = self.sessions[0];
        }
        self.tiled &= self.sessions.len() > 1;
        if self.find.as_ref().is_some_and(|f| nb.get_terminal(f.session).is_none()) {
            self.find = None;
        }
        let info = nb.get_session_info(self.selected);
        let (title, subtitle) = if self.tabs {
            (self.name.clone(), String::new())
        } else {
            let i = info.as_ref();
            let proto = i.map(|i| i.protocol.to_uppercase()).unwrap_or_default();
            let name = i.map(|i| i.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| proto.clone());
            (name, proto)
        };
        window.set_window_title(&i18n_f("{} — RustConn", &[&title]));
        let id = self.selected;
        let start = vec![
            flat_button("attach", "panel-top-open")
                .tooltip(tip(with_accel(&i18n("Move to Main Window"), "win.toggle-detach")))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |v, _, window, cx| v.attach(id, window, cx)))
                .into_any_element(),
        ];
        let toggle = |id: &'static str, name: &str, label: String, hint: String, on: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.))
                .h(px(34.))
                .px(px(10.))
                .rounded(R_CONTROL)
                .when(on, |d| d.bg(p.button))
                .hover(|s| s.bg(p.hover))
                .child(icon(name, 16., p.fg))
                .child(label)
                .tooltip(tip(hint))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let mut end = vec![];
        let casting = self.broadcast.is_active();
        if self.sessions.len() > 1 {
            let (label, hint) = if self.tiled {
                ("Show Tabs", "Go back to one tab at a time")
            } else {
                ("Tile Tabs", "Show all tabs of this window side by side")
            };
            end.push(
                toggle("tile", "layout-grid", i18n(label), i18n(hint), self.tiled)
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.tiled = !v.tiled;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
            if self.hosted().len() > 1 {
                let hint = with_accel(&i18n("Mirror keystrokes to all tabs in this window"), "win.toggle-group-broadcast");
                end.push(
                    toggle("cast", "arrow-up-down", i18n("Tab Broadcast"), hint, casting)
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.toggle_broadcast();
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
        }
        end.push(
            flat_button("menu-button", "menu")
                .tooltip(tip(i18n("Main Menu (F10)")))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|v, e: &ClickEvent, _, cx| {
                    let items = v.main_menu();
                    v.open_menu(point(e.position().x, px(44.)), items, cx);
                }))
                .into_any_element(),
        );
        let active = window.is_window_active() && self.menu.is_none() && self.question.is_none();
        let ended = nb.is_session_disconnected(id);
        let locked = crate::app_lock::is_locked();
        let body = if locked {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(icon("lock", 64., p.dim))
                .into_any_element()
        } else if self.tiled {
            self.tiles(window, active, cx)
        } else {
            self.session(id, active, cx)
        };
        if self.note.as_ref().is_some_and(|n| n.1.elapsed() > Duration::from_secs(4)) {
            self.note = None;
        }
        let content = div()
            .flex()
            .flex_col()
            .size_full()
            .when(casting, |d| {
                let n = self.broadcast.member_count().to_string();
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .gap(px(12.))
                        .p(px(6.))
                        .bg(fade(p.accent, 0.25))
                        .child(i18n_f("Tab Broadcast active — keystrokes mirrored to {} sessions", &[&n]))
                        .child(text_button(7, &i18n("Stop"), Look::Default, true).on_click(cx.listener(
                            |v, _, _, cx| {
                                v.toggle_broadcast();
                                cx.notify();
                            },
                        ))),
                )
            })
            .when(ended && !self.tabs, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .justify_center()
                        .p(px(8.))
                        .bg(fade(p.warn, 0.25))
                        .child(i18n("Session disconnected")),
                )
            })
            .when(self.tabs && !self.tiled, |d| d.child(self.tab_bar(cx)))
            .children(self.draw_find(cx))
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element();
        let full = window.is_fullscreen();
        let framed = if full && !self.peek {
            window.set_rem_size(px(14.));
            div().size_full().bg(p.window).text_color(p.fg).text_size(px(14.)).line_height(px(20.)).child(content).into_any_element()
        } else {
            frame(window, &title, &subtitle, start, end, content)
        };
        let menu = self.draw_menu(window, cx);
        let question = self.draw_question(cx);
        div()
            .id("session-window")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .text_color(p.fg)
            .text_size(px(14.))
            .line_height(px(20.))
            .child(framed)
            .children(self.note.as_ref().map(|n| {
                div().absolute().bottom(px(20.)).left_0().right_0().flex().justify_center().child(
                    div().px(px(16.)).py(px(9.)).rounded(R_CARD).bg(p.card).shadow_lg().child(n.0.clone()),
                )
            }))
            .children(menu)
            .children(question)
            .on_action(cx.listener(|v, _: &CloseThis, window, cx| {
                v.close_request(window, cx);
            }))
            .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, _, cx| {
                crate::app_lock::note_input();
                let peek = full && e.position.y < px(if v.peek { 90. } else { 2. });
                if peek != v.peek {
                    v.peek = peek;
                    cx.notify();
                }
            }))
            .on_key_up(cx.listener(|v, e: &KeyUpEvent, _, _| {
                if v.held.remove(&e.keystroke.key)
                    && let Some(r) = v.remote()
                {
                    r.key(&e.keystroke, false);
                }
            }))
            .on_modifiers_changed(cx.listener(|v, e: &ModifiersChangedEvent, _, cx| {
                if v.menu.is_none()
                    && v.question.is_none()
                    && let Some(r) = v.remote().filter(Remote::accepts_input)
                {
                    v.sync_modifiers(&r, e.modifiers);
                }
                cx.notify();
            }))
            .into_any_element()
    }
}
