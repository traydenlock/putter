//! Draws a remote desktop and passes the pointer on to it.
use std::rc::Rc;

use gpui_kit::*;

use crate::embedded_rdp::EmbeddedRdpWidget;
use crate::screen::{Pointer, Screen};
use crate::session::VncSessionWidget;

/// A remote desktop of either kind.
#[derive(Clone)]
pub enum Remote {
    Rdp(Rc<EmbeddedRdpWidget>),
    Vnc(Rc<VncSessionWidget>),
}

macro_rules! both {
    ($s:expr, $w:ident => $e:expr) => {
        match $s {
            Remote::Rdp($w) => $e,
            Remote::Vnc($w) => $e,
        }
    };
}

impl Remote {
    pub fn screen(&self) -> &Screen {
        both!(self, w => &w.0.screen)
    }
    pub fn key(&self, k: &Keystroke, pressed: bool) {
        both!(self, w => w.key(&k.key, k.key_char.as_deref(), pressed));
    }
    pub fn release_keys(&self) {
        both!(self, w => w.release_keys());
    }
    pub fn accepts_input(&self) -> bool {
        both!(self, w => w.accepts_input())
    }
    fn moved(&self, x: f64, y: f64) {
        both!(self, w => w.pointer_moved(x, y));
    }
    fn button(&self, x: f64, y: f64, n: u32, pressed: bool) {
        both!(self, w => w.button(x, y, n, pressed));
    }
    fn wheel(&self, dx: f64, dy: f64) {
        both!(self, w => w.wheel(dx, dy));
    }
    fn resized(&self) {
        both!(self, w => w.resized());
    }
    pub fn local_clipboard(&self, text: Option<String>) {
        both!(self, w => w.local_clipboard(text));
    }
    pub fn view_only(&self) -> bool {
        both!(self, w => w.0.view_only.get())
    }
    pub fn set_view_only(&self, on: bool) {
        both!(self, w => w.set_view_only(on));
    }
    pub fn type_text(&self, text: &str) {
        both!(self, w => w.type_text(text));
    }
    pub fn send_ctrl_alt_del(&self) {
        both!(self, w => w.send_ctrl_alt_del());
    }
    pub fn copy_remote_clipboard(&self) {
        both!(self, w => w.copy_remote_clipboard());
    }
    pub fn paste_local_clipboard(&self) {
        both!(self, w => w.paste_local_clipboard());
    }
}

const fn number(b: MouseButton) -> Option<u32> {
    match b {
        MouseButton::Left => Some(1),
        MouseButton::Middle => Some(2),
        MouseButton::Right => Some(3),
        MouseButton::Navigate(NavigationDirection::Back) => Some(8),
        MouseButton::Navigate(NavigationDirection::Forward) => Some(9),
    }
}

pub fn view(r: &Remote, on_press: Rc<dyn Fn(&mut Window, &mut App)>) -> impl IntoElement {
    let (r1, r2) = (r.clone(), r.clone());
    canvas(
        move |b, window, _| {
            let s = r1.screen();
            let (w, h) = (f64::from(f32::from(b.size.width)), f64::from(f32::from(b.size.height)));
            if s.set_area(w, h, window.scale_factor().into()) {
                r1.resized();
            }
            window.insert_hitbox(b, HitboxBehavior::Normal)
        },
        move |b, hitbox, window, cx| {
            window.paint_quad(fill(b, gpui_kit::black()));
            let s = r2.screen();
            let image = s.current_image();
            for old in s.stale.borrow_mut().drain(..) {
                let _ = window.drop_image(old);
            }
            if let Some(image) = image {
                let p = s.placement();
                let (fw, fh) = s.frame_size();
                let r = Bounds::new(
                    b.origin + point(px(p.origin_x as f32), px(p.origin_y as f32)),
                    size(px((fw * p.scale) as f32), px((fh * p.scale) as f32)),
                );
                window.with_content_mask(Some(ContentMask { bounds: b, ..Default::default() }), |window| {
                    let _ = window.paint_image(r, r, Corners::default(), image, 0, false);
                    if hitbox.is_hovered(window)
                        && let Pointer::Image { image, w, h, hot } = &*s.pointer.borrow()
                    {
                        let k = p.scale / f64::from(window.scale_factor()).max(1.0);
                        let k = if s.scale.get() > 0. { p.scale / s.scale.get() } else { k };
                        let m = window.mouse_position();
                        let o = m - point(px((f64::from(hot.0) * k) as f32), px((f64::from(hot.1) * k) as f32));
                        let c = Bounds::new(
                            o,
                            size(px((f64::from(*w) * k) as f32), px((f64::from(*h) * k) as f32)),
                        );
                        let _ = window.paint_image(c, c, Corners::default(), image.clone(), 0, false);
                    }
                });
            }
            let hide = r2.accepts_input() && !matches!(&*s.pointer.borrow(), Pointer::Arrow);
            window.set_cursor_style(CursorStyle::Arrow, &hitbox);
            let _ = hide;
            let _ = cx;
            let local = move |p: Point<Pixels>| {
                let q = p - b.origin;
                (f64::from(f32::from(q.x)), f64::from(f32::from(q.y)))
            };
            let (r, h) = (r2.clone(), hitbox.clone());
            window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                if phase.bubble() && h.is_hovered(window) {
                    on_press(window, cx);
                    let (x, y) = local(e.position);
                    if let Some(n) = number(e.button) {
                        r.button(x, y, n, true);
                    }
                    cx.stop_propagation();
                }
            });
            let r = r2.clone();
            window.on_mouse_event(move |e: &MouseUpEvent, phase, _, _| {
                if phase.bubble()
                    && let Some(n) = number(e.button)
                    && r.screen().buttons.get() != 0
                {
                    let (x, y) = local(e.position);
                    r.button(x, y, n, false);
                }
            });
            let (r, h) = (r2.clone(), hitbox.clone());
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, _| {
                if phase.bubble() && (h.is_hovered(window) || r.screen().buttons.get() != 0) {
                    let (x, y) = local(e.position);
                    r.moved(x, y);
                    if matches!(&*r.screen().pointer.borrow(), Pointer::Image { .. }) {
                        super::refresh();
                    }
                }
            });
            let (r, h) = (r2.clone(), hitbox);
            window.on_mouse_event(move |e: &ScrollWheelEvent, phase, window, cx| {
                if phase.bubble() && h.should_handle_scroll(window) {
                    let (dx, dy) = match e.delta {
                        ScrollDelta::Lines(l) => (l.x, l.y),
                        ScrollDelta::Pixels(p) => (f32::from(p.x) / 40., f32::from(p.y) / 40.),
                    };
                    r.wheel(dx.into(), dy.into());
                    cx.stop_propagation();
                }
            });
        },
    )
    .size_full()
}
