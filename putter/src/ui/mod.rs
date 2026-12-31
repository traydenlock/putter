//! The window: everything the user sees.
use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::adw::{AlertDialog, Banner, ResponseAppearance};
use crate::glib;
use crate::i18n::{i18n, i18n_f};
use crate::state::{with_state, with_state_mut};
use crate::toast::{Toast, ToastType};
use crate::window::MainWindow;

pub mod actions;
pub mod center;
pub mod detached;
pub mod dialogs;
pub mod form;
pub mod menus;
pub mod remote;
pub mod schemes;
pub mod share;
pub mod sidebar;
pub mod style;
pub mod term;
pub mod tftp;

use form::{Dialog, Drawn, Form, Mem, text_button};
use menus::{Item, OpenMenu, menu_button};
use remote::Remote;
use style::{R_CONTROL, R_DIALOG, fade, icon, pal, tip};

type Task = Box<dyn FnOnce(&mut MainView, &mut Window, &mut Context<MainView>)>;

thread_local! {
    static QUEUE: RefCell<VecDeque<Task>> = const { RefCell::new(VecDeque::new()) };
    static SCHEDULED: Cell<bool> = const { Cell::new(false) };
    static VIEW: RefCell<Option<(WeakEntity<MainView>, AsyncWindowContext)>> = const { RefCell::new(None) };
    static ACTIVE: Cell<bool> = const { Cell::new(true) };
    static SCALE: Cell<f32> = const { Cell::new(1.0) };
    static SCHEME: Cell<rustconn_core::config::ColorScheme> =
        const { Cell::new(rustconn_core::config::ColorScheme::System) };
    static SYSTEM_DARK: Cell<bool> = const { Cell::new(true) };
    static MENU_OPEN: Cell<bool> = const { Cell::new(false) };
    static MOVE_FROM: Cell<Option<Point<Pixels>>> = const { Cell::new(None) };
    static OVERLAY: Cell<bool> = const { Cell::new(false) };
}

pub fn menu_open() -> bool {
    MENU_OPEN.get()
}

