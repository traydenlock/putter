//! Dialogs as plain code. A dialog is a struct whose `draw` lists its rows and
//! binds them to its fields. Clicks and choices are kept as events and handed
//! to the next `draw`, so a row can say directly whether it was used:
//! `if f.button("Delete") { … }`.
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rustconn_core::terminal_themes::TerminalTheme;

use super::menus::Item;
use super::style::{Palette, R_CARD, R_CONTROL, R_DIALOG, card, check_view, fade, icon, pal, switch_view, tip};
use super::{Look, MainView};
use crate::i18n::i18n;

#[derive(Clone, Debug)]
pub enum Ev {
    Click,
    Pick(usize),
    Paths(Vec<PathBuf>),
    Key(Keystroke),
    Submit,
    Text(String),
}

/// Where event handlers put what happened until the next `draw`.
#[derive(Default)]
pub struct Inbox(RefCell<Vec<(u64, Ev)>>);
impl Inbox {
    pub fn push(&self, id: u64, e: Ev) {
        self.0.borrow_mut().push((id, e));
        super::refresh();
    }
    fn take(&self) -> Vec<(u64, Ev)> {
        std::mem::take(&mut *self.0.borrow_mut())
    }
    fn is_empty(&self) -> bool {
        self.0.borrow().is_empty()
    }
}

struct Slot {
    line: Option<Entity<InputState>>,
    area: Option<Entity<TextareaState>>,
    last: String,
    _sub: Subscription,
}

/// What a dialog keeps between two draws besides its own fields.
#[derive(Default)]
pub struct Mem {
    pub inbox: Rc<Inbox>,
    slots: HashMap<u64, Slot>,
    pub scrolls: HashMap<u64, ScrollHandle>,
    focused_first: bool,
    /// The key recorder that is waiting for a combination.
    pub recording: Option<u64>,
    dirty: bool,
    discard: Rc<std::cell::Cell<bool>>,
    pub place: Rc<Place>,
}

/// Where a dialog was dragged to.
#[derive(Default)]
pub struct Place {
    /// How far from the middle of the window.
    offset: std::cell::Cell<Point<Pixels>>,
    /// The pointer and the offset when the title bar was pressed.
    grab: std::cell::Cell<Option<(Point<Pixels>, Point<Pixels>)>>,
    window: std::cell::Cell<Size<Pixels>>,
}
impl Place {
    pub fn grab(&self, pointer: Point<Pixels>) {
        self.grab.set(Some((pointer, self.offset.get())));
    }
    pub fn release(&self) {
        self.grab.set(None);
    }
    /// Follows the pointer, which stays in the window and so keeps the title
    /// bar in reach. True when the dialog moved.
    pub fn drag(&self, pointer: Point<Pixels>, window: Size<Pixels>) -> bool {
        let Some((from, offset)) = self.grab.get() else { return false };
        let inside = point(
            pointer.x.clamp(px(0.), window.width.max(px(0.))),
            pointer.y.clamp(px(0.), window.height.max(px(0.))),
        );
        let new = offset + (inside - from);
        self.offset.replace(new) != new
    }
    /// The offset to draw at. A dialog returns to the middle when the size of
    /// the window changes, since it could be out of reach.
    pub fn offset(&self, window: Size<Pixels>) -> Point<Pixels> {
        if self.window.replace(window) != window {
            self.offset.set(Point::default());
            self.grab.set(None);
        }
        self.offset.get()
    }
    pub fn moved(&self) -> bool {
        self.offset.get() != Point::default()
    }
}
impl Mem {
    /// Whether the dialog may close now. Asks first when changes would be lost.
    pub fn may_close(&self, guarded: bool) -> bool {
        if !guarded || !self.dirty || self.discard.get() {
            return true;
        }
        let discard = self.discard.clone();
        super::alert(
            &i18n("Discard Changes?"),
            &i18n("Your unsaved changes will be lost."),
            vec![("keep", i18n("Keep Editing"), Look::Default), ("discard", i18n("Discard"), Look::Destructive)],
            move |r| {
                if r == "discard" {
                    discard.set(true);
                    super::refresh();
                }
            },
        );
        false
    }
}

pub trait Dialog {
    fn draw(&mut self, f: &mut Form);
    /// Width and height in pixels. A height of 0 fits the content.
    fn size(&self) -> (f32, f32) {
        (600., 640.)
    }
    fn closed(&mut self) {}
    /// A key press before the fields see it. True when it is used up.
    fn key(&mut self, _: &Keystroke) -> bool {
        false
    }
    /// Whether changes made in it are lost when it closes.
    fn guarded(&self) -> bool {
        false
    }
    /// Whether Escape and the X may close it now.
    fn can_close(&mut self) -> bool {
        true
    }
}

pub struct Form<'a, 'b> {
    pub window: &'a mut Window,
    pub cx: &'a mut Context<'b, MainView>,
    pub mem: &'a mut Mem,
    now: Vec<(u64, Ev)>,
    scope: Vec<u64>,
    seen: HashMap<u64, u32>,
    out: Vec<Vec<AnyElement>>,
    /// Some field of the dialog was changed in this pass.
    pub changed: bool,
    pub close: bool,
    title: String,
    subtitle: String,
    start: Vec<AnyElement>,
    end: Vec<AnyElement>,
    footer: Vec<AnyElement>,
    enabled: bool,
    first_input: Option<FocusHandle>,
    pub alert: bool,
    /// Cancel was pressed. Such dialogs have no X.
    asked: bool,
    cancels: bool,
    dirty: bool,
    /// Rows are only drawn when their title matches this text.
    pub filter: String,
    /// Leaves out the title bar.
    pub bare: bool,
    /// The content fills the window instead of scrolling as a whole.
    pub fill: bool,
    matches: usize,
}

/// A row of a list with a selection.
#[derive(Default, Clone)]
pub struct Row {
    pub icon: String,
    pub title: String,
    pub subtitle: String,
    pub marks: Vec<String>,
    pub buttons: Vec<(&'static str, &'static str)>,
    /// Text at the right.
    pub end: String,
}
impl Row {
    pub fn new(icon: impl Into<String>, title: impl Into<String>, subtitle: impl Into<String>) -> Self {
        Self { icon: icon.into(), title: title.into(), subtitle: subtitle.into(), ..Self::default() }
    }
}
/// What a theme looks like.
pub enum Preview {
    Interface(Palette),
    Terminal(TerminalTheme),
}
/// A theme in a chooser.
pub struct Swatch {
    pub title: String,
    pub preview: Preview,
}
impl Preview {
    fn draw(&self) -> Div {
        let bar = |w: f32, c: Hsla| div().w(px(w)).h(px(5.)).rounded_full().bg(c);
        match self {
            Self::Interface(p) => div()
                .flex()
                .flex_col()
                .size_full()
                .bg(p.window)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .h(px(16.))
                        .px(px(7.))
                        .bg(p.header)
                        .border_b_1()
                        .border_color(p.line)
                        .child(bar(34., p.dim))
                        .child(div().size(px(7.)).rounded_full().bg(p.fg)),
                )
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .w(px(58.))
                                .p(px(6.))
                                .border_r_1()
                                .border_color(p.line)
                                .child(bar(34., p.fg))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .h(px(13.))
                                        .mx(px(-3.))
                                        .px(px(3.))
                                        .rounded(px(3.))
                                        .border_1()
                                        .border_color(p.accent)
                                        .bg(p.tint(0.32))
                                        .child(bar(30., p.fg)),
                                )
                                .child(bar(38., p.dim)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .gap(px(6.))
                                .p(px(7.))
                                .bg(p.view)
                                .child(bar(72., p.fg))
                                .child(bar(50., p.dim))
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(5.))
                                        .children([p.accent, p.ok, p.warn, p.error].map(|c| div().size(px(9.)).rounded_full().bg(c))),
                                ),
                        ),
                ),
            Self::Terminal(t) => {
                let c = |c: &rustconn_core::terminal_themes::Color| Hsla::from(Rgba { r: c.r, g: c.g, b: c.b, a: 1. });
                let part = |text: &'static str, i: usize| div().text_color(c(&t.palette[i])).child(text);
                let dots = |from: usize| {
                    div().flex().children(t.palette[from..from + 8].iter().map(|x| div().w(px(16.)).h(px(8.)).bg(c(x))))
                };
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .p(px(8.))
                    .gap(px(2.))
                    .bg(c(&t.background))
                    .text_color(c(&t.foreground))
                    .font_family(super::mono())
                    .text_size(px(11.))
                    .line_height(px(15.))
                    .child(div().flex().child(part("user@host", 2)).child(":").child(part("~/src", 4)).child("$ ls"))
                    .child(div().flex().gap(px(8.)).child(part("bin", 12)).child("notes").child(part("error", 1)))
                    .child(div().flex_1())
                    .child(dots(0))
                    .child(dots(8))
            }
        }
    }
}

