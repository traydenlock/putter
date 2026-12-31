//! The right side of the window: tabs, their panes and what a pane shows.
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;

use super::form::text_button;
use super::menus::Item;
use super::remote::Remote;
use super::sidebar::{connection_icon, copy_items, item_icon};
use super::style::{R_CARD, R_CONTROL, fade, hex, icon, pal, tip};
use super::{Area, Look, MainView, flat_button, run_action, term, with_accel};
use crate::i18n::{i18n, i18n_f};
use crate::split_view::{Node, PaneId};
use crate::state::with_state;
use crate::terminal::{LOCAL_SHELL_PROTOCOL, Tab, TabKind, playback::PlaybackState};
use crate::vte4::Terminal;
use crate::window::MainWindow;

pub type Press = Rc<dyn Fn(&mut Window, &mut App)>;
const SPLIT_COLORS: [u32; 6] = [0x3584e4, 0x26a269, 0xe66100, 0xc061cb, 0x2190a4, 0xed333b];

/// A tab that is dragged to another place.
#[derive(Clone)]
pub struct DragTab {
    pub key: u64,
    pub session: Option<Uuid>,
    title: String,
}
impl Render for DragTab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = pal();
        div()
            .px(px(12.))
            .py(px(6.))
            .rounded(R_CONTROL)
            .bg(p.popover)
            .text_color(p.fg)
            .text_size(px(14.))
            .shadow_md()
            .child(self.title.clone())
    }
}
/// The line between two panes while it is moved.
#[derive(Clone)]
pub struct DragSplit(pub u64);
impl Render for DragSplit {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

thread_local! {
    /// The session whose toolbar is open.
    static TOOLBAR: Cell<Option<Uuid>> = const { Cell::new(None) };
}

/// The remote desktop of a session.
pub fn remote_of(w: &MainWindow, id: Uuid) -> Option<Remote> {
    let nb = &w.terminal_notebook;
    nb.get_rdp_widget(id).map(Remote::Rdp).or_else(|| nb.get_vnc_widget(id).map(Remote::Vnc))
}

fn spin(size: f32, color: Hsla) -> impl IntoElement {
    icon("loader-circle", size, color).with_animation(
        "spin",
        Animation::new(Duration::from_secs(1)).repeat(),
        |s, t| s.with_transformation(Transformation::rotate(percentage(t))),
    )
}
pub fn spinner(size: f32) -> impl IntoElement {
    spin(size, pal().fg)
}

// ---- one session ---------------------------------------------------------------

/// Everything a session shows. Used by panes and by windows of their own.
pub fn session_view(w: &Rc<MainWindow>, id: Uuid, focused: bool, on_press: Press) -> AnyElement {
    let nb = &w.terminal_notebook;
    if let Some(t) = nb.get_terminal(id) {
        return terminal_page(w, id, &t, focused, on_press);
    }
    if let Some(r) = remote_of(w, id) {
        let external = match &r {
            Remote::Rdp(x) => x.is_connected() && !x.is_embedded(),
            Remote::Vnc(x) => x.is_external(),
        };
        if external {
            return external_page(w, id, matches!(r, Remote::Rdp(_)));
        }
        return remote_page(w, id, &r, on_press);
    }
    external_page(w, id, nb.get_session_info(id).is_some_and(|i| i.protocol == "rdp"))
}

fn terminal_page(w: &Rc<MainWindow>, id: Uuid, t: &Terminal, focused: bool, on_press: Press) -> AnyElement {
    let p = pal();
    let nb = &w.terminal_notebook;
    let bar = w.monitoring.get_bar(id).filter(|b| !b.is_stopped()).map(|b| b.parts()).unwrap_or_default();
    let banner = nb.banners.borrow().get(&id).cloned();
    let connecting = nb.is_connecting(id) && !nb.is_session_disconnected(id);
    let waited = nb
        .session_started_at(id)
        .is_some_and(|t| (chrono::Utc::now() - t).num_milliseconds() > 400);
    let name = nb.get_session_info(id).map(|i| i.host.filter(|h| !h.is_empty()).unwrap_or(i.name)).unwrap_or_default();
    let drop_target = t.clone();
    div()
        .flex()
        .flex_col()
        .size_full()
        .children(super::dialogs::find::shown(id))
        .child(
            div()
                .id(("term", id.as_u64_pair().0))
                .relative()
                .flex_1()
                .min_h_0()
                .child(term::view(t, focused, on_press))
                .on_drop::<ExternalPaths>(move |paths, _, _| {
                    let quoted: Vec<String> = paths
                        .paths()
                        .iter()
                        .map(|p| shell_words::quote(&p.to_string_lossy()).into_owned())
                        .collect();
                    drop_target.paste_text(&format!("{} ", quoted.join(" ")));
                })
                .when(connecting && waited, |d| {
                    d.child(
                        div().absolute().inset_0().flex().items_center().justify_center().child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .px(px(20.))
                                .py(px(14.))
                                .rounded(R_CARD)
                                .bg(p.popover)
                                .shadow_lg()
                                .child(spinner(18.))
                                .child(i18n_f("Connecting to {}…", &[&name])),
                        ),
                    )
                }),
        )
        .when_some(banner, |d, b| {
            let title = b.message.clone().unwrap_or_else(|| {
                if b.login.is_some() { i18n("Sign-in expired") } else { i18n("Session disconnected") }
            });
            let sub = b.status.clone().unwrap_or_else(|| {
                if b.armed {
                    i18n(if b.login.is_some() {
                        "Press Enter again to log in"
                    } else {
                        "Press Enter again to reconnect"
                    })
                } else {
                    i18n("Press R to reconnect, Q or Ctrl+D to close")
                }
            });
            let (n1, n2) = (nb.clone(), nb.clone());
            let key = id.as_u64_pair().0;
            d.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(12.))
                    .px(px(14.))
                    .py(px(8.))
                    .bg(p.header)
                    .border_t_1()
                    .border_color(p.line)
                    .child(icon("unplug", 18., p.warn))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::BOLD).child(title))
                            .child(div().text_size(px(12.5)).text_color(p.dim).child(sub)),
                    )
                    .when_some(b.login.clone(), |d, l| {
                        d.child(
                            text_button(key, &i18n_f("Log In to {}", &[l.provider_name()]), Look::Suggested, true)
                                .on_click(move |_, _, _| n1.run_suggested(id)),
                        )
                    })
                    .child(
                        text_button(
                            key.wrapping_add(1),
                            &i18n("Reconnect"),
                            if b.login.is_some() { Look::Default } else { Look::Suggested },
                            true,
                        )
                        .on_click(move |_, _, _| n2.reconnect_now(id)),
                    ),
            )
        })
        .when(!bar.is_empty(), |d| {
            d.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(16.))
                    .h(px(26.))
                    .px(px(10.))
                    .overflow_hidden()
                    .bg(p.header)
                    .border_t_1()
                    .border_color(p.line)
                    .text_size(px(12.))
                    .children(bar.into_iter().enumerate().map(|(i, m)| {
                        let hint = m.tooltip.clone().unwrap_or_else(|| m.label.clone());
                        div()
                            .id(("metric", i))
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .when(m.stretch, |d| d.flex_1().min_w_0())
                            .when(!m.stretch, |d| d.flex_none())
                            .child(icon(m.icon, 13., p.dim))
                            .when_some(m.level, |d, l| {
                                let c = if l > 90. {
                                    p.error
                                } else if l > 70. {
                                    p.warn
                                } else {
                                    p.accent
                                };
                                d.child(div().text_color(p.dim).child(m.label.clone())).child(
                                    div()
                                        .w(px(56.))
                                        .h(px(6.))
                                        .rounded_full()
                                        .bg(fade(p.fg, 0.15))
                                        .child(div().h_full().rounded_full().bg(c).w(relative(l / 100.))),
                                )
                            })
                            .child(div().truncate().child(m.text))
                            .tooltip(tip(hint))
                    })),
            )
        })
        .into_any_element()
}