/// Runs `f` with the window as soon as the current event is done.
pub fn post(f: impl FnOnce(&mut MainView, &mut Window, &mut Context<MainView>) + 'static) {
    QUEUE.with(|q| q.borrow_mut().push_back(Box::new(f)));
    if SCHEDULED.replace(true) {
        return;
    }
    glib::spawn_future_local(async {
        SCHEDULED.set(false);
        let Some((view, mut cx)) = VIEW.with(|v| v.borrow().clone()) else { return };
        let _ = view.update_in(&mut cx, |view, window, cx| {
            // Tasks may post more tasks; those run too.
            while let Some(task) = QUEUE.with(|q| q.borrow_mut().pop_front()) {
                task(view, window, cx);
            }
            view.redraw_detached(cx);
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
/// A dialog that waits for another thread asks to be drawn again; safe from
/// that thread, unlike `refresh`.
pub fn wake() {
    if let Some(tx) = WAKE.get() {
        let _ = tx.try_send(());
    }
}
static WAKE: std::sync::OnceLock<async_channel::Sender<()>> = std::sync::OnceLock::new();
fn listen_for_wakes() {
    let (tx, rx) = async_channel::bounded(1);
    if WAKE.set(tx).is_ok() {
        crate::glib::spawn_future_local(async move {
            while rx.recv().await.is_ok() {
                refresh();
            }
        });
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
    pal().dark
}
fn color_scheme() -> rustconn_core::config::ColorScheme {
    SCHEME.get()
}
/// The scheme of the theme that follows the desktop.
pub fn desktop_scheme() -> schemes::Scheme {
    schemes::desktop_scheme(color_scheme(), system_dark())
}
fn system_dark() -> bool {
    SYSTEM_DARK.get()
}
/// Draws everything in the chosen theme.
pub fn apply_interface_theme() {
    post(|v, _, cx| v.recolor(cx));
}
pub fn copy_text(text: String) {
    post(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
}
/// Copies marked-up text. GPUI offers plain text only, so the desktop's own
/// tool is asked first.
pub fn copy_html(html: String, plain: String) {
    use std::io::Write as _;
    let tools: [(&str, &[&str]); 2] =
        [("wl-copy", &["--type", "text/html"]), ("xclip", &["-selection", "clipboard", "-t", "text/html"])];
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    for (tool, args) in tools {
        if (tool == "wl-copy") != wayland {
            continue;
        }
        let child = std::process::Command::new(tool)
            .args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        if let Ok(mut c) = child {
            if let Some(mut i) = c.stdin.take() {
                let _ = i.write_all(html.as_bytes());
            }
            std::thread::spawn(move || c.wait());
            return;
        }
    }
    let _ = plain;
    copy_text(html);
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
/// Opens a dialog above everything that is open.
pub fn open(d: impl Dialog + 'static) {
    listen_for_wakes();
    let d: Box<dyn Dialog> = Box::new(d);
    post(move |v, window, cx| {
        if detached::active() {
            window.activate_window();
        }
        v.menu = None;
        v.release_input();
        v.modals.push(Modal { mem: Mem::default(), dialog: d, alert: None });
        cx.notify();
    });
}
/// The size of the main window.
pub fn last_size() -> (f32, f32) {
    LAST_SIZE.get().map_or((1200., 800.), |(s, _)| (s.width.into(), s.height.into()))
}
pub fn close_overlay_sidebar() {
    if OVERLAY.get()
        && let Some(w) = crate::window::main_window()
    {
        w.sidebar.visible.set(false);
        refresh();
    }
}
pub fn overlay_sidebar_open() -> bool {
    OVERLAY.get() && crate::window::main_window().is_some_and(|w| w.sidebar.visible.get())
}
pub fn quick_connect(link: Option<rustconn_core::connection_link::ConnectionLink>) {
    dialogs::quick_connect::open(link);
}
pub fn show_window(_token: Option<String>) {
    post(|v, window, _| {
        v.hidden = false;
        window.activate_window();
    });
}
pub fn hide_window() {
    post(|v, window, _| {
        v.hidden = true;
        window.minimize_window();
    });
}
pub fn apply_color_scheme(c: rustconn_core::config::ColorScheme) {
    SCHEME.set(c);
    apply_interface_theme();
}
pub fn save_geometry(w: &Rc<MainWindow>) {
    let Some((size, max)) = LAST_SIZE.get() else { return };
    let width = SIDE_WIDTH.get();
    let pass = PASS.get();
    with_state_mut(&w.state, |s| {
        let ui = &mut s.settings_mut().ui;
        if ui.remember_window_geometry {
            if !max {
                ui.window_width = Some(f32::from(size.width) as i32);
                ui.window_height = Some(f32::from(size.height) as i32);
            }
            ui.window_maximized = max;
            ui.sidebar_width = Some(rustconn_core::config::clamp_sidebar_width(width as i32));
        }
        ui.keyboard_passthrough = pass;
        if let Err(e) = s.save_settings() {
            tracing::warn!(%e, "could not save the window size");
        }
    });
}
thread_local! {
    static LAST_SIZE: Cell<Option<(Size<Pixels>, bool)>> = const { Cell::new(None) };
    static SIDE_WIDTH: Cell<f32> = const { Cell::new(320.) };
    static PASS: Cell<bool> = const { Cell::new(false) };
}
pub fn passthrough() -> bool {
    PASS.get()
}

/// Asks for files or folders. Without a file portal the path is typed.
pub fn choose_paths(folders: bool, many: bool, f: impl FnOnce(Vec<PathBuf>) + 'static) {
    post(move |_, _, cx| {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: !folders,
            directories: folders,
            multiple: many,
            prompt: None,
        });
        glib::spawn_future_local(async move {
            match rx.await {
                Ok(Ok(Some(p))) => f(p),
                Ok(Ok(None)) => {}
                _ => {
                    let title = i18n(if folders { "Select Folder" } else { "Select File" });
                    dialogs::ask_text(
                        title,
                        i18n("No file dialog is available. Type the path instead."),
                        i18n("Select"),
                        String::new(),
                        |t| if t.trim().is_empty() { Err(String::new()) } else { Ok(()) },
                        move |t| f(vec![expand_home(&t)]),
                    );
                }
            }
        });
    });
}
pub fn choose_new_path(name: &str, f: impl FnOnce(PathBuf) + 'static) {
    let name = name.to_string();
    post(move |_, _, cx| {
        let dir = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(|| "/".into());
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        glib::spawn_future_local(async move {
            match rx.await {
                Ok(Ok(Some(p))) => f(p),
                Ok(Ok(None)) => {}
                _ => dialogs::ask_text(
                    i18n("Save As"),
                    i18n("No file dialog is available. Type the path instead."),
                    i18n("Save"),
                    dir.join(&name).display().to_string(),
                    |t| if t.trim().is_empty() { Err(String::new()) } else { Ok(()) },
                    move |t| f(expand_home(&t)),
                ),
            }
        });
    });
}
pub fn expand_home(t: &str) -> PathBuf {
    let t = t.trim();
    match (t.strip_prefix("~/"), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => Path::new(t).to_path_buf(),
    }
}

// ---- small widgets ----------------------------------------------------------------

pub fn flat_button(id: impl Into<ElementId>, name: &str) -> Stateful<Div> {
    flat_button_colored(id, name, pal().fg)
}
pub fn flat_button_colored(id: impl Into<ElementId>, name: &str, color: Hsla) -> Stateful<Div> {
    let p = pal();
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(34.))
        .rounded(R_CONTROL)
        .cursor_pointer()
        .hover(move |s| s.bg(p.hover))
        .child(icon(name, 16., color))
}
pub fn small_button(id: impl Into<ElementId>, name: &str) -> Stateful<Div> {
    let p = pal();
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(18.))
        .rounded(px(5.))
        .cursor_pointer()
        .hover(move |s| s.bg(p.button))
        .child(icon(name, 12., p.fg))
}
pub fn round_button(id: impl Into<ElementId>, name: &str) -> Stateful<Div> {
    let p = pal();
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded_full()
        .bg(p.button)
        .cursor_pointer()
        .hover(|s| s.opacity(0.8))
        .child(icon(name, 14., p.fg))
}
/// A translated label with the key of an action.
pub fn with_accel(label: &str, action: &str) -> String {
    let l = i18n(label);
    match crate::accel::label_for(action) {
        Some(a) => format!("{l} ({a})"),
        None => l,
    }
}
pub fn logo(size: f32) -> impl IntoElement {
    img("app.svg").size(px(size)).flex_none()
}
pub fn mono() -> SharedString {
    let name = crate::window::main_window()
        .and_then(|w| w.state.try_borrow().ok().map(|s| s.settings().terminal.font_family.clone()));
    term::family(name.as_deref().unwrap_or("Monospace"))
}

/// Where keys go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Area {
    Session,
    Sidebar,
    Search,
}

struct Modal {
    mem: Mem,
    dialog: Box<dyn Dialog>,
    alert: Option<AlertDialog>,
}

/// An `AlertDialog` as a dialog of the form toolkit.
struct AlertView(AlertDialog);
impl Dialog for AlertView {
    fn draw(&mut self, f: &mut Form) {
        let d = self.0.clone();
        let a = &d.0;
        f.alert = true;
        if d.is_done() {
            f.close = true;
            return;
        }
        f.title(a.heading.clone());
        let body = a.body.borrow().clone();
        if !body.is_empty() {
            let p = pal();
            let url = a.markup_links.get().then(|| body.split_whitespace().find(|w| w.starts_with("http")).map(str::to_string)).flatten();
            f.add(div().text_center().text_color(p.fg).child(body));
            if let Some(u) = url
                && f.button(&i18n("Open Link"), Look::Default)
            {
                open_url(&u);
            }
        }
        if let Some(t) = &*a.preview.borrow() {
            f.code(t, 180.);
        }
        if let Some(g) = &*a.fields.borrow() {
            let rows = g.rows.borrow().clone();
            f.group("", "", |f| {
                for r in &rows {
                    let title = r.title.borrow().clone();
                    if !r.options.is_empty() {
                        let mut i = r.picked.get();
                        if f.combo(&title, "", &mut i, &r.options) {
                            r.picked.set(i);
                        }
                        continue;
                    }
                    if r.starts.get() {
                        f.start_here();
                    }
                    let mut v = r.value.borrow().to_string();
                    let entered = if r.secret {
                        f.password_enter(&title, &mut v)
                    } else {
                        f.entry_enter(&title, &mut v)
                    };
                    *r.value.borrow_mut() = zeroize::Zeroizing::new(v);
                    if entered {
                        let id = a.default.borrow().clone();
                        if let Some(id) = id {
                            d.press(&id);
                        }
                    }
                }
            });
        }
        if let Some((label, on)) = &*a.check.borrow() {
            let mut v = on.get();
            if f.check(label, "", &mut v) {
                on.set(v);
            }
        }
        if let Some((t, err)) = &*a.status.borrow() {
            f.status(t, *err);
        }
        let all = a.responses.borrow().clone();
        for (id, label, look) in all {
            let look = match look {
                Some(ResponseAppearance::Suggested) => Look::Suggested,
                Some(ResponseAppearance::Destructive) => Look::Destructive,
                _ => Look::Default,
            };
            if f.footer_button(&label, look, d.is_enabled(&id)) {
                d.press(&id);
            }
        }
        f.close = d.is_done();
    }
    fn size(&self) -> (f32, f32) {
        let wide = self.0.0.preview.borrow().is_some() || self.0.0.responses.borrow().len() > 2;
        (if wide { 480. } else { 400. }, 0.)
    }
    fn closed(&mut self) {
        let id = self.0.0.close.borrow().clone();
        self.0.respond(&id);
    }
}

pub struct MainView {
    pub win: Option<Rc<MainWindow>>,
    pub area: Area,
    pub focus: FocusHandle,
    pub search: Entity<InputState>,
    pub history_at: Option<usize>,
    pub filter_at: Point<Pixels>,
    pub tree_scroll: UniformListScrollHandle,
    pub drop_at: Option<(usize, sidebar::Drop)>,
    pub smart_open: HashSet<usize>,
    pub menu: Option<OpenMenu>,
    modals: Vec<Modal>,
    toasts: Vec<Toast>,
    next_toast: u64,
    pub find: Option<dialogs::find::Bar>,
    pub overview_open: bool,
    pub overview_filter: String,
    lock_field: Option<Entity<InputState>>,
    side_width: f32,
    hidden: bool,
    peek: bool,
    pinned_header: bool,
    /// Modifier keys that the remote side knows as held.
    sent_mods: Modifiers,
    held: HashSet<String>,
    marked: String,
    quit_ok: bool,
    detached: Vec<(uuid::Uuid, AnyWindowHandle)>,
    _subs: Vec<Subscription>,
}

/// The edge that resizes the sidebar.
#[derive(Clone)]
struct DragSide;
impl Render for DragSide {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Opens the main window. `ready` runs once it exists.
pub fn open_window(size: Size<Pixels>, maximized: bool, cx: &mut App, ready: impl FnOnce() + 'static) {
    let bounds = Bounds::centered(None, size, cx);
    let options = WindowOptions {
        window_bounds: Some(if maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        }),
        titlebar: Some(TitlebarOptions {
            title: Some("Putter".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        window_min_size: Some(gpui_kit::size(px(400.), px(294.))),
        app_id: Some("dev.putter.Putter".into()),
        window_decorations: Some(WindowDecorations::Client),
        ..WindowOptions::default()
    };
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        SYSTEM_DARK.set(matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ));
        style::apply_theme(cx);
        let view = cx.new(|cx| MainView::new(window, cx));
        let weak = view.downgrade();
        let handle = window.window_handle();
        VIEW.with(|v| *v.borrow_mut() = Some((weak.clone(), window.to_async(cx))));
        let keys = weak.clone();
        let sub = cx.intercept_keystrokes(move |e, window, cx| {
            if window.window_handle() == handle {
                let used = keys.update(cx, |v, cx| v.key(&e.keystroke, window, cx)).unwrap_or(false);
                if used {
                    cx.stop_propagation();
                }
            }
        });
        view.update(cx, |v, _| v._subs.push(sub));
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |v, _| v.close_request(window)).unwrap_or(true)
        });
        view
    });
    cx.spawn(async move |cx| {
        match opened.await {
            Ok(_) => {
                #[cfg(debug_assertions)]
                follow_test_actions();
                glib::idle_add_local_once(ready);
            }
            Err(e) => {
                eprintln!("putter: the window could not be opened: {e}");
                cx.update(|cx| cx.quit());
            }
        }
    })
    .detach();
}

