//! Popup menus. A submenu slides over its parent, as GNOME menus do.
use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::style::{R_CARD, R_CONTROL, icon, pal, tip};
use super::{MainView, run_action};
use crate::i18n::i18n;

#[derive(Clone)]
pub enum Kind {
    Act(Rc<dyn Fn()>),
    Sub(Vec<Item>),
    Sep,
    Head,
}

#[derive(Clone)]
pub struct Item {
    pub label: String,
    pub icon: Option<String>,
    pub accel: Option<String>,
    pub kind: Kind,
    pub checked: Option<bool>,
    pub enabled: bool,
}

impl Item {
    fn base(label: String, kind: Kind) -> Self {
        Self { label, icon: None, accel: None, kind, checked: None, enabled: true }
    }
    /// An entry for a named window action. The label is translated here.
    pub fn action(label: &str, action: &str) -> Self {
        let a = action.to_string();
        let mut i = Self::base(i18n(label), Kind::Act(Rc::new(move || run_action(&a))));
        i.accel = crate::accel::label_for(action);
        i
    }
    pub fn call(label: impl Into<String>, f: impl Fn() + 'static) -> Self {
        Self::base(label.into(), Kind::Act(Rc::new(f)))
    }
    pub fn sub(label: &str, items: Vec<Self>) -> Self {
        Self::base(i18n(label), Kind::Sub(items))
    }
    pub fn sep() -> Self {
        Self::base(String::new(), Kind::Sep)
    }
    pub fn head(label: impl Into<String>) -> Self {
        Self::base(label.into(), Kind::Head)
    }
    pub fn icon(mut self, name: impl Into<String>) -> Self {
        self.icon = Some(name.into());
        self
    }
    pub fn check(mut self, on: bool) -> Self {
        self.checked = Some(on);
        self
    }
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
    /// Shows a fixed key, in the notation of the settings file.
    pub fn accel(mut self, key: &str) -> Self {
        self.accel = crate::accel::parse(key).map(|a| a.label());
        self
    }
    /// Shows the key bound to a window action.
    pub fn accel_of(mut self, action: &str) -> Self {
        self.accel = crate::accel::label_for(action);
        self
    }
    fn active(&self) -> bool {
        self.enabled && matches!(self.kind, Kind::Act(_) | Kind::Sub(_))
    }
}

pub struct OpenMenu {
    pub items: Vec<Item>,
    pub at: Point<Pixels>,
    pub path: Vec<usize>,
    pub cursor: Option<usize>,
    /// Typed text that narrows a long list.
    pub filter: String,
    pub scroll: ScrollHandle,
    pub width: f32,
}

impl OpenMenu {
    pub fn new(items: Vec<Item>, at: Point<Pixels>) -> Self {
        Self {
            items,
            at,
            path: vec![],
            cursor: None,
            filter: String::new(),
            scroll: ScrollHandle::new(),
            width: 240.,
        }
    }
    fn level(&self) -> (&[Item], Option<&str>) {
        let (mut items, mut title) = (&self.items[..], None);
        for i in &self.path {
            if let Some(Item { kind: Kind::Sub(s), label, .. }) = items.get(*i) {
                (items, title) = (s, Some(label.as_str()));
            }
        }
        (items, title)
    }
    fn shown(&self) -> Vec<(usize, &Item)> {
        let f = self.filter.to_lowercase();
        let level = self.level().0;
        let mut out: Vec<(usize, &Item)> = Vec::new();
        for (i, it) in level.iter().enumerate() {
            let keep = f.is_empty() || (it.active() && it.label.to_lowercase().contains(&f));
            // No separator at the start, at the end or next to another.
            let sep = matches!(it.kind, Kind::Sep);
            let after_sep = out.last().is_none_or(|(_, l)| matches!(l.kind, Kind::Sep));
            if keep && !(sep && after_sep) {
                out.push((i, it));
            }
        }
        while out.last().is_some_and(|(_, l)| matches!(l.kind, Kind::Sep)) {
            out.pop();
        }
        out
    }
}