fn external_page(w: &Rc<MainWindow>, id: Uuid, rdp: bool) -> AnyElement {
    let p = pal();
    let nb = &w.terminal_notebook;
    let name = nb.get_session_info(id).map(|i| i.name).unwrap_or_default();
    let nb = nb.clone();
    let key = |k: &str, t: &str| {
        div()
            .flex()
            .gap(px(14.))
            .child(div().w(px(130.)).text_right().font_weight(FontWeight::BOLD).child(k.to_string()))
            .child(i18n(t))
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .child(icon("app-window", 80., p.dim))
        .child(
            div()
                .text_size(px(24.))
                .font_weight(FontWeight::EXTRA_BOLD)
                .child(i18n("Session running in separate window")),
        )
        .child(div().text_color(p.dim).child(name))
        .when(rdp, |d| {
            d.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .py(px(10.))
                    .child(key("Ctrl+Alt+Enter", "Toggle Fullscreen"))
                    .child(key("Right Ctrl", "Release keyboard/mouse grab"))
                    .child(key("Ctrl+Alt+C", "Toggle remote control (assistance)")),
            )
        })
        .child(div().text_color(p.dim).child(i18n("This tab will close automatically when the session ends")))
        .child(
            text_button(id.as_u64_pair().1, &i18n("Disconnect"), Look::Destructive, true)
                .on_click(move |_, _, _| nb.close_tab(id)),
        )
        .into_any_element()
}

fn remote_menu(r: &Remote) -> Vec<Item> {
    let on = r.accepts_input();
    let mut v = Vec::new();
    let x = r.clone();
    v.push(Item::call(i18n("Send Ctrl+Alt+Del"), move || x.send_ctrl_alt_del()).enabled(on));
    v.push(Item::sep());
    v.push(Item::head(i18n("Autotype")));
    let x = r.clone();
    v.push(
        Item::call(i18n("Type Clipboard"), move || {
            let x = x.clone();
            super::read_clipboard(move |t| {
                if let Some(t) = t {
                    x.type_text(&t);
                }
            });
        })
        .enabled(on),
    );
    let x = r.clone();
    v.push(
        Item::call(i18n("Type Text…"), move || super::dialogs::type_text(x.clone())).enabled(on),
    );
    let x = r.clone();
    v.push(Item::sep());
    v.push(
        Item::call(i18n("View Only"), move || x.set_view_only(!x.view_only())).check(r.view_only()),
    );
    let Remote::Rdp(rdp) = r else { return v };
    if rdp.server_os() == rustconn_core::models::RdpServerOs::Linux {
        return v;
    }
    let mut scripts = vec![Item::head(i18n("Shell Launchers"))];
    for (label, command) in [
        ("PowerShell", "powershell"),
        ("PowerShell (Admin)", "powershell -Command \"Start-Process powershell -Verb RunAs\""),
        ("CMD", "cmd"),
        ("CMD (Admin)", "powershell -Command \"Start-Process cmd -Verb RunAs\""),
    ] {
        let x = rdp.clone();
        scripts.push(Item::call(i18n(label), move || x.run_dialog(command)).enabled(on));
    }
    let own = rdp.scripts();
    if !own.is_empty() {
        scripts.push(Item::sep());
        scripts.push(Item::head(i18n("Scripts")));
        for s in own {
            let x = rdp.clone();
            scripts.push(Item::call(s.name.clone(), move || x.run_script(&s)).enabled(on));
        }
    }
    let mut admin = Vec::new();
    let mut group = None;
    for a in rustconn_core::rdp_client::quick_actions::QUICK_ACTIONS {
        if group.is_some_and(|g| g != a.group) {
            admin.push(Item::sep());
        }
        group = Some(a.group);
        let x = rdp.clone();
        admin.push(Item::call(i18n(a.label), move || x.quick_action(a.id)).icon(a.icon).enabled(on));
    }
    v.push(Item::sep());
    v.push(Item::sub("Scripts", scripts));
    v.push(Item::sub("Windows Admin Tools", admin));
    v
}