/// What happened in such a list.
#[derive(Default, Clone, Copy, Debug)]
pub struct ListHit {
    pub clicked: Option<usize>,
    /// The row that was pressed twice.
    pub opened: Option<usize>,
    /// The row and the button in it.
    pub button: Option<(usize, usize)>,
}

/// What happened to a list row.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub clicked: bool,
    pub button: Option<usize>,
}

pub struct Drawn {
    pub element: AnyElement,
    pub close: bool,
    /// Drawn for the first time, so the keyboard belongs to it now.
    pub opened: bool,
    pub focus: Option<FocusHandle>,
}

const INNER: f32 = 14.;
/// Added to the row number of a double click.
const TWICE: usize = 1 << 32;

impl<'a, 'b> Form<'a, 'b> {
    fn new(window: &'a mut Window, cx: &'a mut Context<'b, MainView>, mem: &'a mut Mem) -> Self {
        let now = mem.inbox.take();
        Form {
            window,
            cx,
            mem,
            now,
            scope: vec![],
            seen: HashMap::new(),
            out: vec![vec![]],
            changed: false,
            close: false,
            title: String::new(),
            subtitle: String::new(),
            start: vec![],
            end: vec![],
            footer: vec![],
            enabled: true,
            first_input: None,
            alert: false,
            asked: false,
            cancels: false,
            dirty: false,
            filter: String::new(),
            bare: false,
            fill: false,
            matches: 0,
        }
    }

    /// Runs `draw` until everything that happened is dealt with.
    pub fn run<R>(
        window: &'a mut Window,
        cx: &'a mut Context<'b, MainView>,
        mem: &'a mut Mem,
        mut draw: impl FnMut(&mut Form) -> R,
    ) -> (Vec<AnyElement>, R, bool) {
        for _ in 0..3 {
            let mut f = Form::new(window, cx, mem);
            let again = !f.now.is_empty();
            let r = draw(&mut f);
            let done = (!again && !f.dirty) || f.close;
            let close = f.close;
            let parts = f.out.pop().unwrap_or_default();
            if done && f.mem.inbox.is_empty() {
                return (parts, r, close);
            }
            if close {
                return (parts, r, true);
            }
        }
        let mut f = Form::new(window, cx, mem);
        let r = draw(&mut f);
        let close = f.close;
        (f.out.pop().unwrap_or_default(), r, close)
    }

    /// Draws a whole dialog.
    pub fn dialog(
        window: &'a mut Window,
        cx: &'a mut Context<'b, MainView>,
        mem: &'a mut Mem,
        d: &mut dyn Dialog,
    ) -> Drawn {
        for pass in 0..4 {
            let mut f = Form::new(window, cx, mem);
            let again = !f.now.is_empty();
            d.draw(&mut f);
            f.mem.dirty |= f.changed;
            if (f.clicked(CLOSE) || f.asked) && d.can_close() && f.mem.may_close(d.guarded()) {
                f.close = true;
            }
            f.close |= f.mem.discard.get();
            if f.close || pass == 3 || (!again && !f.dirty && f.mem.inbox.is_empty()) {
                let close = f.close;
                let focus = f.first_input.take().filter(|_| !f.mem.focused_first);
                let opened = !std::mem::replace(&mut f.mem.focused_first, true);
                let size = d.size();
                return Drawn { element: f.assemble(size), close, opened, focus };
            }
        }
        unreachable!("the last pass returns")
    }