impl MainView {
    pub fn open_menu(&mut self, items: Vec<Item>, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some(OpenMenu::new(items, at));
        cx.notify();
    }
    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(m) = &mut self.menu else { return };
        let Some(item) = m.level().0.get(index).cloned() else { return };
        if !item.enabled {
            return;
        }
        match item.kind {
            Kind::Act(f) => {
                self.menu = None;
                f();
            }
            Kind::Sub(_) => {
                m.path.push(index);
                m.cursor = None;
                m.filter.clear();
            }
            _ => {}
        }
        cx.notify();
    }
    /// Key presses while a menu is open. All of them stay in the menu.
    pub fn menu_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) {
        let Some(m) = &mut self.menu else { return };
        let active: Vec<usize> = m.shown().iter().filter(|(_, i)| i.active()).map(|(n, _)| *n).collect();
        let here = m.cursor.and_then(|c| active.iter().position(|a| *a == c));
        match k.key.as_str() {
            "escape" => self.menu = None,
            "left" | "backspace" if m.filter.is_empty() => {
                if m.path.pop().is_none() && k.key == "backspace" {
                    self.menu = None;
                }
            }
            "backspace" => {
                m.filter.pop();
            }
            "down" | "tab" => {
                m.cursor = active.get(here.map_or(0, |h| (h + 1) % active.len().max(1))).copied();
            }
            "up" => {
                let n = active.len().max(1);
                m.cursor = active.get(here.map_or(n - 1, |h| (h + n - 1) % n)).copied();
            }
            "enter" | "right" | "space" if m.cursor.is_some() => {
                let c = m.cursor.unwrap_or_default();
                self.choose(c, cx);
            }
            _ => {
                if let Some(c) = k.key_char.as_ref().filter(|_| !k.modifiers.control && !k.modifiers.alt)
                    && active.len() + m.filter.len() > 8
                {
                    m.filter.push_str(c);
                    m.cursor = None;
                }
            }
        }
        if let Some(m) = &self.menu
            && let Some(c) = m.cursor
            && let Some(at) = m.shown().iter().position(|(i, _)| *i == c)
        {
            m.scroll.scroll_to_item(at);
        }
        cx.notify();
    }

    pub fn render_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = self.menu.as_ref()?;
        let p = pal();
        let title = m.level().1.map(str::to_string);
        let shown = m.shown();
        let any_check = shown.iter().any(|(_, i)| i.checked.is_some());
        let rows = shown.into_iter().map(|(i, it)| match &it.kind {
            Kind::Sep => div().h(px(1.)).my(px(4.)).mx(px(4.)).flex_none().bg(p.line).into_any_element(),
            Kind::Head => div()
                .px(px(12.))
                .py(px(6.))
                .text_size(px(12.))
                .font_weight(FontWeight::BOLD)
                .text_color(p.dim)
                .child(it.label.clone())
                .into_any_element(),
            _ => div()
                .id(("menu", i))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .min_h(px(30.))
                .px(px(12.))
                .rounded(R_CONTROL)
                .when(m.cursor == Some(i), |d| d.bg(p.hover))
                .when(it.enabled, |d| d.hover(|s| s.bg(p.hover)).cursor_pointer())
                .when(!it.enabled, |d| d.opacity(0.45))
                .when(any_check, |d| {
                    d.child(div().size(px(14.)).flex_none().when(it.checked == Some(true), |d| {
                        d.child(icon("check", 14., p.fg))
                    }))
                })
                .when_some(it.icon.clone(), |d, n| d.child(super::sidebar::item_icon(&n, 16., p.fg)))
                .child(div().flex_1().min_w_0().truncate().child(it.label.clone()))
                .when_some(it.accel.clone(), |d, a| d.child(div().text_size(px(12.)).text_color(p.dim).child(a)))
                .when(matches!(it.kind, Kind::Sub(_)), |d| d.child(icon("chevron-right", 14., p.dim)))
                .on_click(cx.listener(move |v, _, _, cx| v.choose(i, cx)))
                .into_any_element(),
        });
        let wanted = m
            .shown()
            .iter()
            .map(|(_, i)| i.label.chars().count() as f32 * 7.8 + i.accel.as_ref().map_or(0., |a| a.chars().count() as f32 * 7.2 + 20.) + 84.)
            .fold(0., f32::max)
            .min(460.);
        let panel = div()
            .occlude()
            .flex()
            .flex_col()
            .w(px(m.width.max(280.).max(wanted)))
            .rounded(R_CARD)
            .bg(p.popover)
            .border_1()
            .border_color(p.outline)
            .shadow_lg()
            .p(px(4.))
            .when_some(title, |d, t| {
                d.child(
                    div()
                        .id("menu-back")
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(32.))
                        .px(px(8.))
                        .rounded(R_CONTROL)
                        .hover(|s| s.bg(p.hover))
                        .cursor_pointer()
                        .child(icon("chevron-left", 14., p.fg))
                        .child(div().flex_1().text_center().font_weight(FontWeight::BOLD).child(t))
                        .on_click(cx.listener(|v, _, _, cx| {
                            if let Some(m) = &mut v.menu {
                                m.path.pop();
                                m.cursor = None;
                            }
                            cx.notify();
                        })),
                )
                .child(div().h(px(1.)).my(px(4.)).flex_none().bg(p.line))
            })
            .when(!m.filter.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(12.))
                        .py(px(6.))
                        .child(icon("search", 14., p.dim))
                        .child(m.filter.clone()),
                )
            })
            .child(
                div()
                    .id("menu-items")
                    .flex()
                    .flex_col()
                    .max_h(px((crate::ui::last_size().1 - 90.).max(200.)))
                    .overflow_y_scroll()
                    .track_scroll(&m.scroll)
                    .children(rows),
            );
        let close = cx.listener(|v: &mut Self, _: &MouseDownEvent, _, cx| {
            v.menu = None;
            cx.stop_propagation();
            cx.notify();
        });
        Some(
            deferred(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_any_mouse_down(close)
                    .child(anchored().position(m.at).snap_to_window_with_margin(px(8.)).child(
                        div().on_any_mouse_down(|_, _, cx| cx.stop_propagation()).child(panel),
                    )),
            )
            .priority(20)
            .into_any_element(),
        )
    }
}

/// A flat header button that opens a menu below the pointer.
pub fn menu_button(
    id: &'static str,
    name: &str,
    hint: String,
    cx: &mut Context<MainView>,
    items: impl Fn(&mut MainView) -> Vec<Item> + 'static,
) -> Stateful<Div> {
    super::flat_button(id, name).tooltip(tip(hint)).on_click(cx.listener(
        move |v, e: &ClickEvent, _, cx| {
            let at = e.position() + point(px(-12.), px(14.));
            let items = items(v);
            v.open_menu(items, at, cx);
        },
    ))
}