fn remote_page(w: &Rc<MainWindow>, id: Uuid, r: &Remote, on_press: Press) -> AnyElement {
    use rustconn_core::config::SessionToolbarHandlePosition as At;
    let p = pal();
    let (hover, place) = with_state(&w.state, |s| {
        let ui = &s.settings().ui;
        (ui.reveal_session_toolbar_on_hover, ui.session_toolbar_handle_position)
    });
    let key = id.as_u64_pair().0;
    let (connecting, ended, message, status, enabled, files) = match r {
        Remote::Rdp(x) => (
            x.state() == crate::embedded_rdp::RdpConnectionState::Connecting,
            x.is_disconnected(),
            x.0.banner.borrow().clone(),
            x.status(),
            x.toolbar_enabled(),
            x.offered_file_count(),
        ),
        Remote::Vnc(x) => {
            let s = x.state();
            (
                s.is_connecting() || s.is_authenticating(),
                s.is_disconnected() || s.is_error(),
                s.is_error().then(|| s.to_string()),
                None,
                x.toolbar_enabled(),
                0,
            )
        }
    };
    let has_picture = r.screen().frame.borrow().has_data();
    let open = TOOLBAR.get() == Some(id);
    let on = r.accepts_input();
    let bar = open.then(|| {
        let b = |n: usize, name: &str, hint: &str, on: bool| {
            super::flat_button(("rtb", key.wrapping_add(n as u64)), name)
                .tooltip(tip(i18n(hint)))
                .when(!on, |d| d.opacity(0.4))
        };
        let (r1, r2, r3, r5, r6) = (r.clone(), r.clone(), r.clone(), r.clone(), r.clone());
        let actual = r.screen().actual_size.get();
        div()
            .flex()
            .items_center()
            .gap(px(2.))
            .p(px(3.))
            .rounded(R_CARD)
            .bg(fade(p.popover, 0.96))
            .border_1()
            .border_color(p.line)
            .shadow_md()
            .when_some(status.clone(), |d, s| d.child(div().px(px(8.)).text_size(px(12.5)).child(s)))
            .child(
                b(1, "copy", "Copy remote clipboard to local", true)
                    .on_click(move |_, _, _| r1.copy_remote_clipboard()),
            )
            .child(
                b(2, "clipboard-paste", "Paste from local clipboard to remote session", on)
                    .on_click(move |_, _, _| r2.paste_local_clipboard()),
            )
            .when(files > 0, |d| {
                let Remote::Rdp(x) = r.clone() else { return d };
                d.child(
                    text_button(
                        key.wrapping_add(3),
                        &i18n_f("Save {} Files", &[&files.to_string()]),
                        Look::Default,
                        true,
                    )
                    .on_click(move |_, _, _| {
                        let x = x.clone();
                        super::choose_paths(true, false, move |p| {
                            if let Some(dir) = p.into_iter().next() {
                                x.save_files_to(dir);
                            }
                        });
                    }),
                )
            })
            .when_some(if let Remote::Rdp(x) = r { Some(x.clone()) } else { None }, |d, x| {
                d.child(
                    b(4, "scan", "Fit resolution to window", !actual && on)
                        .on_click(move |_, _, _| x.fit_resolution()),
                )
            })
            .child(
                b(5, "ratio", "Actual Size", true).when(actual, |d| d.bg(p.button)).on_click(move |_, _, _| {
                    let s = r3.screen();
                    s.actual_size.set(!s.actual_size.get());
                    s.pan.set((0., 0.));
                    super::refresh();
                }),
            )
            .child(
                b(6, "eye", "View Only", true)
                    .when(r.view_only(), |d| d.bg(p.button))
                    .on_click(move |_, _, _| r5.set_view_only(!r5.view_only())),
            )
            .child(b(7, "ellipsis-vertical", "More actions", true).on_click(move |e, _, _| {
                let (items, at) = (remote_menu(&r6), e.position() + point(px(-12.), px(14.)));
                super::post(move |v, _, cx| v.open_menu(items, at, cx));
            }))
    });
    let bottom = matches!(place, At::BottomCentre | At::BottomLeft | At::BottomRight);
    let handle = div()
        .id(("rhandle", key))
        .absolute()
        .left_0()
        .right_0()
        .when(bottom, |d| d.bottom_0())
        .when(!bottom, |d| d.top_0())
        .flex()
        .map(|d| match place {
            At::TopLeft | At::BottomLeft => d.justify_start(),
            At::TopRight | At::BottomRight => d.justify_end(),
            _ => d.justify_center(),
        })
        .child(
            div()
                .id(("rhandle2", key))
                .px(px(6.))
                .py(px(3.))
                .when_some(bar, |d, b| d.occlude().child(b))
                .when(!open, |d| {
                    d.child(div().w(px(64.)).h(px(7.)).rounded_full().bg(fade(p.fg, 0.35)).cursor_pointer())
                        .on_click(move |_, _, _| {
                            TOOLBAR.set(Some(id));
                            super::refresh();
                        })
                })
                .on_hover(move |inside, _, _| {
                    let now = TOOLBAR.get() == Some(id);
                    if *inside && hover && !now {
                        TOOLBAR.set(Some(id));
                        super::refresh();
                    } else if !*inside && now {
                        TOOLBAR.set(None);
                        super::refresh();
                    }
                }),
        );
    let again = r.clone();
    let drop_to = r.clone();
    let host = match r {
        Remote::Rdp(x) => x.host(),
        Remote::Vnc(x) => x.host(),
    };
    div()
        .id(("remote", key))
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .bg(gpui_kit::black())
        .child(div().flex_1().min_h_0().child(super::remote::view(r, on_press)))
        .on_drop::<ExternalPaths>(move |paths, _, _| {
            if let Remote::Rdp(x) = &drop_to {
                x.offer_files(paths.paths().to_vec());
            }
        })
        .when(connecting && !has_picture, |d| {
            d.child(
                div().absolute().inset_0().flex().items_center().justify_center().child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(20.))
                        .py(px(14.))
                        .rounded(R_CARD)
                        .bg(p.popover)
                        .child(spinner(18.))
                        .child(i18n_f("Connecting to {}…", &[&host])),
                ),
            )
        })
        .when(ended || message.is_some(), |d| {
            let title = message.clone().unwrap_or_else(|| i18n("Session disconnected"));
            d.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(12.))
                    .px(px(14.))
                    .py(px(8.))
                    .bg(p.header)
                    .child(icon("unplug", 18., p.warn))
                    .child(div().flex_1().min_w_0().font_weight(FontWeight::BOLD).child(title))
                    .child(
                        text_button(key.wrapping_add(20), &i18n("Reconnect"), Look::Suggested, true).on_click(
                            move |_, _, _| match &again {
                                Remote::Rdp(x) => x.request_reconnect(),
                                Remote::Vnc(x) => x.request_reconnect(),
                            },
                        ),
                    ),
            )
        })
        .when(enabled && !ended, |d| d.child(handle))
        .into_any_element()
}

// ---- tabs and panes ----------------------------------------------------------------

/// How a tab is called and marked.
struct TabFace {
    title: String,
    icon: String,
    protocol: String,
    tip: String,
    loading: bool,
    attention: bool,
    ended: bool,
    notice: Option<(String, String)>,
    pinned: bool,
    color: Option<u32>,
}

fn face(w: &MainWindow, tab: &Tab, split_index: usize) -> TabFace {
    let nb = &w.terminal_notebook;
    let session = tab.active_session().or_else(|| tab.sessions().first().copied());
    let page = session.and_then(|s| nb.page(s)).unwrap_or_else(|| tab.page.clone());
    let info = session.and_then(|s| nb.get_session_info(s));
    let title = page.title();
    let names: Vec<String> =
        tab.sessions().iter().filter_map(|s| nb.page(*s)).map(|p| p.tooltip()).collect();
    TabFace {
        title: match (&tab.kind, title.is_empty()) {
            (TabKind::Welcome, _) => i18n("Welcome"),
            (_, true) => i18n("Empty Pane"),
            _ => title,
        },
        icon: if matches!(tab.kind, TabKind::Welcome) { "house".into() } else { page.icon() },
        protocol: info.as_ref().map(|i| i.protocol.clone()).unwrap_or_default(),
        tip: if tab.is_split() { names.join("\n\n") } else { page.tooltip() },
        loading: tab.sessions().iter().any(|s| nb.page(*s).is_some_and(|p| p.is_loading())),
        attention: tab.sessions().iter().any(|s| nb.page(*s).is_some_and(|p| p.needs_attention())),
        ended: session.is_some_and(|s| nb.is_session_disconnected(s))
            || matches!(tab.kind, TabKind::Failure(_)),
        notice: page.0.notice.borrow().clone(),
        pinned: nb.tab_pinned(tab),
        color: tab.is_split().then(|| SPLIT_COLORS[split_index % 6]),
    }
}
/// Color of each tab with several panes, in the order the sidebar uses.
fn split_indexes(w: &MainWindow) -> std::collections::HashMap<u64, usize> {
    let tabs = w.terminal_notebook.tabs.borrow();
    tabs.iter().filter(|t| t.is_split()).enumerate().map(|(i, t)| (t.key, i)).collect()
}

