//! The window: everything the user sees.
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use gpui_kit::*;

use crate::adw::{AlertDialog, ResponseAppearance};
use crate::toast::{Toast, ToastType};
use crate::window::MainWindow;

type Task = Box<dyn FnOnce(&mut MainView, &mut Window, &mut Context<MainView>)>;

thread_local! {
    static QUEUE: RefCell<VecDeque<Task>> = const { RefCell::new(VecDeque::new()) };
    static SCHEDULED: Cell<bool> = const { Cell::new(false) };
    static VIEW: RefCell<Option<(WeakEntity<MainView>, AsyncWindowContext)>> = const { RefCell::new(None) };
    static ACTIVE: Cell<bool> = const { Cell::new(true) };
    static SCALE: Cell<f32> = const { Cell::new(1.0) };
    static DARK: Cell<bool> = const { Cell::new(true) };
}

/// Runs `f` with the window as soon as the current event is done.
pub fn post(f: impl FnOnce(&mut MainView, &mut Window, &mut Context<MainView>) + 'static) {
    QUEUE.with(|q| q.borrow_mut().push_back(Box::new(f)));
    if SCHEDULED.replace(true) {
        return;
    }
    crate::glib::spawn_future_local(async {
        SCHEDULED.set(false);
        let Some((view, mut cx)) = VIEW.with(|v| v.borrow().clone()) else { return };
        let _ = view.update_in(&mut cx, |view, window, cx| {
            // Tasks may post more tasks; those run too.
            while let Some(task) = QUEUE.with(|q| q.borrow_mut().pop_front()) {
                task(view, window, cx);
            }
            cx.notify();
        });
    });
}
/// Redraws the window soon.
pub fn refresh() {
    if !SCHEDULED.get() {
        post(|_, _, _| {});
    }
}
pub fn refresh_terminals() {
    refresh();
}
pub fn window_active() -> bool {
    ACTIVE.get()
}
pub fn scale_percent() -> u16 {
    (SCALE.get() * 100.0).round() as u16
}
pub fn is_dark() -> bool {
    DARK.get()
}
pub fn copy_text(text: String) {
    post(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
}
pub fn read_clipboard(f: impl FnOnce(Option<String>) + 'static) {
    post(move |_, _, cx| {
        let text = cx.read_from_clipboard().and_then(|c| c.text());
        f(text);
    });
}
pub fn open_url(url: &str) {
    let url = url.to_string();
    post(move |_, _, cx| cx.open_url(&url));
}
pub fn quit() {
    post(|_, _, cx| cx.quit());
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    Default,
    Suggested,
    Destructive,
}

/// A message with buttons; `f` gets the id of the chosen one.
pub fn alert(
    heading: &str,
    body: &str,
    buttons: Vec<(&'static str, String, Look)>,
    f: impl FnOnce(&str) + 'static,
) {
    let d = AlertDialog::new(Some(heading), Some(body));
    for (id, label, look) in &buttons {
        d.add_response(id, label);
        match look {
            Look::Default => {}
            Look::Suggested => d.set_response_appearance(id, ResponseAppearance::Suggested),
            Look::Destructive => d.set_response_appearance(id, ResponseAppearance::Destructive),
        }
    }
    if let Some(first) = buttons.first() {
        d.set_close_response(first.0);
        d.set_default_response(buttons.iter().find(|b| b.2 == Look::Suggested).or(Some(first)).map(|b| b.0));
    }
    let f = RefCell::new(Some(f));
    d.connect_response(None, move |_, r| {
        if let Some(f) = f.borrow_mut().take() {
            f(r);
        }
    });
    d.present(Some(&crate::gtk4::Widget));
}

pub fn run_action(name: &str) {
    let name = name.to_string();
    post(move |view, window, cx| view.run_action(&name, window, cx));
}
pub fn close_overlay_sidebar() {}
pub fn overlay_sidebar_open() -> bool {
    false
}
pub fn quick_connect(_: Option<rustconn_core::connection_link::ConnectionLink>) {}
pub fn show_window(_token: Option<String>) {
    post(|_, window, _| window.activate_window());
}
pub fn hide_window() {
    post(|_, window, _| window.minimize_window());
}
pub fn apply_color_scheme(_: rustconn_core::config::ColorScheme) {}
pub fn save_geometry(_: &Rc<MainWindow>) {}

pub struct MainView {
    pub win: Option<Rc<MainWindow>>,
    pub toasts: Vec<Toast>,
    pub alerts: Vec<AlertDialog>,
}

impl MainView {
    pub fn push_toast(
        &mut self,
        message: String,
        kind: ToastType,
        action: Option<(String, Rc<dyn Fn()>)>,
        cx: &mut Context<Self>,
    ) {
        self.toasts.push(Toast { id: 0, message, kind, action });
        cx.notify();
    }
    pub fn push_alert(&mut self, d: AlertDialog, _: &mut Window, cx: &mut Context<Self>) {
        self.alerts.push(d);
        cx.notify();
    }
    pub fn focus_screen(&mut self, _: uuid::Uuid, _: &mut Window, _: &mut Context<Self>) {}
    pub fn run_action(&mut self, _: &str, _: &mut Window, _: &mut Context<Self>) {}
}

impl Render for MainView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