    fn assemble(mut self, (w, h): (f32, f32)) -> AnyElement {
        let p = pal();
        let body = self.out.pop().unwrap_or_default();
        let place = self.mem.place.clone();
        let grab = move |e: &MouseDownEvent, _: &mut Window, _: &mut App| place.grab(e.position);
        if self.alert {
            return div()
                .flex()
                .flex_col()
                .w(px(w.min(480.)))
                .max_h(relative(0.92))
                .rounded(R_DIALOG)
                .bg(p.dialog)
                .border_1()
                .border_color(p.outline)
                .shadow_xl()
                .child(
                    div()
                        .id("alert-body")
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .overflow_y_scroll()
                        .gap(px(14.))
                        .p(px(24.))
                        .child(
                            div()
                                .text_center()
                                .text_size(px(20.))
                                .font_weight(FontWeight::EXTRA_BOLD)
                                .child(self.title.clone())
                                .on_mouse_down(MouseButton::Left, grab),
                        )
                        .children(body),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .when(self.footer.len() > 2, |d| d.flex_col())
                        .gap(px(12.))
                        .px(px(24.))
                        .pb(px(24.))
                        .children(self.footer),
                )
                .into_any_element();
        }
        let scroll = self.scroll_handle(0);
        let fill = self.fill;
        let bare = self.bare;
        let mut end = std::mem::take(&mut self.end);
        if !self.cancels {
            let inbox = self.mem.inbox.clone();
            end.push(
                super::round_button("dialog-close", "x")
                    .on_click(move |_, _, _| inbox.push(CLOSE, Ev::Click))
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_col()
            .w(px(w))
            .when(h > 0., |d| d.h(px(h)))
            .max_w(relative(0.96))
            .max_h(relative(0.94))
            .rounded(R_DIALOG)
            .bg(p.dialog)
            .border_1()
            .border_color(p.outline)
            .overflow_hidden()
            .shadow_xl()
            .when(!bare, |d| d.child(div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(47.))
                    .px(px(8.))
                    .on_mouse_down(MouseButton::Left, grab)
                    .child(div().flex().flex_1().gap(px(6.)).children(self.start))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .min_w_0()
                            .child(div().truncate().font_weight(FontWeight::BOLD).child(self.title))
                            .when(!self.subtitle.is_empty(), |d| {
                                d.child(div().text_size(px(12.)).text_color(p.dim).child(self.subtitle))
                            }),
                    )
                    .child(div().flex().flex_1().justify_end().gap(px(6.)).children(end)),))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("dialog-body")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&scroll)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_none()
                                    .w_full()
                                    .when(bare, |d| d.pt(px(12.)))
                                    .when(fill, |d| d.h_full().min_h_0())
                                    .when(!fill, |d| d.max_w(px(if w > 800. { w } else { 640. })))
                                    .mx_auto()
                                    .px(px(18.))
                                    .pt(px(8.))
                                    .pb(px(if fill { 14. } else { 24. }))
                                    .gap(px(18.))
                                    .children(body),
                            ),
                    )
                    .vertical_scrollbar(&scroll),
            )
            .when(!self.footer.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_wrap()
                        .justify_center()
                        .gap(px(6.))
                        .px(px(8.))
                        .py(px(6.))
                        .border_t_1()
                        .border_color(p.line)
                        .children(self.footer),
                )
            })
            .into_any_element()
    }

    // ---- identity and events --------------------------------------------------

    pub fn id(&mut self, key: impl Hash) -> u64 {
        let mut h = DefaultHasher::new();
        self.scope.hash(&mut h);
        key.hash(&mut h);
        let base = h.finish();
        let n = self.seen.entry(base).or_insert(0);
        *n += 1;
        base.wrapping_add(u64::from(*n) - 1)
    }
    /// Keeps the rows of `f` apart from equal rows elsewhere.
    pub fn scope<R>(&mut self, key: impl Hash, f: impl FnOnce(&mut Self) -> R) -> R {
        let id = self.id(key);
        self.scope.push(id);
        let r = f(self);
        self.scope.pop();
        r
    }
    pub fn event(&mut self, id: u64) -> Option<Ev> {
        let at = self.now.iter().position(|e| e.0 == id)?;
        self.dirty = true;
        Some(self.now.remove(at).1)
    }
    pub fn clicked(&mut self, id: u64) -> bool {
        matches!(self.event(id), Some(Ev::Click | Ev::Submit))
    }
    /// A handler that reports a click on `id`.
    pub fn on_click(&self, id: u64) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let inbox = self.mem.inbox.clone();
        move |_, _, cx| {
            cx.stop_propagation();
            inbox.push(id, Ev::Click);
        }
    }
    pub fn scroll_handle(&mut self, key: u64) -> ScrollHandle {
        self.mem.scrolls.entry(key).or_default().clone()
    }
    pub fn add(&mut self, e: impl IntoElement) {
        if let Some(top) = self.out.last_mut() {
            top.push(e.into_any_element());
        }
    }
    /// What `f` adds, for placing it in an element.
    pub fn collect(&mut self, f: impl FnOnce(&mut Self)) -> Vec<AnyElement> {
        self.out.push(vec![]);
        f(self);
        self.out.pop().unwrap_or_default()
    }
    /// Rows drawn by `f` react only when `on`.
    pub fn enabled<R>(&mut self, on: bool, f: impl FnOnce(&mut Self) -> R) -> R {
        let old = self.enabled;
        self.enabled = old && on;
        let r = f(self);
        self.enabled = old;
        r
    }
    fn hidden(&mut self, title: &str, subtitle: &str) -> bool {
        if self.filter.is_empty() {
            return false;
        }
        let f = self.filter.to_lowercase();
        let hit = title.to_lowercase().contains(&f) || subtitle.to_lowercase().contains(&f);
        if hit {
            self.matches += 1;
        }
        !hit
    }

    // ---- header and footer ------------------------------------------------------

    pub fn title(&mut self, t: impl Into<String>) {
        self.title = t.into();
    }
    /// The dialog opens with the keyboard in the next field, not in the first.
    pub fn start_here(&mut self) {
        self.first_input = None;
    }
    /// Puts the keyboard in the first field without scrolling.
    pub fn focus_again(&mut self) {
        self.mem.focus_again();
    }
    /// Puts the keyboard in the first field again, for a new page.
    pub fn refocus(&mut self) {
        self.focus_again();
        self.mem.scrolls.remove(&0);
    }
    pub fn subtitle(&mut self, t: impl Into<String>) {
        self.subtitle = t.into();
    }
    /// Whether the X was pressed. Closes the dialog.
    pub fn wants_close(&mut self) -> bool {
        self.clicked(CLOSE)
    }
    pub fn cancel_button(&mut self) {
        self.cancels = true;
        self.asked |= self.header_start("Cancel");
    }
    pub fn header_start(&mut self, label: &str) -> bool {
        let id = self.id(("start", label));
        let b = text_button(id, &i18n(label), Look::Default, true).on_click(self.on_click(id));
        self.start.push(b.into_any_element());
        self.clicked(id)
    }
    pub fn header_start_icon(&mut self, name: &str, hint: &str) -> bool {
        let id = self.id(("start", name));
        let b = super::flat_button(("hs", id), name).tooltip(tip(i18n(hint))).on_click(self.on_click(id));
        self.start.push(b.into_any_element());
        self.clicked(id)
    }
    /// The main button at the right of the header, such as Save.
    pub fn header_end(&mut self, label: &str, on: bool) -> bool {
        let id = self.id(("end", label));
        let b = text_button(id, &i18n(label), Look::Suggested, on)
            .when(on, |d| d.on_click(self.on_click(id)));
        self.end.push(b.into_any_element());
        self.clicked(id) && on
    }
    pub fn header_end_icon(&mut self, name: &str, hint: &str) -> bool {
        let id = self.id(("end", name));
        let b = super::flat_button(("he", id), name).tooltip(tip(i18n(hint))).on_click(self.on_click(id));
        self.end.push(b.into_any_element());
        self.clicked(id)
    }
    pub fn footer_button(&mut self, label: &str, look: Look, on: bool) -> bool {
        let id = self.id(("footer", label));
        let b = text_button(id, &i18n(label), look, on)
            .when(self.alert, |d| d.flex_1().h(px(40.)))
            .when(on, |d| d.on_click(self.on_click(id)));
        self.footer.push(b.into_any_element());
        self.clicked(id) && on
    }
    /// The page switcher at the bottom of a dialog.
    pub fn tabs(&mut self, current: &mut usize, all: &[(&str, &str)]) {
        let p = pal();
        for (i, (name, label)) in all.iter().enumerate() {
            let id = self.id(("tab", i));
            if self.clicked(id) && *current != i {
                *current = i;
                self.mem.scrolls.remove(&0);
            }
            let on = *current == i;
            let e = div()
                .id(("tab", id))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(3.))
                .px(px(14.))
                .py(px(5.))
                .rounded(R_CONTROL)
                .cursor_pointer()
                .border_1()
                .border_color(if on { p.accent } else { gpui_kit::transparent_black() })
                .when(on, |d| d.bg(p.tint(0.32)))
                .when(!on, |d| d.hover(|s| s.bg(p.hover)))
                .child(icon(name, 16., p.fg))
                .child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).child(i18n(label)))
                .on_click(self.on_click(id));
            self.footer.push(e.into_any_element());
        }
    }

    // ---- blocks -------------------------------------------------------------------

    pub fn text(&mut self, t: impl Into<String>) {
        let t: String = t.into();
        let p = pal();
        let alert = self.alert;
        self.add(
            div().text_color(p.dim).when(alert, |d| d.text_center().text_color(p.fg)).child(t),
        );
    }
    /// A line that reports an outcome.
    pub fn status(&mut self, t: &str, error: bool) {
        if t.is_empty() {
            return;
        }
        let p = pal();
        self.add(div().px(px(4.)).text_color(if error { p.error } else { p.dim }).child(t.to_string()));
    }
    /// The large centered note of a page without content.
    pub fn empty(&mut self, name: &str, title: &str, text: &str) {
        let p = pal();
        self.add(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(10.))
                .py(px(48.))
                .child(icon(name, 72., p.dim))
                .child(div().text_size(px(22.)).font_weight(FontWeight::EXTRA_BOLD).child(i18n(title)))
                .child(div().text_color(p.dim).text_center().max_w(px(420.)).child(i18n(text))),
        );
    }
    /// What a dialog has to say, large and centered. Shown as given.
    pub fn summary(&mut self, name: &str, title: &str, text: &str) {
        let p = pal();
        self.add(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.))
                .py(px(8.))
                .child(icon(name, 32., p.fg))
                .child(div().text_size(px(20.)).font_weight(FontWeight::EXTRA_BOLD).child(title.to_string()))
                .child(div().text_color(p.dim).text_center().child(text.to_string())),
        );
    }
    /// A button with an icon over a title and a line below, for grids.
    pub fn tile(&mut self, key: impl Hash, name: &str, title: &str, subtitle: &str) -> bool {
        let id = self.id(("tile", key));
        let p = pal();
        let e = super::style::card()
            .id(("tile", id))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .p(px(10.))
            .min_h(px(84.))
            .cursor_pointer()
            .hover(|d| d.bg(p.hover))
            .child(super::sidebar::item_icon(name, 24., p.fg))
            .child(div().font_weight(FontWeight::SEMIBOLD).text_center().child(title.to_string()))
            .when(!subtitle.is_empty(), |d| {
                d.child(div().text_size(px(12.)).text_color(p.dim).text_center().child(subtitle.to_string()))
            })
            .on_click(self.on_click(id));
        self.add(e);
        self.clicked(id)
    }
    /// Previews of themes, side by side in rows. Gives the pressed one.
    pub fn swatches(&mut self, key: impl Hash, selected: Option<usize>, all: &[Swatch]) -> Option<usize> {
        let id = self.id(("swatches", key));
        let mut hit = None;
        while let Some(e) = self.event(id) {
            if let Ev::Pick(n) = e {
                hit = Some(n);
            }
        }
        let p = pal();
        let tiles = all.iter().enumerate().map(|(i, s)| {
            let on = selected == Some(i);
            let inbox = self.mem.inbox.clone();
            div()
                .id(("swatch", id.wrapping_add(i as u64)))
                .flex()
                .flex_col()
                .w(px(192.))
                .p(px(5.))
                .gap(px(5.))
                .rounded(R_CARD)
                .border_1()
                .border_color(if on { p.accent } else { gpui_kit::transparent_black() })
                .when(on, |d| d.bg(p.tint(0.32)))
                .when(!on, |d| d.hover(|s| s.bg(p.hover)))
                .cursor_pointer()
                .child(
                    div()
                        .h(px(84.))
                        .rounded(R_CONTROL)
                        .border_1()
                        .border_color(p.outline)
                        .overflow_hidden()
                        .child(s.preview.draw()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(5.))
                        .text_size(px(13.))
                        .when(on, |d| d.child(icon("check", 13., p.fg)))
                        .child(div().truncate().child(s.title.clone())),
                )
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    inbox.push(id, Ev::Pick(i));
                })
        });
        let row = div().flex().flex_wrap().w_full().gap(px(8.)).children(tiles.collect::<Vec<_>>());
        self.add(row);
        hit
    }
    /// What each closure adds, side by side in columns of the same width.
    pub fn columns<R>(&mut self, count: usize, mut f: impl FnMut(&mut Self, usize) -> R) -> Vec<R> {
        let mut row = div().flex().w_full().gap(px(10.));
        let mut all = vec![];
        for i in 0..count {
            let mut r = None;
            let v = self.collect(|s| r = Some(f(s, i)));
            row = row.child(div().flex().flex_col().flex_1().min_w(px(0.)).gap(px(8.)).children(v));
            all.extend(r);
        }
        self.add(row);
        all
    }
    /// A small heading in the content.
    pub fn heading(&mut self, t: &str) {
        self.add(div().font_weight(FontWeight::BOLD).child(i18n(t)));
    }
    /// Read-only monospace text that can be long.
    pub fn code(&mut self, t: &str, height: f32) {
        let p = pal();
        let id = self.id("code");
        self.add(
            div()
                .id(("code", id))
                .w_full()
                .max_h(px(height))
                .overflow_scroll()
                .p(px(10.))
                .rounded(R_CONTROL)
                .bg(p.view)
                .font_family(super::mono())
                .text_size(px(12.5))
                .children(t.lines().map(|l| div().whitespace_nowrap().min_h(px(17.)).child(l.to_string()))),
        );
    }
    /// A titled card of rows.
    pub fn group(&mut self, title: &str, description: &str, f: impl FnOnce(&mut Self)) {
        self.group_with(title, description, None, f);
    }
    /// A group whose heading has a button. Returns whether it was pressed.
    pub fn group_with(
        &mut self,
        title: &str,
        description: &str,
        button: Option<(&str, &str)>,
        f: impl FnOnce(&mut Self),
    ) -> bool {
        let p = pal();
        let key = title.to_string();
        let gid = self.id(("group", &key));
        let title_text = i18n(title);
        let description = i18n(description);
        let pressed = button.is_some_and(|_| self.clicked(gid));
        let whole = !self.filter.is_empty() && title_text.to_lowercase().contains(&self.filter.to_lowercase());
        let saved = whole.then(|| std::mem::take(&mut self.filter));
        self.scope.push(gid);
        let rows = self.collect(f);
        self.scope.pop();
        if let Some(s) = saved {
            self.filter = s;
        }
        if rows.is_empty() && (button.is_none() || !self.filter.is_empty()) {
            return pressed;
        }
        let n = rows.len();
        let click = self.on_click(gid);
        self.add(
            div()
                .flex()
                .flex_col()
                .w_full()
                .gap(px(8.))
                .when(!title_text.is_empty() || button.is_some(), |d| {
                    d.child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().font_weight(FontWeight::BOLD).child(title_text))
                                    .when(!description.is_empty(), |d| {
                                        d.child(div().text_size(px(13.)).text_color(p.dim).child(description))
                                    }),
                            )
                            .when_some(button, |d, (name, hint)| {
                                d.child(
                                    super::flat_button(("group", gid), name)
                                        .tooltip(tip(i18n(hint)))
                                        .on_click(click),
                                )
                            }),
                    )
                })
                .when(n > 0, |d| {
                    d.child(card().children(rows.into_iter().enumerate().map(|(i, r)| {
                        div().when(i > 0, |d| d.border_t_1().border_color(p.line)).child(r)
                    })))
                }),
        );
        pressed
    }
    pub fn buttons(&mut self, all: &[(&str, Look, bool)]) -> Option<usize> {
        let mut hit = None;
        let mut row = vec![];
        for (label, look, on) in all {
            let id = self.id(("button", *label));
            if self.clicked(id) && *on {
                hit = all.iter().position(|b| b.0 == *label);
            }
            row.push(
                text_button(id, &i18n(label), *look, *on)
                    .px(px(20.))
                    .when(*on, |d| d.on_click(self.on_click(id))),
            );
        }
        self.add(div().flex().flex_wrap().justify_center().gap(px(10.)).children(row));
        hit
    }
    pub fn button(&mut self, label: &str, look: Look) -> bool {
        self.buttons(&[(label, look, true)]).is_some()
    }

    // ---- rows -----------------------------------------------------------------------

    fn row(&self, title: &str, subtitle: &str) -> Div {
        let p = pal();
        div()
            .flex()
            .items_center()
            .w_full()
            .min_h(px(50.))
            .px(px(INNER))
            .py(px(6.))
            .gap(px(12.))
            .when(!self.enabled, |d| d.opacity(0.5))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().child(title.to_string()))
                    .when(!subtitle.is_empty(), |d| {
                        d.child(div().text_size(px(12.5)).text_color(p.dim).child(subtitle.to_string()))
                    }),
            )
    }
    pub fn switch(&mut self, title: &str, subtitle: &str, on: &mut bool) -> bool {
        let id = self.id(("switch", title));
        let hit = self.clicked(id) && self.enabled;
        if hit {
            *on = !*on;
            self.changed = true;
        }
        let (t, s) = (i18n(title), i18n(subtitle));
        if !self.hidden(&t, &s) {
            let p = pal();
            let e = self.enabled;
            let r = self
                .row(&t, &s)
                .id(("switch", id))
                .child(switch_view(*on))
                .when(e, |d| d.hover(|s| s.bg(p.hover)).cursor_pointer().on_click(self.on_click(id)));
            self.add(r);
        }
        hit
    }
    /// A check box with its label, for use outside of cards too.
    pub fn check(&mut self, title: &str, subtitle: &str, on: &mut bool) -> bool {
        let id = self.id(("check", title));
        let hit = self.clicked(id) && self.enabled;
        if hit {
            *on = !*on;
            self.changed = true;
        }
        let (t, s) = (i18n(title), i18n(subtitle));
        if !self.hidden(&t, &s) {
            let p = pal();
            let r = div()
                .id(("check", id))
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(INNER))
                .py(px(8.))
                .cursor_pointer()
                .when(!self.enabled, |d| d.opacity(0.5))
                .child(check_view(*on))
                .child(div().flex().flex_col().flex_1().min_w_0().child(t).when(!s.is_empty(), |d| {
                    d.child(div().text_size(px(12.5)).text_color(p.dim).child(s))
                }))
                .on_click(self.on_click(id));
            self.add(r);
        }
        hit
    }
    /// A row that can be pressed as a whole.
    pub fn action(&mut self, name: &str, title: &str, subtitle: &str) -> bool {
        let id = self.id(("action", title));
        let (t, s) = (i18n(title), i18n(subtitle));
        if !self.hidden(&t, &s) {
            let p = pal();
            let mut r = self.row(&t, &s);
            if !name.is_empty() {
                r = div()
                    .flex()
                    .items_center()
                    .child(div().pl(px(INNER)).child(icon(name, 16., p.fg)))
                    .child(div().flex_1().min_w_0().child(r));
            }
            let e = self.enabled;
            let r = r
                .id(("action", id))
                .child(div().pr(px(if name.is_empty() { 0. } else { INNER })).child(icon("chevron-right", 16., p.dim)))
                .when(e, |d| d.hover(|s| s.bg(p.hover)).cursor_pointer().on_click(self.on_click(id)));
            self.add(r);
        }
        self.clicked(id) && self.enabled
    }
    /// A row with a value at its right.
    pub fn info(&mut self, title: &str, value: &str) {
        let t = i18n(title);
        if !self.hidden(&t, value) {
            let p = pal();
            let r = self.row(&t, "").child(
                div().max_w(relative(0.65)).text_color(p.dim).text_right().child(value.to_string()),
            );
            self.add(r);
        }
    }
    /// A row with a button at its right.
    pub fn row_button(&mut self, title: &str, subtitle: &str, label: &str) -> bool {
        let id = self.id(("row-button", title, label));
        let (t, s) = (i18n(title), i18n(subtitle));
        if !self.hidden(&t, &s) {
            let on = self.enabled;
            let b = text_button(id, &i18n(label), Look::Default, on)
                .when(on, |d| d.on_click(self.on_click(id)));
            let r = self.row(&t, &s).child(b);
            self.add(r);
        }
        self.clicked(id) && self.enabled
    }
    /// A list entry: icon, texts that are shown as they are, marks and buttons.
    pub fn item(
        &mut self,
        key: impl Hash,
        name: &str,
        title: &str,
        subtitle: &str,
        marks: &[String],
        buttons: &[(&str, &str)],
        press: bool,
    ) -> Hit {
        let id = self.id(("item", key));
        let mut hit = Hit { clicked: press && self.clicked(id), button: None };
        let p = pal();
        let mut suffix: Vec<AnyElement> = marks
            .iter()
            .filter(|m| !m.is_empty())
            .map(|m| {
                div()
                    .flex_none()
                    .px(px(7.))
                    .rounded(R_CONTROL)
                    .bg(fade(p.accent, 0.25))
                    .text_size(px(12.))
                    .child(m.clone())
                    .into_any_element()
            })
            .collect();
        for (i, (n, hint)) in buttons.iter().enumerate() {
            let b = id.wrapping_add(1000 + i as u64);
            if self.clicked(b) {
                hit.button = Some(i);
            }
            suffix.push(
                super::flat_button(("item", b), n)
                    .tooltip(tip(i18n(hint)))
                    .on_click(self.on_click(b))
                    .into_any_element(),
            );
        }
        if self.hidden(title, subtitle) {
            return hit;
        }
        let row = self.row(title, subtitle).px(px(0.)).children(suffix);
        let r = div()
            .id(("item-row", id))
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(INNER))
            .when(!name.is_empty(), |d| d.child(super::sidebar::item_icon(name, 16., p.fg)))
            .child(div().flex_1().min_w_0().child(row))
            .when(press, |d| d.hover(|s| s.bg(p.hover)).cursor_pointer().on_click(self.on_click(id)));
        self.add(r);
        hit
    }
    /// A list whose rows can be selected. It scrolls in `height` pixels, or
    /// takes the room that is left when that is 0.
    pub fn list(&mut self, key: impl Hash, height: f32, selected: Option<usize>, rows: &[Row], reveal: bool) -> ListHit {
        let id = self.id(("list", key));
        let p = pal();
        let mut hit = ListHit::default();
        while let Some(e) = self.event(id) {
            if let Ev::Pick(n) = e {
                if n >= TWICE {
                    hit.opened = Some(n - TWICE);
                } else {
                    hit.clicked = Some(n);
                }
            }
        }
        let scroll = self.scroll_handle(id);
        if reveal && let Some(s) = selected {
            scroll.scroll_to_item(s);
        }
        let mut all = Vec::with_capacity(rows.len());
        for (i, r) in rows.iter().enumerate() {
            let inbox = self.mem.inbox.clone();
            let mut row = div()
                .id(("list-row", i))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .px(px(10.))
                .py(px(6.))
                .min_h(px(36.))
                .rounded(R_CONTROL)
                .cursor_pointer()
                .hover(|d| d.bg(p.hover))
                .when(selected == Some(i), |d| d.bg(p.tint(0.32)))
                .on_click(move |e: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    let twice = e.click_count() == 2;
                    inbox.push(id, Ev::Pick(if twice { i + TWICE } else { i }));
                })
                .when(!r.icon.is_empty(), |d| d.child(super::sidebar::item_icon(&r.icon, 16., p.fg)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(r.title.clone()))
                        .when(!r.subtitle.is_empty(), |d| {
                            d.child(div().truncate().text_size(px(12.)).text_color(p.dim).child(r.subtitle.clone()))
                        }),
                )
                .children(r.marks.iter().filter(|m| !m.is_empty()).map(|m| {
                    div()
                        .flex_none()
                        .px(px(7.))
                        .rounded(R_CONTROL)
                        .bg(fade(p.accent, 0.25))
                        .text_size(px(12.))
                        .child(m.clone())
                }))
                .when(!r.end.is_empty(), |d| {
                    d.child(div().flex_none().text_size(px(12.5)).text_color(p.dim).child(r.end.clone()))
                });
            for (n, (name, hint)) in r.buttons.iter().enumerate() {
                let b = id.wrapping_add((i as u64 + 1) * 64 + n as u64);
                if self.clicked(b) {
                    hit.button = Some((i, n));
                }
                row = row.child(
                    super::flat_button(("list-button", b), name).tooltip(tip(i18n(hint))).on_click(self.on_click(b)),
                );
            }
            all.push(row);
        }
        self.add(
            div()
                .relative()
                .w_full()
                .when(height > 0., |d| d.max_h(px(height)))
                .when(height <= 0., |d| d.flex_1().min_h_0())
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(("list", id))
                        .flex()
                        .flex_col()
                        .w_full()
                        .min_h_0()
                        .when(height <= 0., |d| d.flex_1())
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .children(all),
                )
                .vertical_scrollbar(&scroll),
        );
        hit
    }
    /// Two columns that fill the window, the left one `width` wide.
    pub fn sides<R>(&mut self, width: f32, left: impl FnOnce(&mut Self) -> R, right: impl FnOnce(&mut Self)) -> R {
        self.fill = true;
        let p = pal();
        let mut r = None;
        let l = self.collect(|f| r = Some(left(f)));
        let c = self.collect(right);
        self.add(
            div()
                .flex()
                .w_full()
                .flex_1()
                .min_h_0()
                .gap(px(14.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .w(px(width))
                        .min_h_0()
                        .gap(px(10.))
                        .pr(px(12.))
                        .border_r_1()
                        .border_color(p.line)
                        .children(l),
                )
                .child(div().flex().flex_col().flex_1().min_w_0().min_h_0().gap(px(10.)).children(c)),
        );
        r.expect("the left side was drawn")
    }
    /// Read-only text that fills the room that is left.
    pub fn text_view(&mut self, t: &str) {
        let p = pal();
        let id = self.id("text-view");
        let scroll = self.scroll_handle(id);
        let lines: Rc<Vec<SharedString>> = Rc::new(t.lines().map(|l| SharedString::from(l.to_string())).collect());
        let _ = scroll;
        self.add(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .w_full()
                .p(px(8.))
                .rounded(R_CONTROL)
                .bg(p.view)
                .font_family(super::mono())
                .text_size(px(12.5))
                .child(
                    uniform_list(("text-view", id), lines.len(), move |range, _, _| {
                        range
                            .map(|i| div().h(px(18.)).whitespace_nowrap().child(lines[i].clone()))
                            .collect::<Vec<_>>()
                    })
                    .size_full(),
                ),
        );
    }
    /// A field for an icon: its name or an emoji, with a chooser.
    pub fn icon_field(&mut self, title: &str, subtitle: &str, value: &mut String, hint: &str) -> bool {
        let id = self.id(("icon", title));
        let typed = self.entry_hint(title, subtitle, value, hint);
        let mut hit = typed;
        if let Some(Ev::Text(t)) = self.event(id) {
            *value = t;
            self.changed = true;
            hit = true;
        }
        let shown = value.trim();
        let name = if shown.is_empty() { "image" } else { shown };
        let pressed = self.item(("icon", title), name, &i18n("Choose Icon"), "", &[], &[], true).clicked;
        if pressed {
            let inbox = self.mem.inbox.clone();
            super::dialogs::icon_picker::open(value.clone(), move |v| inbox.push(id, Ev::Text(v)));
        }
        hit
    }
    pub fn combo<S: AsRef<str>>(
        &mut self,
        title: &str,
        subtitle: &str,
        at: &mut usize,
        options: &[S],
    ) -> bool {
        let id = self.id(("combo", title));
        let mut hit = false;
        if let Some(Ev::Pick(i)) = self.event(id)
            && i != *at
        {
            *at = i;
            self.changed = true;
            hit = true;
        }
        let (t, s) = (i18n(title), i18n(subtitle));
        if !self.hidden(&t, &s) {
            let p = pal();
            let names: Vec<String> = options.iter().map(|o| o.as_ref().to_string()).collect();
            let label = names.get(*at).cloned().unwrap_or_default();
            let (current, inbox) = (*at, self.mem.inbox.clone());
            let e = self.enabled;
            let open = self.cx.listener(move |v, e: &ClickEvent, _, cx| {
                cx.stop_propagation();
                let items = names
                    .iter()
                    .enumerate()
                    .map(|(i, n)| {
                        let inbox = inbox.clone();
                        Item::call(n.clone(), move || inbox.push(id, Ev::Pick(i))).check(i == current)
                    })
                    .collect();
                v.open_menu(items, e.position(), cx);
                if let Some(m) = &mut v.menu {
                    m.cursor = Some(current);
                    m.scroll.scroll_to_item(current);
                }
            });
            let r = self
                .row(&t, &s)
                .id(("combo", id))
                .child(div().max_w(relative(0.55)).truncate().child(label))
                .child(icon("chevron-down", 14., p.fg))
                .when(e, |d| d.hover(|s| s.bg(p.hover)).cursor_pointer().on_click(open));
            self.add(r);
        }
        hit
    }
    /// A choice among the values of an enum.
    pub fn pick<T: Clone + PartialEq>(
        &mut self,
        title: &str,
        subtitle: &str,
        value: &mut T,
        options: &[(T, String)],
    ) -> bool {
        let mut at = options.iter().position(|o| o.0 == *value).unwrap_or(usize::MAX);
        let names: Vec<&str> = options.iter().map(|o| o.1.as_str()).collect();
        let hit = self.combo(title, subtitle, &mut at, &names);
        if hit && let Some(o) = options.get(at) {
            *value = o.0.clone();
        }
        hit
    }
    /// A section that opens and closes.
    pub fn expander(&mut self, title: &str, subtitle: &str, f: impl FnOnce(&mut Self)) {
        let id = self.id(("expander", title));
        // Open sections are remembered as scroll handles are: by id.
        let mut open = self.mem.scrolls.contains_key(&id);
        if self.clicked(id) {
            open = !open;
            if open {
                self.mem.scrolls.insert(id, ScrollHandle::new());
            } else {
                self.mem.scrolls.remove(&id);
            }
        }
        let (t, s) = (i18n(title), i18n(subtitle));
        let p = pal();
        let searching = !self.filter.is_empty();
        let rows = if open || searching { self.scope(("in", id), |x| x.collect(f)) } else { vec![] };
        if searching {
            for r in rows {
                self.add(r);
            }
            return;
        }
        let r = self
            .row(&t, &s)
            .id(("expander", id))
            .child(icon(if open { "chevron-up" } else { "chevron-down" }, 16., p.dim))
            .hover(|s| s.bg(p.hover))
            .cursor_pointer()
            .on_click(self.on_click(id));
        self.add(r);
        for r in rows {
            self.add(div().bg(fade(p.fg, 0.03)).child(r));
        }
    }

    // ---- text -------------------------------------------------------------------------

    /// The text field for `id`, in step with `value`. True when the user typed.
    pub fn input(
        &mut self,
        id: u64,
        value: &mut String,
        hint: &str,
        masked: bool,
    ) -> (Entity<InputState>, bool) {
        if !self.mem.slots.contains_key(&id) {
            let (v, h) = (value.clone(), hint.to_string());
            let window = &mut *self.window;
            let state = self
                .cx
                .new(|cx| InputState::new(window, cx).default_value(v).placeholder(h).masked(masked));
            let end = value.len();
            state.update(self.cx, |s, cx| s.set_selected_range(end..end, cx));
            let inbox = self.mem.inbox.clone();
            let sub = self.cx.subscribe(&state, move |_, _, e: &InputEvent, cx| {
                if let InputEvent::PressEnter { .. } = e {
                    inbox.push(id, Ev::Submit);
                }
                cx.notify();
            });
            let slot = Slot { line: Some(state), area: None, last: value.clone(), _sub: sub };
            self.mem.slots.insert(id, slot);
        }
        let slot = self.mem.slots.get_mut(&id).expect("just added");
        let state = slot.line.clone().expect("a line");
        let typed = state.read(self.cx).value().to_string();
        let mut hit = false;
        if typed != slot.last {
            slot.last.clone_from(&typed);
            *value = typed;
            hit = true;
            self.changed = true;
            self.dirty = true;
        } else if *value != slot.last {
            slot.last.clone_from(value);
            let v = value.clone();
            state.update(self.cx, |s, cx| {
                let end = v.len();
                s.set_value(v, self.window, cx);
                s.set_selected_range(end..end, cx);
            });
        }
        if self.first_input.is_none() && self.enabled {
            self.first_input = Some(state.read(self.cx).focus_handle(self.cx));
        }
        (state, hit)
    }
    /// Whether Enter was pressed in the field that was drawn last with `id`.
    pub fn submitted(&mut self, id: u64) -> bool {
        matches!(self.event(id), Some(Ev::Submit))
    }
    fn text_row(
        &mut self,
        title: &str,
        subtitle: &str,
        value: &mut String,
        hint: &str,
        masked: bool,
        browse: Option<bool>,
    ) -> (bool, bool) {
        let id = self.id(("text", title));
        let (t, s) = (i18n(title), i18n(subtitle));
        if self.hidden(&t, &s) {
            return (false, false);
        }
        let mut hit = false;
        let pick = id.wrapping_add(1);
        if let Some(Ev::Paths(paths)) = self.event(pick)
            && let Some(first) = paths.first()
        {
            *value = first.display().to_string();
            self.changed = true;
            hit = true;
        }
        let (state, typed) = self.input(id, value, hint, masked);
        let enter = self.submitted(id);
        let p = pal();
        let e = self.enabled;
        let focus = state.read(self.cx).focus_handle(self.cx);
        let mut input = Input::new(&state).appearance(false).disabled(!e).w_full().px(px(0.));
        if masked {
            input = input.mask_toggle();
        }
        let r = div()
            .id(("text", id))
            .flex()
            .items_center()
            .w_full()
            .min_h(px(54.))
            .px(px(INNER))
            .gap(px(8.))
            .when(!e, |d| d.opacity(0.5))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .py(px(4.))
                    .when(!t.is_empty(), |d| {
                        d.child(div().text_size(px(12.)).text_color(p.dim).child(t))
                    })
                    .child(div().h(px(26.)).flex().items_center().child(input))
                    .when(!s.is_empty(), |d| {
                        d.child(div().text_size(px(12.)).text_color(p.dim).child(s))
                    }),
            )
            .when_some(browse, |d, dirs| {
                let inbox = self.mem.inbox.clone();
                d.child(super::flat_button(("browse", id), "folder-open").tooltip(tip(i18n("Browse"))).on_click(
                    move |_, _, cx| {
                        cx.stop_propagation();
                        let inbox = inbox.clone();
                        super::choose_paths(dirs, false, move |p| inbox.push(pick, Ev::Paths(p)));
                    },
                ))
            })
            .on_click(move |_, window, cx| focus.focus(window, cx));
        self.add(r);
        (hit || typed, enter)
    }
    pub fn entry(&mut self, title: &str, value: &mut String) -> bool {
        self.text_row(title, "", value, "", false, None).0
    }
    /// A text field with a hint in it and a line below it.
    pub fn entry_hint(&mut self, title: &str, subtitle: &str, value: &mut String, hint: &str) -> bool {
        self.text_row(title, subtitle, value, hint, false, None).0
    }
    /// Like `entry`; true when Enter was pressed in it.
    pub fn entry_enter(&mut self, title: &str, value: &mut String) -> bool {
        self.text_row(title, "", value, "", false, None).1
    }
    pub fn password(&mut self, title: &str, value: &mut String) -> bool {
        self.text_row(title, "", value, "", true, None).0
    }
    pub fn password_enter(&mut self, title: &str, value: &mut String) -> bool {
        self.text_row(title, "", value, "", true, None).1
    }
    /// A path with a button that opens the file chooser.
    pub fn path(&mut self, title: &str, subtitle: &str, value: &mut String, folders: bool) -> bool {
        self.text_row(title, subtitle, value, "", false, Some(folders)).0
    }
    pub fn opt_entry(&mut self, title: &str, value: &mut Option<String>) -> bool {
        self.opt_entry_hint(title, "", value, "")
    }
    pub fn opt_entry_hint(
        &mut self,
        title: &str,
        subtitle: &str,
        value: &mut Option<String>,
        hint: &str,
    ) -> bool {
        let mut s = value.clone().unwrap_or_default();
        let hit = self.entry_hint(title, subtitle, &mut s, hint);
        if hit {
            *value = Some(s).filter(|s| !s.is_empty());
        }
        hit
    }
    pub fn opt_path(
        &mut self,
        title: &str,
        subtitle: &str,
        value: &mut Option<PathBuf>,
        folders: bool,
    ) -> bool {
        let mut s = value.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        let hit = self.path(title, subtitle, &mut s, folders);
        if hit {
            *value = Some(PathBuf::from(&s)).filter(|_| !s.is_empty());
        }
        hit
    }
    /// A search field without a card.
    pub fn search(&mut self, hint: &str, value: &mut String) -> bool {
        let old = value.clone();
        self.search_enter(hint, value) || *value != old
    }
    /// The same; true when Enter was pressed in it.
    pub fn search_enter(&mut self, hint: &str, value: &mut String) -> bool {
        let id = self.id(("search", hint));
        let (state, _) = self.input(id, value, &i18n(hint), false);
        let enter = self.submitted(id);
        let p = pal();
        self.add(
            div()
                .flex()
                .flex_none()
                .items_center()
                .w_full()
                .h(px(36.))
                .px(px(10.))
                .gap(px(8.))
                .rounded(R_CONTROL)
                .bg(p.button)
                .child(icon("search", 16., p.dim))
                .child(Input::new(&state).appearance(false).cleanable(true).w_full().px(px(0.))),
        );
        enter
    }
    /// Several lines of text.
    /// Lines of code that fill the rest of a window.
    pub fn code_area(&mut self, key: &str, value: &mut String) -> bool {
        self.scope(("code", key), |f| f.area("", value, 0))
    }
    pub fn area(&mut self, title: &str, value: &mut String, rows: u32) -> bool {
        let id = self.id(("area", title));
        let t = i18n(title);
        if self.hidden(&t, "") {
            return false;
        }
        if !self.mem.slots.contains_key(&id) {
            let v = value.clone();
            let window = &mut *self.window;
            let state = self.cx.new(|cx| TextareaState::new(window, cx).default_value(v));
            let sub = self.cx.subscribe(&state, |_, _, _: &InputEvent, cx| cx.notify());
            let slot = Slot { line: None, area: Some(state), last: value.clone(), _sub: sub };
            self.mem.slots.insert(id, slot);
        }
        let slot = self.mem.slots.get_mut(&id).expect("just added");
        let state = slot.area.clone().expect("an area");
        let typed = state.read(self.cx).value().to_string();
        let mut hit = false;
        if typed != slot.last {
            slot.last.clone_from(&typed);
            *value = typed;
            hit = true;
            self.changed = true;
            self.dirty = true;
        } else if *value != slot.last {
            slot.last.clone_from(value);
            let v = value.clone();
            state.update(self.cx, |s, cx| s.set_value(v, self.window, cx));
        }
        let p = pal();
        let fill = rows == 0;
        self.add(
            div()
                .flex()
                .flex_col()
                .w_full()
                .when(fill, |d| d.flex_1().min_h_0())
                .px(px(INNER))
                .py(px(8.))
                .gap(px(4.))
                .when(!t.is_empty(), |d| d.child(div().text_size(px(12.)).text_color(p.dim).child(t)))
                .child(
                    div()
                        .font_family(super::mono())
                        .text_size(px(13.))
                        .rounded(R_CONTROL)
                        .bg(p.view)
                        .when(fill, |d| d.flex_1().min_h_0())
                        .child(if fill {
                            Textarea::new(&state).appearance(false).h_full()
                        } else {
                            Textarea::new(&state).appearance(false).h(px(rows as f32 * 20. + 12.))
                        }),
                ),
        );
        hit
    }

    // ---- numbers ------------------------------------------------------------------------

    pub fn float(
        &mut self,
        title: &str,
        subtitle: &str,
        value: &mut f64,
        range: (f64, f64),
        step: f64,
        digits: usize,
    ) -> bool {
        let id = self.id(("number", title));
        let (t, s) = (i18n(title), i18n(subtitle));
        if self.hidden(&t, &s) {
            return false;
        }
        let show = |v: f64| format!("{v:.digits$}");
        let (less, more) = (id.wrapping_add(1), id.wrapping_add(2));
        let mut new = *value;
        if self.clicked(less) {
            new -= step;
        }
        if self.clicked(more) {
            new += step;
        }
        let pressed = new != *value;
        // While the text is being typed it may not be a number in range yet.
        let mut text = match self.mem.slots.get(&id) {
            Some(slot) if !pressed && slot.last.parse::<f64>().is_ok_and(|v| (v.clamp(range.0, range.1) - *value).abs() < 1e-9) => slot.last.clone(),
            Some(slot) if !pressed && slot.last.is_empty() => String::new(),
            _ => show(new.clamp(range.0, range.1)),
        };
        let first = self.first_input.take();
        let (state, typed) = self.input(id, &mut text, "", false);
        // A number is not what a dialog starts typing into.
        self.first_input = first;
        if typed && let Ok(v) = text.trim().replace(',', ".").parse::<f64>() {
            new = v;
        }
        new = new.clamp(range.0, range.1);
        let hit = (new - *value).abs() > 1e-9;
        if hit {
            *value = new;
            self.changed = true;
        }
        let p = pal();
        let e = self.enabled;
        let step_button = |name: &str, b: u64, f: &Self| {
            super::flat_button(("step", b), name).when(e, |d| d.on_click(f.on_click(b)))
        };
        let r = self
            .row(&t, &s)
            .child(div().w(px(76.)).child(Input::new(&state).appearance(false).disabled(!e).px(px(0.))))
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .child(step_button("minus", less, self))
                    .child(step_button("plus", more, self)),
            )
            .when(!e, |d| d.text_color(p.dim));
        self.add(r);
        hit
    }
    pub fn number<T>(&mut self, title: &str, subtitle: &str, value: &mut T, range: (i64, i64), step: i64) -> bool
    where
        T: Copy + TryFrom<i64> + TryInto<i64>,
    {
        let mut v = (*value).try_into().unwrap_or(range.0) as f64;
        let hit = self.float(title, subtitle, &mut v, (range.0 as f64, range.1 as f64), step as f64, 0);
        if hit && let Ok(n) = T::try_from(v.round() as i64) {
            *value = n;
        }
        hit
    }

    // ---- others ---------------------------------------------------------------------------

    /// Records a key combination.
    pub fn recorder(&mut self, title: &str, subtitle: &str, accel: &mut String, clear: bool) -> bool {
        let id = self.id(("keys", title));
        let mut hit = false;
        match self.event(id) {
            Some(Ev::Click) => {
                self.mem.recording = if self.mem.recording == Some(id) { None } else { Some(id) };
            }
            Some(Ev::Text(a)) => {
                self.mem.recording = None;
                if a == "BackSpace" {
                    accel.clear();
                } else {
                    *accel = a;
                }
                hit = true;
            }
            _ => {}
        }
        let reset = id.wrapping_add(1);
        if self.clicked(reset) {
            accel.clear();
            hit = true;
        }
        self.changed |= hit;
        if self.hidden(title, subtitle) {
            return hit;
        }
        let p = pal();
        let waiting = self.mem.recording == Some(id);
        let label = if waiting {
            i18n("Press keys…")
        } else if accel.is_empty() {
            i18n("Disabled")
        } else {
            crate::accel::labels(accel)
        };
        let r = self
            .row(title, subtitle)
            .child(
                text_button(id, &label, if waiting { Look::Suggested } else { Look::Default }, true)
                    .on_click(self.on_click(id)),
            )
            .when(clear, |d| {
                d.child(
                    super::flat_button(("reset", reset), "undo-2")
                        .tooltip(tip(i18n("Reset to default")))
                        .on_click(self.on_click(reset)),
                )
            })
            .text_color(p.fg);
        self.add(r);
        hit
    }
    /// A color as `#rrggbb` with a swatch.
    pub fn color(&mut self, title: &str, value: &mut Option<String>) -> bool {
        let id = self.id(("color", title));
        let t = i18n(title);
        if self.hidden(&t, "") {
            return false;
        }
        let mut s = value.clone().unwrap_or_default();
        let (state, hit) = self.input(id, &mut s, &i18n("Default"), false);
        if hit {
            *value = Some(s).filter(|s| !s.trim().is_empty());
        }
        let p = pal();
        let swatch = value
            .as_deref()
            .map(rustconn_core::terminal_themes::Color::from_hex)
            .map(|c| Hsla::from(Rgba { r: c.r, g: c.g, b: c.b, a: 1. }));
        let r = self
            .row(&t, "")
            .child(div().w(px(90.)).child(Input::new(&state).appearance(false).px(px(0.))))
            .child(
                div()
                    .size(px(26.))
                    .rounded(R_CONTROL)
                    .border_1()
                    .border_color(p.line)
                    .when_some(swatch, |d, c| d.bg(c)),
            );
        self.add(r);
        hit
    }
    pub fn progress(&mut self, part: f32) {
        let p = pal();
        self.add(
            div().w_full().h(px(8.)).rounded_full().bg(p.button).child(
                div().h_full().rounded_full().bg(p.accent).w(relative(part.clamp(0., 1.))),
            ),
        );
    }
    /// Opens the file chooser; the answer comes in a later draw through `chosen`.
    pub fn choose_files(&mut self, key: &str, folders: bool, many: bool) {
        let inbox = self.mem.inbox.clone();
        let id = file_id(key);
        super::choose_paths(folders, many, move |p| inbox.push(id, Ev::Paths(p)));
    }
    pub fn save_file(&mut self, key: &str, name: &str) {
        let inbox = self.mem.inbox.clone();
        let id = file_id(key);
        super::choose_new_path(name, move |p| inbox.push(id, Ev::Paths(vec![p])));
    }
    pub fn chosen(&mut self, key: &str) -> Option<Vec<PathBuf>> {
        match self.event(file_id(key)) {
            Some(Ev::Paths(p)) => Some(p),
            _ => None,
        }
    }
}