/// Runs the actions that a test writes to the file named by PUTTER_ACTIONS.
#[cfg(debug_assertions)]
fn follow_test_actions() {
    let Some(file) = std::env::var_os("PUTTER_ACTIONS") else { return };
    glib::timeout_add_local(Duration::from_millis(100), move || {
        if let Ok(t) = std::fs::read_to_string(&file) {
            let _ = std::fs::remove_file(&file);
            t.lines().for_each(run_action);
        }
        glib::ControlFlow::Continue
    });
}
impl MainView {
    /// Windows of detached sessions show the same state.
    fn redraw_detached(&mut self, cx: &mut Context<Self>) {
        for (_, h) in &self.detached {
            let _ = h.update(cx, |v, _, cx| cx.notify(v.entity_id()));
        }
    }
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hint = i18n("Search connections…");
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let subs = vec![
            cx.subscribe_in(&search, window, |v, _, e, window, cx| v.on_search(e, window, cx)),
            cx.observe_window_activation(window, |v, window, cx| {
                ACTIVE.set(window.is_window_active());
                if window.is_window_active() {
                    if schemes::read_desktop() {
                        v.recolor(cx);
                    }
                    v.offer_clipboard(cx);
                } else {
                    v.release_input();
                }
                cx.notify();
            }),
            cx.observe_window_appearance(window, |v, window, cx| {
                SYSTEM_DARK.set(matches!(
                    window.appearance(),
                    WindowAppearance::Dark | WindowAppearance::VibrantDark
                ));
                schemes::read_desktop();
                v.recolor(cx);
            }),
        ];
        // Keeps the cursor blinking and the clocks running.
        cx.spawn(async move |v, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(530)).await;
                let go = v.update(cx, |v, cx| {
                    if v.needs_ticks() {
                        cx.notify();
                    }
                });
                if go.is_err() {
                    break;
                }
            }
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            win: None,
            area: Area::Sidebar,
            focus,
            search,
            history_at: None,
            filter_at: point(px(0.), px(0.)),
            tree_scroll: UniformListScrollHandle::new(),
            drop_at: None,
            smart_open: HashSet::new(),
            menu: None,
            modals: vec![],
            toasts: vec![],
            next_toast: 0,
            find: None,
            overview_open: false,
            overview_filter: String::new(),
            lock_field: None,
            side_width: 320.,
            hidden: false,
            peek: false,
            pinned_header: false,
            sent_mods: Modifiers::default(),
            held: HashSet::new(),
            marked: String::new(),
            quit_ok: false,
            detached: vec![],
            _subs: subs,
        }
    }
    /// Takes over the loaded state.
    pub fn install(&mut self, w: Rc<MainWindow>, window: &mut Window, cx: &mut Context<Self>) {
        let (width, pass) = with_state(&w.state, |s| {
            let ui = &s.settings().ui;
            (if ui.remember_window_geometry { ui.sidebar_width } else { None }, ui.keyboard_passthrough)
        });
        self.side_width = rustconn_core::config::clamp_sidebar_width(width.unwrap_or(320)) as f32;
        SIDE_WIDTH.set(self.side_width);
        self.win = Some(w);
        if pass {
            self.run_action("toggle-passthrough", window, cx);
        }
        cx.notify();
    }
    fn needs_ticks(&self) -> bool {
        let Some(w) = &self.win else { return false };
        let nb = &w.terminal_notebook;
        let connecting = nb.selected_tab().is_some_and(|t| t.sessions().iter().any(|s| nb.is_connecting(*s)));
        let blinks = nb
            .get_active_terminal()
            .is_some_and(|t| t.0.last_input.get().elapsed().as_secs() < 21 && self.area == Area::Session);
        connecting || (blinks && ACTIVE.get()) || !nb.detached.borrow().is_empty()
    }
    pub fn set_sidebar_width(&mut self, width: f32) {
        self.side_width = width;
        SIDE_WIDTH.set(width);
    }
    fn recolor(&self, cx: &mut Context<Self>) {
        style::apply_theme(cx);
        self.recolor_terminals();
        cx.notify();
    }
    fn recolor_terminals(&self) {
        let Some(w) = &self.win else { return };
        let Ok(s) = w.state.try_borrow() else { return };
        let t = s.settings().terminal.clone();
        drop(s);
        crate::terminal::apply_settings_to_all(w, &t);
    }
    /// Remote desktops learn what the local clipboard holds.
    fn offer_clipboard(&self, cx: &mut Context<Self>) {
        if let Some(r) = self.active_remote() {
            r.local_clipboard(cx.read_from_clipboard().and_then(|c| c.text()));
        }
    }
    pub fn active_remote(&self) -> Option<Remote> {
        let w = self.win.as_ref()?;
        center::remote_of(w, w.terminal_notebook.get_active_session_id()?)
    }
    /// Lets go of all keys that a remote desktop knows as pressed.
    pub fn release_input(&mut self) {
        if let Some(r) = self.active_remote() {
            r.release_keys();
        }
        self.sent_mods = Modifiers::default();
        self.held.clear();
    }

    // ---- messages -----------------------------------------------------------------

    pub fn push_toast(
        &mut self,
        message: String,
        kind: ToastType,
        action: Option<(String, Rc<dyn Fn()>)>,
        cx: &mut Context<Self>,
    ) {
        self.next_toast += 1;
        let id = self.next_toast;
        self.toasts.retain(|t| t.message != message);
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
        let secs = if action.is_some() {
            10
        } else if matches!(kind, ToastType::Error | ToastType::Warning) {
            7
        } else {
            4
        };
        self.toasts.push(Toast { id, message, kind, action });
        cx.spawn(async move |v, cx| {
            cx.background_executor().timer(Duration::from_secs(secs)).await;
            let _ = v.update(cx, |v, cx| {
                v.toasts.retain(|t| t.id != id);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub fn push_alert(&mut self, d: AlertDialog, window: &mut Window, cx: &mut Context<Self>) {
        if detached::active() {
            window.activate_window();
        }
        self.release_input();
        self.menu = None;
        self.modals.push(Modal {
            mem: Mem::default(),
            dialog: Box::new(AlertView(d.clone())),
            alert: Some(d),
        });
        cx.notify();
    }
    pub fn focus_screen(&mut self, _: uuid::Uuid, window: &mut Window, cx: &mut Context<Self>) {
        self.area = Area::Session;
        self.focus.focus(window, cx);
        self.offer_clipboard(cx);
    }
    /// Moves the keyboard to the session that is shown.
    pub fn focus_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.area = Area::Session;
        self.focus.focus(window, cx);
        cx.notify();
    }
    pub fn close_top(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(m) = self.modals.last_mut() else { return false };
        if m.dialog.can_close() && m.mem.may_close(m.dialog.guarded()) {
            let mut m = self.modals.pop().expect("checked above");
            m.dialog.closed();
            self.after_modal(window, cx);
        }
        true
    }
    fn after_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modals.is_empty() && self.area != Area::Search {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    // ---- keys ------------------------------------------------------------------------

    /// Handles a key press. Returns whether it was used.
    fn key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        crate::app_lock::note_input();
        if self.menu.is_some() {
            self.menu_key(k, cx);
            cx.notify();
            return true;
        }
        if crate::app_lock::is_locked() {
            return self.lock_key(k, window, cx);
        }
        if let Some(m) = self.modals.last_mut() {
            if let Some(id) = m.mem.recording {
                if k.key == "escape" && !k.modifiers.modified() {
                    m.mem.recording = None;
                } else if let Some(a) = crate::accel::from_keystroke(k) {
                    m.mem.recording = None;
                    m.mem.inbox.push(id, form::Ev::Text(a));
                }
                cx.notify();
                return true;
            }
            let plain = !k.modifiers.modified();
            if k.key == "escape" && plain {
                self.close_top(window, cx);
                return true;
            }
            if k.key == "enter" && plain {
                if let Some(a) = &m.alert {
                    let id = a.0.default.borrow().clone();
                    if let Some(id) = id {
                        a.press(&id);
                    }
                    cx.notify();
                    return true;
                }
            }
            if m.alert.is_some() && k.key == "tab" {
                window.focus_next(cx);
                return true;
            }
            let ctrl_w = k.modifiers.control && k.key == "w";
            if ctrl_w {
                self.close_top(window, cx);
                return true;
            }
            if let Some((k2, m2)) = self.modals.last_mut().map(|m| (k.clone(), m)) {
                return m2.dialog.key(&k2);
            }
            return false;
        }
        if self.overview_open {
            return self.overview_key(k, window, cx);
        }
        let finding = self.find.as_ref().is_some_and(|b| b.focused(window));
        if finding {
            if let Some(used) = self.find_key(k, window, cx) {
                return used;
            }
            self.area = Area::Search;
        }
        if self.search.focus_handle(cx).is_focused(window) {
            self.area = Area::Search;
            if self.search_key(k, window, cx) {
                return true;
            }
        } else if self.area == Area::Search && !finding {
            self.area = Area::Sidebar;
        }
        if self.area == Area::Sidebar && self.tree_key(k, window, cx) {
            return true;
        }
        let bound = crate::accel::action_for(k);
        if PASS.get() {
            let stays = bound.as_ref().is_some_and(|a| {
                self.win.as_ref().is_some_and(|w| {
                    with_state(&w.state, |s| s.settings().keybindings.passthrough_exceptions.contains(a))
                })
            });
            if !stays && self.area == Area::Session && self.session_key(k, cx) {
                return true;
            }
            if let Some(a) = bound.filter(|_| stays) {
                self.run_action(&a, window, cx);
                return true;
            }
            return false;
        }
        let in_session = self.area == Area::Session;
        if in_session
            && let Some(r) = self.active_remote()
            && self.viewer_takes_shortcuts(&r, window)
        {
            // The remote side gets everything but the way back.
            if bound.as_deref() != Some("win.toggle-passthrough") {
                return self.session_key(k, cx);
            }
        }
        if in_session && self.fire_macro(k) {
            return true;
        }
        if let Some(a) = bound
            && !(in_session && self.terminal_keeps(&a, k))
        {
            self.release_input();
            self.run_action(&a, window, cx);
            return true;
        }
        let m = &k.modifiers;
        if m.alt && !m.control && !m.platform && k.key.len() == 1 && self.win.is_some() {
            if let Some(n) = k.key.chars().next().and_then(|c| c.to_digit(10)) {
                let nb = self.win.as_ref().map(|w| w.terminal_notebook.clone());
                if let Some(nb) = nb {
                    let at = if n == 0 { 9 } else { n as usize - 1 };
                    let key = nb.tabs.borrow().get(at).map(|t| t.key);
                    if let Some(key) = key {
                        nb.select(key);
                        return true;
                    }
                }
            }
        }
        if k.key == "f10" && !m.modified() {
            let at = point(window.viewport_size().width - px(300.), px(44.));
            let items = self.main_menu();
            self.open_menu(items, at, cx);
            return true;
        }
        if in_session {
            return self.session_key(k, cx);
        }
        false
    }
    /// Plain Ctrl combinations that belong to the shell, if the user wants so.
    fn terminal_keeps(&self, action: &str, k: &Keystroke) -> bool {
        const CONFLICTING: [&str; 9] = [
            "win.search",
            "win.command-palette",
            "win.new-connection",
            "win.close-tab",
            "win.show-history",
            "win.move-to-group",
            "win.import",
            "win.password-generator",
            "win.ssh-tunnels",
        ];
        let Some(w) = &self.win else { return false };
        let m = &k.modifiers;
        w.terminal_notebook.get_active_terminal().is_some()
            && CONFLICTING.contains(&action)
            && m.control
            && !m.shift
            && !m.alt
            && k.key.len() == 1
            && with_state(&w.state, |s| s.settings().ui.terminal_passthrough_ctrl)
    }
    fn viewer_takes_shortcuts(&self, r: &Remote, window: &Window) -> bool {
        use rustconn_core::models::RdpKeyboardHook as H;
        let hook = match r {
            Remote::Rdp(x) => x.keyboard_hook(),
            Remote::Vnc(_) => None,
        };
        match hook {
            None => self
                .win
                .as_ref()
                .is_some_and(|w| with_state(&w.state, |s| s.settings().ui.remote_desktop_auto_capture_shortcuts)),
            Some(H::Local) => false,
            Some(H::Remote) => true,
            Some(H::FullscreenOnly) => window.is_fullscreen(),
        }
    }
    /// Sends a key to the terminal or the remote desktop.
    fn session_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(w) = self.win.clone() else { return false };
        let nb = w.terminal_notebook.clone();
        if let Some(r) = self.active_remote() {
            if !r.accepts_input() {
                return false;
            }
            self.sync_modifiers(&r, k.modifiers);
            r.key(k, true);
            self.held.insert(k.key.clone());
            return true;
        }
        let Some(id) = nb.get_active_session_id() else { return false };
        let Some(t) = nb.get_terminal(id) else { return false };
        if nb.ended_session_key(id, &k.key, k.modifiers.modified()) {
            cx.notify();
            return true;
        }
        let used = term::key(&t, k);
        if used {
            cx.notify();
        }
        used
    }
    fn sync_modifiers(&mut self, r: &Remote, now: Modifiers) {
        send_modifiers(r, self.sent_mods, now);
        self.sent_mods = now;
    }
    fn overview_key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match k.key.as_str() {
            "escape" => {
                self.overview_open = false;
                self.focus_session(window, cx);
            }
            "backspace" => {
                self.overview_filter.pop();
            }
            _ => {
                if crate::accel::action_for(k).as_deref() == Some("win.tab-overview") {
                    self.overview_open = false;
                } else if let Some(c) = k.key_char.as_ref().filter(|_| !k.modifiers.control && !k.modifiers.alt) {
                    self.overview_filter.push_str(c);
                }
            }
        }
        cx.notify();
        true
    }
    fn lock_key(&mut self, k: &Keystroke, _: &mut Window, cx: &mut Context<Self>) -> bool {
        if k.key == "enter" {
            self.try_unlock(cx);
            return true;
        }
        if crate::accel::action_for(k).as_deref() == Some("app.quit") {
            crate::app::request_quit();
            return true;
        }
        false
    }
    fn try_unlock(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.lock_field.take() {
            crate::app_lock::check_password(f.read(cx).value().to_string());
        }
        cx.notify();
    }

    // ---- window ----------------------------------------------------------------------

    /// Whether the window may close now.
    fn close_request(&mut self, window: &mut Window) -> bool {
        if self.quit_ok {
            return true;
        }
        let tray = crate::tray::is_running()
            && self.win.as_ref().is_some_and(|w| {
                with_state(&w.state, |s| {
                    let ui = &s.settings().ui;
                    ui.minimize_to_tray && ui.enable_tray_icon
                })
            });
        if tray {
            if let Some(w) = &self.win {
                save_geometry(w);
                crate::window::session_restore::save_snapshot(&w.state, &w.terminal_notebook);
            }
            self.hidden = true;
            window.minimize_window();
        } else {
            crate::app::request_quit();
        }
        false
    }
    /// A part of a header that moves the window.
    pub fn drag_area(&self, id: &'static str, _: &mut Context<Self>) -> Stateful<Div> {
        drag_area(id)
    }
    fn window_controls(&self, window: &Window) -> Option<AnyElement> {
        if matches!(window.window_decorations(), Decorations::Server) && !window.is_fullscreen() {
            return None;
        }
        let full = window.is_fullscreen();
        let p = pal();
        let b = |id: &'static str, name: &str, hint: &str| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(22.))
                .rounded_full()
                .cursor_pointer()
                .map(|d| {
                    // Breeze fills the close button only.
                    if name == "x" {
                        d.bg(p.fg).hover(|s| s.bg(p.error)).child(icon(name, 14., p.header))
                    } else {
                        d.hover(|s| s.bg(p.button)).child(icon(name, 16., p.fg))
                    }
                })
                .tooltip(tip(i18n(hint)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .pl(px(8.))
                .pr(px(6.))
                .child(b("w-min", "chevron-down", "Minimize").on_click(|_, w, _| w.minimize_window()))
                .child(if full {
                    b("w-max", "minimize-2", "Leave Fullscreen").on_click(|_, w, _| w.toggle_fullscreen())
                } else {
                    b(
                        "w-max",
                        if window.is_maximized() { "diamond" } else { "chevron-up" },
                        if window.is_maximized() { "Restore" } else { "Maximize" },
                    )
                        .on_click(|_, w, _| w.zoom_window())
                })
                .child(b("w-close", "x", "Close").on_click(|_, _, _| run_action("close-window")))
                .into_any_element(),
        )
    }

    pub fn main_menu(&self) -> Vec<Item> {
        let a = Item::action;
        let Some(w) = &self.win else { return vec![] };
        let (vault, compact) = with_state(&w.state, |s| {
            (
                crate::vault_ops::vault_entries_available(&s.settings().secrets),
                s.settings().ui.compact_ui,
            )
        });
        let mut v = vec![
            a("New Connection", "new-connection"),
            a("New Connection (Advanced)…", "new-connection-advanced"),
        ];
        if vault {
            v.push(a("New Connection from Vault Entry…", "new-connection-from-vault"));
        }
        v.extend([
            a("New Group", "new-group"),
            a("Quick Connect…", "quick-connect"),
            a("Local Shell", "local-shell"),
            Item::sep(),
            Item::sub(
                "Tools",
                vec![
                    a("Snippets", "manage-snippets"),
                    a("Clusters", "manage-clusters"),
                    a("Workspaces", "manage-workspaces"),
                    a("Templates", "manage-templates"),
                    a("Variables", "manage-variables"),
                    a("Scripts", "manage-scripts"),
                    Item::sep(),
                    a("Password Generator", "password-generator"),
                    a("Wake-on-LAN…", "wake-on-lan-dialog"),
                    a("Network Scan", "network-scan"),
                    a("SSH Tunnels", "ssh-tunnels"),
                ],
            ),
            Item::sub(
                "Sessions",
                vec![
                    a("Join Shared Session…", "join-shared-session"),
                    a("Active Sessions", "show-sessions"),
                    a("Connection History", "show-history"),
                    a("Statistics", "show-statistics"),
                    a("Recordings", "manage-recordings"),
                    a("Session Logs", "show-logs"),
                ],
            ),
            Item::sep(),
            a("Import Connections…", "import"),
            a("Export Connections…", "export"),
            a("Copy Connection", "copy-connection"),
            a("Paste Connection", "paste-connection"),
            Item::sep(),
            a("Settings", "settings"),
        ]);
        if rustconn_core::can_install_here() {
            v.push(a("Components", "flatpak-components"));
        }
        v.extend([
            Item::sep(),
            a("Fullscreen", "toggle-fullscreen"),
            a("Compact Interface", "toggle-compact").check(compact),
            a("Themes…", "choose-theme"),
            a("Keyboard Passthrough", "toggle-passthrough").check(PASS.get()),
            a("Keyboard Shortcuts", "app.shortcuts"),
            a("Help", "app.help"),
            a("About Putter", "app.about"),
        ]);
        if crate::app_lock::config().is_some() {
            v.push(Item::sep());
            v.push(a("Lock", "app.lock"));
        }
        v
    }

    fn header(&mut self, merge: bool, side: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = pal();
        let Some(w) = self.win.clone() else { return div().into_any_element() };
        let nb = w.terminal_notebook.clone();
        let (quick, find) = with_state(&w.state, |s| {
            (s.settings().ui.show_header_quick_connect, s.settings().ui.show_header_search)
        });
        let (title, path) = w.header_title();
        let pill = |id: &'static str, name: &str, on: bool, warn: bool, hint: String, action: &'static str| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .h(px(26.))
                .px(px(9.))
                .rounded_full()
                .cursor_pointer()
                .bg(if warn {
                    fade(p.warn, 0.3)
                } else if on {
                    p.accent
                } else {
                    p.button
                })
                .child(icon(name, 15., if on && !warn { p.accent_fg } else { p.fg }))
                .tooltip(tip(hint))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, _| run_action(action))
        };
        let split = nb.selected_tab().filter(|t| t.is_split());
        let split_on = split.as_ref().is_some_and(|t| w.split_broadcast.borrow().contains(&t.key));
        let members = w.group_broadcast.member_count();
        let left = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .child(
                flat_button("h-side", "panel-left")
                    .when(side, |d| d.bg(p.button))
                    .tooltip(tip(with_accel("Toggle Sidebar", "toggle-sidebar")))
                    .on_click(|_, _, _| run_action("toggle-sidebar")),
            )
            .when(quick, |d| {
                d.child(
                    flat_button("h-quick", "arrow-right")
                        .tooltip(tip(with_accel("Quick Connect", "quick-connect")))
                        .on_click(|_, _, _| run_action("quick-connect")),
                )
            })
            .when(find, |d| {
                d.child(
                    flat_button("h-find", "server")
                        .tooltip(tip(with_accel("Search Connections", "command-palette")))
                        .on_click(|_, _, _| run_action("command-palette")),
                )
            })
            .when(w.busy.get(), |d| {
                d.child(
                    div().id("h-busy").px(px(6.)).child(center::spinner(16.)).tooltip(tip(i18n("Operation in progress"))),
                )
            });
        let right = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(3.))
            .when(PASS.get(), |d| {
                d.child(pill(
                    "h-pass",
                    "keyboard",
                    true,
                    true,
                    i18n("Keyboard passthrough active — click to disable"),
                    "toggle-passthrough",
                ))
            })
            .when(members > 0 || w.group_broadcast.is_active(), |d| {
                d.child(pill(
                    "h-tabs",
                    "radio-tower",
                    w.group_broadcast.is_active(),
                    false,
                    i18n("Tab Broadcast"),
                    "toggle-group-broadcast",
                ))
            })
            .when(split.is_some(), |d| {
                d.child(pill("h-split", "radio", split_on, false, i18n("Split Broadcast"), "toggle-broadcast"))
            })
            .child(
                div()
                    .id("h-shell")
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .h(px(34.))
                    .px(px(12.))
                    .rounded(R_CONTROL)
                    .bg(p.tint(0.35))
                    .border_1()
                    .border_color(p.accent)
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.tint(0.5)))
                    .child(icon("square-terminal", 16., p.fg))
                    .when(window.viewport_size().width > px(760.), |d| d.child(i18n("Shell")))
                    .tooltip(tip(with_accel("Local Shell", "local-shell")))
                    .on_click(|_, _, _| run_action("local-shell")),
            )
            .child(
                flat_button("h-right", "columns-2")
                    .tooltip(tip(with_accel("Split Right", "split-vertical")))
                    .on_click(|_, _, _| run_action("split-vertical")),
            )
            .child(
                flat_button("h-down", "rows-2")
                    .tooltip(tip(with_accel("Split Down", "split-horizontal")))
                    .on_click(|_, _, _| run_action("split-horizontal")),
            )
            .child(
                flat_button("h-set", "settings")
                    .tooltip(tip(with_accel("Settings", "settings")))
                    .on_click(|_, _, _| run_action("settings")),
            )
            .child(menu_button("h-menu", "menu", format!("{} (F10)", i18n("Main Menu")), cx, |v| v.main_menu()))
            .when(window.is_fullscreen(), |d| {
                d.child(
                    flat_button("h-pin", "pin")
                        .when(self.pinned_header, |d| d.bg(p.button))
                        .tooltip(tip(i18n("Keep Header Bar Visible")))
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.pinned_header = !v.pinned_header;
                            cx.notify();
                        })),
                )
            })
            .children(self.window_controls(window));
        let middle = if merge {
            let strip = self.tab_strip(cx);
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .gap(px(4.))
                .child(strip)
                .child(self.tab_bar_buttons())
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .items_center()
                .child(div().max_w_full().truncate().font_weight(FontWeight::BOLD).child(title.clone()))
                .when(!path.is_empty(), |d| {
                    d.child(div().max_w_full().truncate().text_size(px(12.)).text_color(p.dim).child(path))
                })
                .into_any_element()
        };
        window.set_window_title(&title);
        self.drag_area("header", cx)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(47.))
            .px(px(6.))
            .bg(p.header)
            .border_b_1()
            .border_color(p.line)
            .child(left)
            .child(middle)
            .child(right)
            .into_any_element()
    }

    fn banner(&self, id: &'static str, b: &Banner) -> Option<AnyElement> {
        if !b.revealed.get() {
            return None;
        }
        let action = b.action.borrow().clone();
        let button = b.button.borrow().clone();
        let bar = self.banner_bar(id, b.title.borrow().clone());
        Some(
            bar.when_some(button, |d, label| {
                d.child(text_button(style_id(id), &label, Look::Default, true).on_click(move |_, _, _| {
                    match &action {
                        Some(a) => run_action(a),
                        None => run_action(&format!("hide-banner::{id}")),
                    }
                }))
            })
            .into_any_element(),
        )
    }
    fn banner_bar(&self, id: &'static str, text: String) -> Stateful<Div> {
        let p = pal();
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .px(px(12.))
            .py(px(6.))
            .bg(fade(p.accent, 0.18))
            .border_b_1()
            .border_color(p.line)
            .child(div().min_w_0().font_weight(FontWeight::BOLD).child(text))
    }

    fn lock_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = pal();
        let busy = crate::app_lock::is_busy();
        if self.lock_field.is_none() {
            let hint = i18n("Password");
            let f = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(hint));
            f.focus_handle(cx).focus(window, cx);
            self.lock_field = Some(f);
        }
        let field = self.lock_field.clone().expect("set above");
        let controls = self.window_controls(window);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.window)
            .child(self.drag_area("lock-header", cx).flex().justify_end().items_center().h(px(47.)).children(controls))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap(px(16.))
                    .child(icon("lock", 72., p.dim))
                    .child(
                        div()
                            .text_size(px(26.))
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .child(i18n("RustConn Is Locked")),
                    )
                    .child(
                        div()
                            .w(px(300.))
                            .h(px(38.))
                            .flex()
                            .items_center()
                            .px(px(8.))
                            .rounded(R_CONTROL)
                            .bg(p.button)
                            .child(
                                gpui_kit::component::input::Input::new(&field)
                                    .appearance(false)
                                    .disabled(busy)
                                    .w_full(),
                            ),
                    )
                    .children(crate::app_lock::message().map(|m| {
                        div().max_w(px(420.)).text_center().text_color(p.error).child(m)
                    }))
                    .child(
                        text_button(1, &i18n("Unlock"), Look::Suggested, !busy)
                            .on_click(cx.listener(|v, _, _, cx| v.try_unlock(cx))),
                    ),
            )
            .into_any_element()
    }

    fn toasts(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal();
        div()
            .absolute()
            .bottom(px(22.))
            .left_0()
            .right_0()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .children(self.toasts.iter().map(|t| {
                let id = t.id;
                let (name, color) = match t.kind {
                    ToastType::Info => ("info", p.accent_text),
                    ToastType::Success => ("circle-check", p.ok),
                    ToastType::Warning => ("triangle-alert", p.warn),
                    ToastType::Error => ("circle-x", p.error),
                };
                div()
                    .id(("toast", id))
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .max_w(px(620.))
                    .pl(px(16.))
                    .pr(px(8.))
                    .py(px(7.))
                    .rounded(R_DIALOG)
                    .bg(p.popover)
                    .border_1()
                    .border_color(p.line)
                    .shadow_lg()
                    .child(icon(name, 16., color))
                    .child(div().min_w_0().child(t.message.clone()))
                    .when_some(t.action.clone(), |d, (label, f)| {
                        d.child(text_button(id, &label, Look::Default, true).on_click(cx.listener(
                            move |v, _, _, cx| {
                                v.toasts.retain(|t| t.id != id);
                                f();
                                cx.notify();
                            },
                        )))
                    })
                    .child(round_button(("toast-x", id), "x").on_click(cx.listener(move |v, _, _, cx| {
                        v.toasts.retain(|t| t.id != id);
                        cx.notify();
                    })))
            }))
    }

    fn draw_modals(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut stack = std::mem::take(&mut self.modals);
        let mut out = Vec::new();
        let mut focus = None;
        let top = stack.len();
        let mut kept = Vec::new();
        for (i, mut m) in stack.drain(..).enumerate() {
            let Drawn { element, close, opened, focus: f } = Form::dialog(window, cx, &mut m.mem, &mut *m.dialog);
            if close {
                m.dialog.closed();
                continue;
            }
            if i + 1 == top {
                focus = f.or_else(|| opened.then(|| self.focus.clone()));
            }
            let size = window.viewport_size();
            let at = m.mem.place.offset(size);
            // Who moves a dialog away wants to see what is behind it.
            let shade = match pal().dark {
                _ if m.mem.place.moved() => 0.,
                true => 0.45,
                false => 0.25,
            };
            let (moving, dropped) = (m.mem.place.clone(), m.mem.place.clone());
            out.push(
                div()
                    .id(("modal", i))
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(fade(gpui_kit::black(), shade))
                    .on_mouse_move(cx.listener(move |_, e: &MouseMoveEvent, window, cx| {
                        if e.pressed_button != Some(MouseButton::Left) {
                            moving.release();
                        } else if moving.drag(e.position, window.viewport_size()) {
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(MouseButton::Left, move |_, _, _| dropped.release())
                    .child(
                        div()
                            .absolute()
                            .left(at.x)
                            .top(at.y)
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(element),
                    )
                    .into_any_element(),
            );
            kept.push(m);
        }
        let ended = top > 0 && kept.is_empty();
        // The dialog below was drawn before the one above it saved.
        if kept.len() < top
            && let Some(m) = kept.last_mut()
        {
            m.mem.focus_again();
            post(|_, _, cx| cx.notify());
        }
        kept.append(&mut self.modals);
        self.modals = kept;
        if let Some(f) = focus {
            f.focus(window, cx);
        }
        if ended {
            self.after_modal(window, cx);
        }
        out
    }
    fn resize_edges(&self, window: &Window) -> Vec<AnyElement> {
        resize_edges(window)
    }
}
/// The borders that resize a window without a frame from the system.
pub fn resize_edges(window: &Window) -> Vec<AnyElement> {
    if window.is_maximized() || window.is_fullscreen() || matches!(window.window_decorations(), Decorations::Server)
    {
        return vec![];
    }
    use ResizeEdge as E;
    const T: f32 = 5.;
    const C: f32 = 14.;
    let e = |i: usize, d: Div, edge: E, c: CursorStyle| {
        d.id(("edge", i))
            .absolute()
            .cursor(c)
            .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                cx.stop_propagation();
                w.start_window_resize(edge);
            })
            .into_any_element()
    };
    vec![
        e(0, div().top_0().left_0().right_0().h(px(T)), E::Top, CursorStyle::ResizeUpDown),
        e(1, div().bottom_0().left_0().right_0().h(px(T)), E::Bottom, CursorStyle::ResizeUpDown),
        e(2, div().top_0().bottom_0().left_0().w(px(T)), E::Left, CursorStyle::ResizeLeftRight),
        e(3, div().top_0().bottom_0().right_0().w(px(T)), E::Right, CursorStyle::ResizeLeftRight),
        e(4, div().top_0().left_0().size(px(C)), E::TopLeft, CursorStyle::ResizeUpLeftDownRight),
        e(5, div().top_0().right_0().size(px(C)), E::TopRight, CursorStyle::ResizeUpRightDownLeft),
        e(6, div().bottom_0().left_0().size(px(C)), E::BottomLeft, CursorStyle::ResizeUpRightDownLeft),
        e(7, div().bottom_0().right_0().size(px(C)), E::BottomRight, CursorStyle::ResizeUpLeftDownRight),
    ]
}
/// A part of a header that moves the window.
pub fn drag_area(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, |e, window, _| {
            if e.click_count == 2 {
                window.zoom_window();
            } else {
                MOVE_FROM.set(Some(e.position));
            }
        })
        // A press on a button in the header is still a click, so the move
        // starts with the pointer.
        .on_mouse_move(|e, window, _| {
            let Some(from) = MOVE_FROM.get() else { return };
            if e.pressed_button != Some(MouseButton::Left) {
                MOVE_FROM.set(None);
            } else if (e.position - from).magnitude() > 4. {
                MOVE_FROM.set(None);
                window.start_window_move();
            }
        })
        .on_mouse_down(MouseButton::Right, |e, window, cx| {
            cx.stop_propagation();
            window.show_window_menu(e.position);
        })
}
/// Presses and releases the modifiers that changed.
fn send_modifiers(r: &Remote, old: Modifiers, now: Modifiers) {
    for (was, is, key) in [
        (old.control, now.control, "control"),
        (old.shift, now.shift, "shift"),
        (old.alt, now.alt, "alt"),
        (old.platform, now.platform, "platform"),
    ] {
        if was != is {
            let k = Keystroke { modifiers: now, key: key.into(), key_char: None };
            r.key(&k, is);
        }
    }
}
fn style_id(s: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

impl Render for MainView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal();
        MENU_OPEN.set(self.menu.is_some());
        let size = window.viewport_size();
        let full = window.is_fullscreen();
        if !full {
            LAST_SIZE.set(Some((size, window.is_maximized())));
        }
        SCALE.set(window.scale_factor());
        window.set_rem_size(px(14.));
        let round = !window.is_maximized() && !full && matches!(window.window_decorations(), Decorations::Client { .. });
        let root = div()
            .id("root")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .bg(p.window)
            .text_color(p.fg)
            .text_size(px(14.))
            .line_height(px(20.))
            .overflow_hidden()
            .when(round, |d| d.border_1().border_color(p.line));
        if crate::app_lock::is_locked() {
            let page = self.lock_page(window, cx);
            return root.child(page).children(self.resize_edges(window)).into_any_element();
        }
        self.lock_field = None;
        let Some(w) = self.win.clone() else {
            let controls = self.window_controls(window);
            return root
                .flex_col()
                .child(self.drag_area("empty", cx).flex().justify_end().items_center().h(px(47.)).children(controls))
                .child(div().flex_1().flex().items_center().justify_center().child(center::spinner(32.)))
                .into_any_element();
        };
        let (compact, resizable) = with_state(&w.state, |s| {
            (s.settings().ui.compact_ui, schemes::sidebar_drag())
        });
        let narrow = size.width < px(680.);
        OVERLAY.set(narrow);
        let show_side = w.sidebar.visible.get();
        let merge = (compact && !narrow) || full;
        let hide_header = full && !self.pinned_header && !self.peek;
        let header = (!hide_header).then(|| self.header(merge, show_side, window, cx));
        let tabs = (!merge && !w.terminal_notebook.tabs.borrow().is_empty()).then(|| {
            let strip = self.tab_strip(cx);
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .h(px(40.))
                .px(px(6.))
                .bg(p.header)
                .border_b_1()
                .border_color(p.line)
                .child(strip)
                .child(self.tab_bar_buttons())
        });
        let gb = w.group_broadcast.is_active().then(|| {
            let n = w.group_broadcast.member_count().to_string();
            self.banner_bar("b-group", i18n_f("Tab Broadcast active — keystrokes mirrored to {} sessions", &[&n]))
                .child(
                    text_button(77, &i18n("Stop"), Look::Default, true)
                        .on_click(|_, _, _| run_action("toggle-group-broadcast")),
                )
        });
        let banners: Vec<AnyElement> = [
            self.banner("config", &w.config_banner),
            self.banner("sync", &w.sync_banner),
            self.banner("secret", &w.secret_banner),
            self.banner("crash", &w.crash_banner),
            self.banner("touch", &w.touch_banner),
        ]
        .into_iter()
        .flatten()
        .collect();
        self.draw_find(window, cx);
        let content = if self.overview_open { self.overview(cx) } else { self.content(window, cx) };
        let side_width = self.side_width.min(f32::from(size.width) - 60.);
        let sidebar = (show_side && !narrow).then(|| {
            let bar = self.render_sidebar(side_width, window, cx);
            div()
                .relative()
                .flex()
                .flex_none()
                .h_full()
                .child(bar)
                .when(resizable && !narrow, |d| {
                    d.child(
                        div()
                            .id("side-edge")
                            .occlude()
                            .absolute()
                            .right(px(0.))
                            .top_0()
                            .bottom_0()
                            .w(px(6.))
                            .cursor_col_resize()
                            .hover(|s| s.border_r_2().border_color(pal().accent))
                            .on_drag(DragSide, |d, _, _, cx| cx.new(|_| d.clone())),
                    )
                })
        });
        let ime = self.ime_target(cx);
        let center = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(!full, |d| d.children(header))
            .children(banners)
            .children(gb)
            .children(tabs)
            .child(div().flex_1().min_h_0().relative().child(content).children(ime))
            .child(self.toasts(cx));
        let overlay_open = narrow && show_side;
        let modals = self.draw_modals(window, cx);
        let menu = self.render_menu(cx);
        let full_header = full.then(|| self.full_header(window, cx, hide_header, merge, show_side)).flatten();
        root.when(!narrow, |d| d.children(sidebar_opt(&sidebar.is_some(), sidebar)))
            .child(center)
            .when(overlay_open, |d| {
                let bar = self.render_sidebar(side_width, window, cx);
                d.child(
                    div()
                        .id("side-shade")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(fade(gpui_kit::black(), 0.3))
                        .on_click(|_, _, _| close_overlay_sidebar()),
                )
                .child(div().id("side-over").absolute().top_0().bottom_0().left_0().occlude().shadow_xl().child(bar))
            })
            .children(full_header)
            .children(modals)
            .children(menu)
            .children(self.resize_edges(window))
            .on_drag_move::<DragSide>(cx.listener(|v, e: &DragMoveEvent<DragSide>, _, cx| {
                let x = f32::from(e.event.position.x) as i32;
                v.side_width = rustconn_core::config::clamp_sidebar_width(x) as f32;
                SIDE_WIDTH.set(v.side_width);
                cx.notify();
            }))
            .on_drop::<DragSide>(cx.listener(|v, _, _, _| {
                if let Some(w) = &v.win {
                    let width = v.side_width as i32;
                    actions::change_settings(w, |s| s.ui.sidebar_width = Some(width));
                }
            }))
            .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, _, cx| {
                crate::app_lock::note_input();
                if full {
                    let peek = e.position.y < px(if v.peek { 90. } else { 2. });
                    if peek != v.peek {
                        v.peek = peek;
                        cx.notify();
                    }
                }
            }))
            .on_key_up(cx.listener(|v, e: &KeyUpEvent, _, _| {
                if v.held.remove(&e.keystroke.key)
                    && let Some(r) = v.active_remote()
                {
                    r.key(&e.keystroke, false);
                }
            }))
            .on_modifiers_changed(cx.listener(|v, e: &ModifiersChangedEvent, _, cx| {
                if v.area == Area::Session
                    && v.modals.is_empty()
                    && v.menu.is_none()
                    && let Some(r) = v.active_remote().filter(Remote::accepts_input)
                {
                    v.sync_modifiers(&r, e.modifiers);
                }
                cx.notify();
            }))
            .into_any_element()
    }
}
fn sidebar_opt<T>(_: &bool, s: Option<T>) -> Option<T> {
    s
}
impl MainView {
    fn full_header(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        hide: bool,
        merge: bool,
        side: bool,
    ) -> Option<AnyElement> {
        if hide {
            return None;
        }
        let h = self.header(merge, side, window, cx);
        Some(div().absolute().top_0().left_0().right_0().occlude().shadow_lg().child(h).into_any_element())
    }
    /// An invisible element that receives composed text for the terminal.
    fn ime_target(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let w = self.win.as_ref()?;
        w.terminal_notebook.get_active_terminal()?;
        if self.area != Area::Session || !self.modals.is_empty() || self.menu.is_some() {
            return None;
        }
        let (view, focus) = (cx.entity(), self.focus.clone());
        let p = pal();
        let marked = self.marked.clone();
        Some(
            div()
                .absolute()
                .inset_0()
                .child(
                    canvas(
                        |_, _, _| {},
                        move |b, _, window, cx| {
                            window.handle_input(&focus, ElementInputHandler::new(b, view), cx);
                        },
                    )
                    .size_full(),
                )
                .when(!marked.is_empty(), |d| {
                    d.child(
                        div()
                            .absolute()
                            .bottom(px(8.))
                            .left(px(8.))
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(R_CONTROL)
                            .bg(p.popover)
                            .child(marked),
                    )
                })
                .into_any_element(),
        )
    }
}

impl EntityInputHandler for MainView {
    fn text_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        _: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        (!self.marked.is_empty()).then(|| 0..self.marked.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked.clear();
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked.clear();
        if let Some(t) = self.win.as_ref().and_then(|w| w.terminal_notebook.get_active_terminal()) {
            t.feed_child(text.as_bytes());
        }
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = text.to_string();
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        b: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let t = self.win.as_ref()?.terminal_notebook.get_active_terminal()?;
        let (col, row) = t.cursor_position();
        let (w, h) = t.0.cell_px.get();
        let row = (row - t.first_visible_row()).max(0);
        let at = b.origin + point(px(col as f32 * w), px(row as f32 * h));
        Some(Bounds::new(at, size(px(w), px(h))))
    }
    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}