impl MainView {
    pub(super) fn tab_strip(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = pal();
        let Some(w) = self.win.clone() else { return div().into_any_element() };
        let nb = w.terminal_notebook.clone();
        let tabs = nb.tabs.borrow().clone();
        let colors = split_indexes(&w);
        let selected = nb.selected.get();
        let strip = tabs.iter().enumerate().map(|(i, tab)| {
            let f = face(&w, tab, colors.get(&tab.key).copied().unwrap_or(0));
            let key = tab.key;
            let on = selected == Some(key);
            let (nb1, nb2, nb3) = (nb.clone(), nb.clone(), nb.clone());
            let protocol = if f.protocol == LOCAL_SHELL_PROTOCOL { "local" } else { &f.protocol }.to_string();
            let tab2 = tab.clone();
            let drag = DragTab { key, session: tab.active_session(), title: f.title.clone() };
            div()
                .id(("tab", key))
                .group("tab")
                .relative()
                .flex()
                .items_center()
                .gap(px(7.))
                .h(px(36.))
                .px(px(10.))
                .rounded_t(R_CONTROL)
                .border_1()
                .border_b_0()
                .border_color(gpui_kit::transparent_black())
                .when(f.pinned, |d| d.flex_none())
                .when(!f.pinned, |d| d.flex_1().min_w(px(110.)).max_w(px(260.)))
                .when(on, |d| {
                    d.bg(p.view).border_color(p.line).child(
                        div().absolute().top(px(-1.)).left(px(-1.)).right(px(-1.)).h(px(3.)).rounded_t(R_CONTROL).bg(p.accent),
                    )
                })
                .when(!on, |d| d.hover(|s| s.bg(p.hover)))
                .when_some(f.color, |d, c| d.child(super::style::dot(hex(c))))
                .when(f.ended, |d| d.child(icon("circle-x", 14., p.error)))
                .child(if f.loading {
                    div().flex_none().child(spin(15., p.fg)).into_any_element()
                } else if let Some((n, _)) = &f.notice {
                    item_icon(n, 15., p.accent_text)
                } else if f.protocol.is_empty() {
                    item_icon(&f.icon, 15., p.fg)
                } else {
                    connection_icon(&f.icon, &protocol, 15., p.fg)
                })
                .when(!f.pinned, |d| {
                    d.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(!on, |d| d.text_color(p.dim))
                            .when(f.attention && !on, |d| d.text_color(p.accent_text).font_weight(FontWeight::BOLD))
                            .child(f.title.clone()),
                    )
                    .child(
                        div()
                            .id(("tab-x", key))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(20.))
                            .rounded(R_CONTROL)
                            .hover(|s| s.bg(p.hover))
                            .when(!on, |d| d.invisible().group_hover("tab", |s| s.visible()))
                            .child(icon("x", 13., p.fg))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                cx.stop_propagation();
                                v.ask_close_tab(key);
                            })),
                    )
                })
                .when(f.attention && !on, |d| {
                    d.child(div().absolute().bottom_0().left(px(12.)).right(px(12.)).h(px(2.)).bg(p.accent))
                })
                .tooltip(tip(match &f.notice {
                    Some((_, t)) => format!("{}\n{t}", f.tip),
                    None => f.tip.clone(),
                }))
                .on_click(cx.listener(move |v, _, window, cx| {
                    v.area = Area::Session;
                    v.focus.focus(window, cx);
                    nb1.select(key);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |v, _, _, cx| {
                        cx.stop_propagation();
                        v.ask_close_tab(key);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        nb2.select(key);
                        let items = v.tab_menu(&tab2);
                        v.open_menu(items, e.position, cx);
                    }),
                )
                .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                .drag_over::<DragTab>(|s, _, _, _| s.bg(fade(pal().accent, 0.25)))
                .on_drop::<DragTab>(move |d, _, _| nb3.place_tab(d.key, i))
        });
        div()
            .id("tabs")
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_end()
            .gap(px(2.))
            .overflow_x_scroll()
            .children(strip)
            .into_any_element()
    }
    pub(super) fn tab_bar_buttons(&mut self) -> AnyElement {
        div()
            .flex()
            .flex_none()
            .child(
                flat_button("tab-details", "lightbulb")
                    .tooltip(tip(i18n("Connection Details")))
                    .on_click(|_, _, _| run_action("connection-details")),
            )
            .child(
                flat_button("tab-overview", "layout-grid")
                    .tooltip(tip(with_accel("Tab Overview", "tab-overview")))
                    .on_click(|_, _, _| run_action("tab-overview")),
            )
            .into_any_element()
    }
    /// Closes a tab; asks first when that would end something.
    pub fn ask_close_tab(&mut self, key: u64) {
        if let Some(w) = &self.win {
            w.terminal_notebook.request_close(vec![key]);
        }
    }

    fn tab_menu(&self, tab: &Rc<Tab>) -> Vec<Item> {
        let Some(w) = &self.win else { return vec![] };
        let nb = &w.terminal_notebook;
        let key = tab.key;
        let session = tab.active_session();
        let info = session.and_then(|s| nb.get_session_info(s));
        let local = info.as_ref().is_some_and(|i| i.protocol == LOCAL_SHELL_PROTOCOL);
        let saved = info
            .as_ref()
            .filter(|_| !local)
            .map(|i| i.connection_id)
            .filter(|c| with_state(&w.state, |s| s.get_connection(*c).is_some()));
        let terminal = session.is_some_and(|s| nb.get_terminal(s).is_some());
        let mut v = Vec::new();
        if let Some(id) = session.filter(|s| nb.is_session_disconnected(*s)) {
            let n = nb.clone();
            v.push(Item::call(i18n("Reconnect"), move || n.reconnect_now(id)));
            if let Some(c) = saved {
                let w = w.clone();
                v.push(Item::call(i18n("Refresh Credentials and Reconnect"), move || w.reconnect(id, c, true)));
            }
            v.push(Item::sep());
        }
        if let Some(id) = session {
            let (pinned, n) = (nb.tab_pinned(tab), nb.clone());
            let sessions = tab.sessions();
            v.push(Item::call(i18n(if pinned { "Unpin Tab" } else { "Pin Tab" }), move || {
                for s in &sessions {
                    n.set_session_pinned(*s, !pinned);
                }
            }));
            v.push(Item::sep());
            if local || saved.is_some() {
                v.push(Item::action("Rename Tab…", &format!("rename-tab::{id}")));
                v.push(Item::sep());
            }
            v.push(Item::action("Set Group…", &format!("set-tab-group::{id}")));
            if let Some(g) = nb.get_tab_group(id) {
                let n = nb.clone();
                v.push(Item::call(i18n("Remove from Group"), move || n.set_tab_group(id, "")));
                let n = nb.clone();
                v.push(Item::call(i18n("Close All in Group"), move || {
                    for s in n.all_sessions().into_iter().filter(|s| s.tab_group.as_deref() == Some(&g)) {
                        n.close_tab(s.id);
                    }
                }));
            }
            v.push(Item::sep());
            let member = w.group_broadcast.contains(id);
            v.push(Item::action(
                if member { "Remove from Tab Broadcast" } else { "Add to Tab Broadcast" },
                &format!("toggle-tab-broadcast::{id}"),
            ));
            if terminal {
                let now = w.activity_coordinator.get_mode(id).unwrap_or_default();
                let modes = rustconn_core::activity_monitor::MonitorMode::all()
                    .iter()
                    .map(|m| {
                        let (w, m) = (w.clone(), *m);
                        Item::call(i18n(m.display_name()), move || w.set_monitor_mode(id, m)).check(m == now)
                    })
                    .collect();
                v.push(Item::sep());
                v.push(Item::sub("Activity Monitor", modes));
            }
            v.push(Item::sep());
            if nb.tabs.borrow().iter().filter(|t| !t.sessions().is_empty()).count() > 1 {
                v.push(Item::action("Split with Other Tabs…", &format!("split-with::{key}")));
            }
            if tab.is_split() {
                v.push(Item::action("Remove Split", "unsplit"));
            }
            v.push(Item::sep());
            v.push(Item::action("Move to New Window", &format!("detach-session::{id}")));
            v.push(Item::sep());
        }
        if let Some(c) = saved {
            let a = |l: &str, n: &str| Item::action(l, &format!("{n}::{c}"));
            v.push(a("Duplicate Tab", "open-new-session-by-id"));
            v.push(a("Duplicate via Wizard…", "duplicate-via-wizard-by-id"));
            v.push(a("Edit Connection…", "edit-connection-by-id"));
            v.push(a("Diagnose Connection…", "diagnose-connection"));
            if info.as_ref().is_some_and(|i| i.protocol == "ssh") {
                v.push(a("Open SFTP", "open-sftp-by-id"));
            }
            v.extend(copy_items(self, c));
            v.push(Item::sep());
        }
        if let Some(id) = session.filter(|_| terminal) {
            let a = |l: &str, n: &str| Item::action(l, &format!("{n}::{id}"));
            v.push(a("Save Output…", "save-output"));
            v.push(a("Terminal Theme…", "pick-terminal-theme-for"));
            v.push(Item::sep());
            v.extend(self.terminal_tools(id));
            v.push(Item::sep());
        }
        let close = move |mode: &'static str| move || super::post(move |v, _, _| v.close_tabs(key, mode));
        v.push(Item::call(i18n(if tab.is_split() { "Close Tab…" } else { "Close Tab" }), close("this")));
        let tabs = nb.tabs.borrow();
        let at = tabs.iter().position(|t| t.key == key).unwrap_or(0);
        if tabs.len() > 1 {
            v.push(Item::call(i18n("Close Others"), close("others")));
            if at > 0 {
                v.push(Item::call(i18n("Close to the Left"), close("left")));
            }
            if at + 1 < tabs.len() {
                v.push(Item::call(i18n("Close to the Right"), close("right")));
            }
        }
        if !nb.tab_groups().is_empty() {
            v.push(Item::call(i18n("Close All Ungrouped"), close("ungrouped")));
        }
        v.push(Item::call(i18n("Close All Tabs"), close("all")));
        v
    }
    fn terminal_tools(&self, id: Uuid) -> Vec<Item> {
        let Some(w) = &self.win else { return vec![] };
        let nb = &w.terminal_notebook;
        let a = |l: &str, n: &str| Item::action(l, &format!("{n}::{id}"));
        let mut v = vec![
            if nb.is_script_recording_of(id) {
                Item::action("Stop Script Recording", "stop-record-script")
            } else {
                a("Record Script…", "record-script-for")
            },
            if super::share::is_shared(id) {
                Item::action("Stop Sharing", "stop-sharing")
            } else {
                a("Share Session (read-only)", "share-session-for")
            },
        ];
        if nb.get_session_info(id).is_some_and(|i| i.protocol == "ssh") {
            v.push(a("Edit Remote File…", "edit-remote-file-for"));
        }
        v.push(if super::tftp::is_running() {
            Item::action("Stop TFTP Server", "stop-tftp")
        } else {
            Item::action("Start TFTP Server", "start-tftp")
        });
        v
    }
    fn close_tabs(&mut self, key: u64, mode: &str) {
        let Some(w) = self.win.clone() else { return };
        let nb = w.terminal_notebook.clone();
        if mode == "this" {
            self.ask_close_tab(key);
            return;
        }
        let keys: Vec<u64> = {
            let tabs = nb.tabs.borrow();
            let at = tabs.iter().position(|t| t.key == key).unwrap_or(0);
            tabs.iter()
                .enumerate()
                .filter(|(i, t)| match mode {
                    "others" => t.key != key && !nb.tab_pinned(t),
                    "left" => *i < at && !nb.tab_pinned(t),
                    "right" => *i > at && !nb.tab_pinned(t),
                    "ungrouped" => t.sessions().iter().all(|s| nb.get_tab_group(*s).is_none()),
                    _ => true,
                })
                .map(|(_, t)| t.key)
                .collect()
        };
        nb.request_close(keys);
    }

    /// The menu of the right mouse button in a terminal.
    pub fn terminal_menu(&mut self, t: &Terminal, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(w) = self.win.clone() else { return };
        let nb = &w.terminal_notebook;
        let id = nb.terminals().into_iter().find(|(_, x)| Rc::ptr_eq(&x.0, &t.0)).map(|(id, _)| id);
        let mut v = Vec::new();
        if let Some(id) = id.filter(|i| nb.is_session_disconnected(*i)) {
            let n = nb.clone();
            v.push(Item::call(i18n("Reconnect"), move || n.reconnect_now(id)));
            v.push(Item::sep());
        }
        let has = t.has_selection();
        let (t1, t2, t3, t4) = (t.clone(), t.clone(), t.clone(), t.clone());
        v.push(Item::call(i18n("Copy"), move || term::copy(&t1)).accel_of("copy").enabled(has));
        if id.is_some() {
            v.push(
                Item::call(i18n("Paste"), move || crate::terminal::safe_paste::paste_into_terminal(&t2))
                    .accel_of("paste"),
            );
        }
        v.push(Item::call(i18n("Select All"), move || {
            t3.select_all();
            super::refresh();
        }));
        v.push(Item::call(i18n("Copy as HTML"), move || {
            if let Some(h) = term::selection_html(&t4) {
                super::copy_html(h, t4.selection_text().unwrap_or_default());
            }
        }).enabled(has));
        if let Some(id) = id {
            let text = t.selection_text().unwrap_or_default();
            v.push(
                Item::call(i18n("Save Selection as Snippet…"), move || {
                    super::dialogs::snippets::edit_new(text.clone());
                })
                .enabled(has),
            );
            let snippets = with_state(&w.state, |s| {
                s.list_snippets().into_iter().take(12).map(|x| (x.id, x.name.clone())).collect::<Vec<_>>()
            });
            if !snippets.is_empty() {
                v.push(Item::sep());
                v.push(Item::sub(
                    "Snippets",
                    snippets
                        .into_iter()
                        .map(|(sid, name)| {
                            Item::call(name, move || run_action(&format!("run-snippet::{sid}|{id}")))
                        })
                        .collect(),
                ));
            }
            v.push(Item::sep());
            v.extend(self.terminal_tools(id));
        }
        self.open_menu(v, at, cx);
    }

    // ---- content ---------------------------------------------------------------------

    pub(super) fn content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(w) = self.win.clone() else { return div().into_any_element() };
        let nb = w.terminal_notebook.clone();
        let Some(tab) = nb.selected_tab() else { return self.no_tabs() };
        match &tab.kind {
            TabKind::Welcome => self.welcome(cx),
            TabKind::Failure(f) => {
                let p = pal();
                let conn = f.connection_id;
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .child(icon("circle-x", 80., p.dim))
                    .child(
                        div()
                            .text_size(px(24.))
                            .text_center()
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .child(i18n_f("Connection to ‘{}’ failed", &[&f.name])),
                    )
                    .when_some(f.target.clone(), |d, t| d.child(div().text_color(p.dim).child(t)))
                    .when_some(f.reason.clone(), |d, t| {
                        d.child(div().max_w(px(620.)).text_center().child(t))
                    })
                    .child(
                        div()
                            .pt(px(8.))
                            .flex()
                            .gap(px(10.))
                            .child(
                                text_button(1, &i18n("Retry"), Look::Suggested, true)
                                    .on_click(move |_, _, _| run_action(&format!("retry-connect::{conn}"))),
                            )
                            .child(text_button(2, &i18n("Diagnose Connection…"), Look::Default, true).on_click(
                                move |_, _, _| run_action(&format!("diagnose-connection::{conn}")),
                            )),
                    )
                    .into_any_element()
            }
            TabKind::Playback(play) => {
                let p = pal();
                let state = play.state.get();
                let name = play.entry.borrow().metadata.connection_name.clone();
                let (p1, p2, p3, p4) = (play.clone(), play.clone(), play.clone(), play.clone());
                let text = match state {
                    PlaybackState::Idle => name,
                    PlaybackState::Playing => i18n("Playing…"),
                    PlaybackState::Stopped => i18n("Stopped"),
                    PlaybackState::Completed => i18n("Playback complete"),
                };
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(4.))
                            .p(px(6.))
                            .bg(p.header)
                            .child(flat_button("pb-clear", "eraser").tooltip(tip(i18n("Clear"))).on_click(
                                move |_, _, _| {
                                    p1.terminal.reset(true);
                                    super::refresh();
                                },
                            ))
                            .child(
                                flat_button("pb-play", "play")
                                    .tooltip(tip(i18n("Play")))
                                    .on_click(move |_, _, _| p2.play()),
                            )
                            .child(
                                flat_button("pb-stop", "square")
                                    .tooltip(tip(i18n("Stop")))
                                    .on_click(move |_, _, _| p3.stop()),
                            )
                            .child(
                                flat_button("pb-repeat", "repeat")
                                    .tooltip(tip(i18n("Repeat")))
                                    .on_click(move |_, _, _| p4.repeat()),
                            )
                            .child(div().flex_1().px(px(8.)).truncate().text_color(p.dim).child(text))
                            .child(
                                text_button(9, &i18n("Search recordings…"), Look::Default, true).on_click({
                                    let play = play.clone();
                                    move |e, _, _| {
                                        let at = e.position() + point(px(-160.), px(14.));
                                        super::dialogs::recordings::pick(play.clone(), at);
                                    }
                                }),
                            ),
                    )
                    .child(div().flex_1().min_h_0().child(term::view(
                        &play.terminal,
                        false,
                        Rc::new(|_, _| {}),
                    )))
                    .into_any_element()
            }
            TabKind::Panes(n) => {
                let node = n.borrow().clone();
                let zoom = tab.zoomed.get() && node.is_split();
                if zoom {
                    let pane = tab.focused.get();
                    let session = node.leaves().into_iter().find(|l| l.0 == pane).and_then(|l| l.1);
                    return self.pane(&w, &tab, pane, session, true, window, cx);
                }
                let split = node.is_split();
                self.node(&w, &tab, &node, split, window, cx)
            }
        }
    }

    fn node(
        &mut self,
        w: &Rc<MainWindow>,
        tab: &Rc<Tab>,
        n: &Node,
        split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match n {
            Node::Leaf { id, session } => self.pane(w, tab, *id, *session, split, window, cx),
            Node::Split { id, columns, ratio, a, b } => {
                let (id, columns, ratio) = (*id, *columns, *ratio);
                let a = self.node(w, tab, a, split, window, cx);
                let b = self.node(w, tab, b, split, window, cx);
                let p = pal();
                let t2 = tab.clone();
                let t3 = tab.clone();
                div()
                    .id(("split", id))
                    .size_full()
                    .flex()
                    .when(!columns, |d| d.flex_col())
                    .child(
                        div()
                            .min_w_0()
                            .min_h_0()
                            .flex_none()
                            .when(columns, |d| d.w(relative(ratio)).h_full())
                            .when(!columns, |d| d.h(relative(ratio)).w_full())
                            .child(a),
                    )
                    .child(
                        div()
                            .id(("divider", id))
                            .flex_none()
                            .bg(p.window)
                            .hover(|s| s.bg(p.accent))
                            .when(columns, |d| d.w(px(4.)).h_full().cursor_col_resize())
                            .when(!columns, |d| d.h(px(4.)).w_full().cursor_row_resize())
                            .on_drag(DragSplit(id), |d, _, _, cx| cx.new(|_| d.clone()))
                            .on_click(move |e, _, _| {
                                if e.click_count() == 2
                                    && let TabKind::Panes(n) = &t3.kind
                                {
                                    n.borrow_mut().set_ratio(id, 0.5);
                                    super::refresh();
                                }
                            }),
                    )
                    .child(div().flex_1().min_w_0().min_h_0().child(b))
                    .on_drag_move::<DragSplit>(move |e, _, cx| {
                        if e.drag(cx).0 != id {
                            return;
                        }
                        let r = if columns {
                            (e.event.position.x - e.bounds.origin.x) / e.bounds.size.width
                        } else {
                            (e.event.position.y - e.bounds.origin.y) / e.bounds.size.height
                        };
                        if let TabKind::Panes(n) = &t2.kind {
                            n.borrow_mut().set_ratio(id, r);
                        }
                        super::refresh();
                    })
                    .into_any_element()
            }
        }
    }

    #[expect(clippy::too_many_arguments, reason = "each part of a pane is asked for once")]
    fn pane(
        &mut self,
        w: &Rc<MainWindow>,
        tab: &Rc<Tab>,
        pane: PaneId,
        session: Option<Uuid>,
        split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _ = window;
        let p = pal();
        let nb = w.terminal_notebook.clone();
        let focused_pane = tab.focused.get() == pane;
        let here = focused_pane && self.area == Area::Session && super::window_active() && self.modals.is_empty();
        let weak = cx.entity().downgrade();
        let (nb1, tab1) = (nb.clone(), tab.clone());
        let press: Press = Rc::new(move |window, cx| {
            let _ = weak.update(cx, |v, cx| {
                v.area = Area::Session;
                v.menu = None;
                v.focus.focus(window, cx);
                cx.notify();
            });
            if tab1.focused.get() != pane {
                nb1.focus_pane(&tab1, pane);
            }
        });
        let info = session.and_then(|s| nb.get_session_info(s));
        let broadcast = w.split_broadcast.borrow().contains(&tab.key);
        let many = matches!(&tab.kind, TabKind::Panes(n) if n.borrow().leaves().len() >= 3);
        let body = match session {
            Some(id) => session_view(w, id, here, press),
            None => {
                let (n1, t1) = (nb.clone(), tab.clone());
                let (n2, t2) = (nb.clone(), tab.clone());
                div()
                    .id(("empty", pane))
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(10.))
                    .child(icon("square-plus", 64., p.dim))
                    .child(
                        div().text_size(px(20.)).font_weight(FontWeight::EXTRA_BOLD).child(i18n("Empty Pane")),
                    )
                    .child(
                        div()
                            .text_center()
                            .text_color(p.dim)
                            .child(i18n("Select an existing tab to display in this pane")),
                    )
                    .child(text_button(pane, &i18n("Select Tab…"), Look::Suggested, true).on_click(
                        cx.listener(move |v, e: &ClickEvent, _, cx| {
                            let items: Vec<Item> = n1
                                .all_sessions()
                                .into_iter()
                                .filter(|s| !t1.sessions().contains(&s.id))
                                .map(|s| {
                                    let (n, t) = (n1.clone(), t1.clone());
                                    let icon = super::style::protocol_icon(&s.protocol);
                                    Item::call(s.name.clone(), move || n.move_session_to_pane(s.id, &t, pane))
                                        .icon(icon)
                                })
                                .collect();
                            if items.is_empty() {
                                crate::toast::show_info_toast_on_active_window(&i18n("No other tabs are open"));
                            } else {
                                v.open_menu(items, e.position(), cx);
                            }
                        }),
                    ))
                    .child(
                        text_button(pane.wrapping_add(1 << 40), &i18n("Local Shell"), Look::Default, true).on_click(
                            move |_, _, _| {
                                n2.focus_pane(&t2, pane);
                                run_action("local-shell");
                            },
                        ),
                    )
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| press(window, cx))
                    .into_any_element()
            }
        };
        let (n3, t3) = (nb.clone(), tab.clone());
        let color = split_indexes(w).get(&tab.key).map_or(p.accent, |i| hex(SPLIT_COLORS[i % 6]));
        let head = split.then(|| {
            let name = info.as_ref().map(|i| i.name.clone()).unwrap_or_else(|| i18n("Empty Pane"));
            let proto = info.as_ref().map(|i| i.protocol.clone()).unwrap_or_default();
            let (n1, t1) = (nb.clone(), tab.clone());
            let (n2, t2) = (nb.clone(), tab.clone());
            let viewer = session.and_then(|s| remote_of(w, s)).is_some_and(|r| r.view_only());
            div()
                .id(("pane-head", pane))
                .group("pane")
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .h(px(20.))
                .px(px(6.))
                .bg(p.header)
                .text_size(px(11.5))
                .child(div().min_w_0().truncate().font_weight(FontWeight::BOLD).child(name.clone()))
                .when(viewer, |d| d.child(icon("eye", 12., p.warn)))
                .child(div().flex_1())
                .when(broadcast && many && session.is_some(), |d| {
                    let id = session.unwrap_or_default();
                    let w = w.clone();
                    let on = !w.split_broadcast_excluded.borrow().contains(&id);
                    d.child(
                        div()
                            .id(("pane-bc", pane))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(icon(if on { "square-check" } else { "square" }, 12., p.fg))
                            .child(i18n("Broadcast"))
                            .on_click(move |_, _, _| {
                                let mut x = w.split_broadcast_excluded.borrow_mut();
                                if !x.remove(&id) {
                                    x.insert(id);
                                }
                                super::refresh();
                            }),
                    )
                })
                .child(
                    div()
                        .flex()
                        .invisible()
                        .group_hover("pane", |s| s.visible())
                        .when(session.is_some(), |d| {
                            d.child(
                                super::small_button(("pp", pane), "square-arrow-out-up-right")
                                    .tooltip(tip(i18n("Move to Own Tab")))
                                    .on_click(move |_, _, _| n1.close_pane(&t1, pane)),
                            )
                            .child(
                                super::small_button(("pw", pane), "app-window")
                                    .tooltip(tip(i18n("Move to New Window")))
                                    .on_click(move |_, _, _| {
                                        if let Some(s) = session {
                                            run_action(&format!("detach-session::{s}"));
                                        }
                                    }),
                            )
                        })
                        .child(
                            super::small_button(("px", pane), "x")
                                .tooltip(tip(i18n("Close Pane")))
                                .on_click(move |_, _, _| close_pane(&n2, &t2, pane)),
                        ),
                )
                .child(div().text_color(p.dim).child(proto))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener({
                        let (nb, tab, w) = (nb.clone(), tab.clone(), w.clone());
                        move |v, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            let mut m = Vec::new();
                            if let Some(id) = session {
                                if nb.is_session_disconnected(id) {
                                    let n = nb.clone();
                                    m.push(Item::call(i18n("Reconnect"), move || n.reconnect_now(id)));
                                }
                                if many && broadcast {
                                    let w = w.clone();
                                    let on = !w.split_broadcast_excluded.borrow().contains(&id);
                                    m.push(
                                        Item::call(i18n("Broadcast"), move || {
                                            let mut x = w.split_broadcast_excluded.borrow_mut();
                                            if !x.remove(&id) {
                                                x.insert(id);
                                            }
                                        })
                                        .check(on),
                                    );
                                }
                                let (n, t) = (nb.clone(), tab.clone());
                                m.push(Item::call(i18n("Move to Own Tab"), move || n.close_pane(&t, pane)));
                                m.push(Item::action("Move to New Window", &format!("detach-session::{id}")));
                                m.push(Item::sep());
                            }
                            let (n, t) = (nb.clone(), tab.clone());
                            m.push(Item::action("Remove Split", "unsplit"));
                            m.push(Item::call(i18n("Close Pane"), move || close_pane(&n, &t, pane)));
                            v.open_menu(m, e.position, cx);
                        }
                    }),
                )
                .on_drag(DragTab { key: tab.key, session, title: name }, |d, _, _, cx| cx.new(|_| d.clone()))
        });
        div()
            .id(("pane", pane))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(p.view)
            .when(split, |d| {
                d.border_2().border_color(if focused_pane { color } else { fade(p.fg, 0.) }).rounded(px(4.))
            })
            .children(head)
            .child(div().flex_1().min_h_0().child(body))
            .drag_over::<DragTab>(|s, _, _, _| s.bg(fade(pal().accent, 0.25)))
            .on_drop::<DragTab>(move |d, _, _| {
                if let Some(s) = d.session {
                    n3.drop_on_pane(s, &t3, pane);
                }
            })
            .into_any_element()
    }

    fn no_tabs(&self) -> AnyElement {
        let p = pal();
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(14.))
            .child(super::logo(96.))
            .child(
                div()
                    .text_color(p.dim)
                    .child(i18n("Double-click a connection in the sidebar to get started")),
            )
            .into_any_element()
    }

    fn welcome(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = pal();
        let head = |t: &str| div().pb(px(6.)).font_weight(FontWeight::BOLD).child(i18n(t));
        let line = |name: &str, t: &str, accel: Option<String>| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .min_h(px(28.))
                .child(icon(name, 16., p.dim))
                .child(div().flex_1().child(i18n(t)))
                .when_some(accel, |d, a| {
                    d.child(
                        div()
                            .px(px(7.))
                            .py(px(1.))
                            .rounded(R_CONTROL)
                            .bg(p.button)
                            .text_size(px(12.))
                            .child(a),
                    )
                })
        };
        let key = |action: &str, t: &str| {
            let a = crate::accel::label_for(action).unwrap_or_default();
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .min_h(px(28.))
                .child(div().flex_1().child(i18n(t)))
                .child(
                    div().px(px(7.)).py(px(1.)).rounded(R_CONTROL).bg(p.button).text_size(px(12.)).child(a),
                )
        };
        let split = format!(
            "{} / {}",
            crate::accel::label_for("split-vertical").unwrap_or_default(),
            crate::accel::label_for("split-horizontal").unwrap_or_default()
        );
        let col = || div().flex().flex_col().w(px(290.));
        let show = self
            .win
            .as_ref()
            .is_some_and(|w| with_state(&w.state, |s| s.settings().ui.show_welcome_on_startup));
        div()
            .id("welcome")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(16.))
                    .p(px(28.))
                    .child(super::logo(112.))
                    .child(div().text_size(px(28.)).font_weight(FontWeight::EXTRA_BOLD).child("Putter"))
                    .child(div().child(i18n("Manage remote connections easily")))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_center()
                            .gap(px(12.))
                            .child(
                                text_button(1, &i18n("New Connection"), Look::Suggested, true)
                                    .rounded_full()
                                    .px(px(26.))
                                    .on_click(|_, _, _| run_action("new-connection")),
                            )
                            .child(
                                text_button(2, &i18n("Quick Connect"), Look::Default, true)
                                    .rounded_full()
                                    .px(px(26.))
                                    .on_click(|_, _, _| run_action("quick-connect")),
                            )
                            .child(
                                text_button(3, &i18n("Import"), Look::Default, true)
                                    .rounded_full()
                                    .px(px(26.))
                                    .on_click(|_, _, _| run_action("import")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_center()
                            .gap(px(36.))
                            .pt(px(10.))
                            .child(
                                col()
                                    .child(head("Features"))
                                    .child(line("terminal", "Embedded SSH, RDP, VNC, SPICE", None))
                                    .child(line("shield-check", "Secure credential storage", None))
                                    .child(line("gauge", "Remote host monitoring", None))
                                    .child(line("refresh-cw", "Cloud Sync across devices", None))
                                    .child(line("play", "Expect automation & tasks", None))
                                    .child(line("folder", "Groups, tags, and templates", None))
                                    .child(line("network", "Zero Trust tunnels", None))
                                    .child(line("clipboard", "Command snippets & clusters", None))
                                    .child(line("paperclip", "Drag & drop files to sessions", None)),
                            )
                            .child(
                                col()
                                    .child(head("Keyboard Shortcuts"))
                                    .child(key("new-connection", "New connection"))
                                    .child(key("quick-connect", "Quick Connect"))
                                    .child(key("command-palette", "Command Palette"))
                                    .child(key("local-shell", "Local Shell"))
                                    .child(key("search", "Search"))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(12.))
                                            .min_h(px(28.))
                                            .child(div().flex_1().child(i18n("Split vertical / horizontal")))
                                            .child(
                                                div()
                                                    .px(px(7.))
                                                    .py(px(1.))
                                                    .rounded(R_CONTROL)
                                                    .bg(p.button)
                                                    .text_size(px(12.))
                                                    .child(split),
                                            ),
                                    )
                                    .child(key("toggle-passthrough", "Disable shortcuts"))
                                    .child(key("import", "Import connections"))
                                    .child(key("settings", "Settings")),
                            )
                            .child(
                                col()
                                    .child(head("Quick Access"))
                                    .child(line("search", "Fuzzy search & command palette", None))
                                    .child(line("star", "Pin favorites to sidebar", None))
                                    .child(line("columns-2", "Split view for terminals", None))
                                    .child(line(
                                        "layout-grid",
                                        "Tab Overview grid",
                                        crate::accel::label_for("tab-overview"),
                                    ))
                                    .child(div().h(px(10.)))
                                    .child(head("Import Formats"))
                                    .child(line("file-input", "SSH Config / Ansible / RDP / CSV", None))
                                    .child(line("file-input", "Remmina / Asbru-CM / MobaXterm / SecureCRT", None))
                                    .child(line("file-input", "PuTTY / KiTTY / mRemoteNG / Royal TS / RDM", None))
                                    .child(line("file-input", "Libvirt XML / Virt-Viewer", None)),
                            ),
                    )
                    .child(
                        div()
                            .pt(px(8.))
                            .text_color(p.dim)
                            .child(i18n("Double-click a connection in the sidebar to get started")),
                    )
                    .child(
                        div()
                            .id("welcome-check")
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .cursor_pointer()
                            .child(super::style::check_view(!show))
                            .child(i18n("Don't show this page at startup"))
                            .on_click(cx.listener(|_, _, _, _| run_action("show-welcome-on-startup"))),
                    ),
            )
            .into_any_element()
    }

    /// All tabs as a grid with small pictures of their text.
    pub(super) fn overview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = pal();
        let Some(w) = self.win.clone() else { return div().into_any_element() };
        let nb = w.terminal_notebook.clone();
        let colors = split_indexes(&w);
        let f = self.overview_filter.to_lowercase();
        let tabs = nb.tabs.borrow().clone();
        let cards = tabs.iter().filter_map(|tab| {
            let x = face(&w, tab, colors.get(&tab.key).copied().unwrap_or(0));
            if !f.is_empty() && !x.title.to_lowercase().contains(&f) && !x.tip.to_lowercase().contains(&f) {
                return None;
            }
            let key = tab.key;
            let nb1 = nb.clone();
            let session = tab.active_session();
            let preview: AnyElement = if let Some(t) = session.and_then(|s| nb.get_terminal(s)) {
                let text = t.screen_text();
                div()
                    .size_full()
                    .p(px(6.))
                    .font_family(super::mono())
                    .text_size(px(5.5))
                    .line_height(px(7.))
                    .children(text.lines().take(24).map(|l| div().whitespace_nowrap().h(px(7.)).child(l.to_string())))
                    .into_any_element()
            } else if let Some(i) = session.and_then(|s| remote_of(&w, s)).and_then(|r| r.screen().current_image())
            {
                img(ImageSource::Render(i)).size_full().object_fit(ObjectFit::Contain).into_any_element()
            } else {
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(connection_icon(&x.icon, &x.protocol, 48., p.dim))
                    .into_any_element()
            };
            let on = nb.selected.get() == Some(key);
            Some(
                div()
                    .id(("card", key))
                    .flex()
                    .flex_col()
                    .w(px(250.))
                    .gap(px(6.))
                    .cursor_pointer()
                    .child(
                        div()
                            .relative()
                            .h(px(170.))
                            .rounded(R_CARD)
                            .overflow_hidden()
                            .bg(p.view)
                            .border_2()
                            .border_color(if on { p.accent } else { p.line })
                            .hover(|s| s.border_color(p.accent))
                            .child(preview)
                            .child(
                                div().absolute().top(px(6.)).right(px(6.)).child(
                                    super::round_button(("card-x", key), "x").on_click(cx.listener(
                                        move |v, _, _, cx| {
                                            cx.stop_propagation();
                                            v.ask_close_tab(key);
                                        },
                                    )),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_center()
                            .items_center()
                            .gap(px(6.))
                            .when_some(x.color, |d, c| d.child(super::style::dot(hex(c))))
                            .child(div().truncate().child(x.title.clone())),
                    )
                    .on_click(cx.listener(move |v, _, window, cx| {
                        v.overview_open = false;
                        v.area = Area::Session;
                        v.focus.focus(window, cx);
                        nb1.select(key);
                        cx.notify();
                    })),
            )
        });
        let cards: Vec<_> = cards.collect();
        let n = cards.len();
        div()
            .id("overview")
            .size_full()
            .flex()
            .flex_col()
            .bg(p.window)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .p(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .w(px(320.))
                            .h(px(34.))
                            .px(px(10.))
                            .rounded(R_CONTROL)
                            .bg(p.button)
                            .child(icon("search", 16., p.dim))
                            .child(if self.overview_filter.is_empty() {
                                div().text_color(p.dim).child(i18n("Search tabs"))
                            } else {
                                div().child(self.overview_filter.clone())
                            }),
                    ),
            )
            .child(
                div()
                    .id("overview-grid")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_center()
                            .gap(px(24.))
                            .p(px(20.))
                            .children(cards)
                            .when(n == 0, |d| d.child(div().text_color(p.dim).child(i18n("No results")))),
                    ),
            )
            .into_any_element()
    }
}

/// Closes a pane and the session in it, after a question.
pub fn close_pane(nb: &Rc<crate::terminal::TerminalNotebook>, tab: &Rc<Tab>, pane: PaneId) {
    let TabKind::Panes(n) = &tab.kind else { return };
    let session = n.borrow().leaves().iter().find(|l| l.0 == pane).and_then(|l| l.1);
    let Some(id) = session.filter(|s| !nb.is_session_disconnected(*s)) else {
        match session {
            Some(id) => nb.close_tab(id),
            None => nb.close_pane(tab, pane),
        }
        return;
    };
    let nb = nb.clone();
    super::alert(
        &i18n("Close this pane?"),
        &i18n("The session in it will be disconnected."),
        vec![("cancel", i18n("Cancel"), Look::Default), ("close", i18n("Close"), Look::Destructive)],
        move |r| {
            if r == "close" {
                nb.close_tab(id);
            }
        },
    );
}