/// Id of the X of every dialog.
pub const CLOSE: u64 = 1;

fn file_id(key: &str) -> u64 {
    let mut h = DefaultHasher::new();
    ("file", key).hash(&mut h);
    h.finish()
}

pub fn text_button(id: u64, label: &str, look: Look, on: bool) -> Stateful<Div> {
    let p = pal();
    let (bg, edge) = match look {
        Look::Default => (p.raised, p.outline),
        Look::Suggested => (p.tint(0.35), p.accent),
        Look::Destructive => (fade(p.error, 0.22), p.error),
    };
    let edge_hover = if look == Look::Default { p.accent } else { p.fg };
    div()
        .id(("button", id))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(34.))
        .px(px(14.))
        .rounded(R_CONTROL)
        .bg(bg)
        .border_1()
        .border_color(edge)
        .text_color(p.fg)
        .font_weight(FontWeight::MEDIUM)
        .child(label.to_string())
        .when(on, |d| d.cursor_pointer().hover(move |s| s.border_color(edge_hover)))
        .when(!on, |d| d.opacity(0.5))
}

impl Mem {
    /// The first field gets the keyboard when the dialog is drawn again.
    pub fn focus_again(&mut self) {
        self.focused_first = false;
    }
}

#[cfg(test)]
mod tests {
    use std::prelude::v1::test;

    use super::*;

    #[test]
    fn a_dialog_follows_the_pointer_and_stays_in_reach() {
        let (p, window) = (Place::default(), size(px(1000.), px(800.)));
        assert_eq!(p.offset(window), Point::default());
        assert!(!p.drag(point(px(5.), px(5.)), window), "not pressed");
        p.grab(point(px(500.), px(100.)));
        assert!(p.drag(point(px(700.), px(150.)), window));
        assert_eq!(p.offset(window), point(px(200.), px(50.)));
        p.drag(point(px(5000.), px(-90.)), window);
        assert_eq!(p.offset(window), point(px(500.), px(-100.)));
        p.release();
        assert!(!p.drag(point(px(1.), px(1.)), window));
        p.grab(point(px(500.), px(100.)));
        p.drag(point(px(510.), px(100.)), window);
        assert_eq!(p.offset(window).x, px(510.), "a second drag goes on from there");
        assert_eq!(p.offset(size(px(500.), px(400.))), Point::default());
    }
}
