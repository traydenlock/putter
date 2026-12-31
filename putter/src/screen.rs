//! The picture of a remote desktop, shared by the RDP and VNC sessions.
use std::cell::{Cell, RefCell};
use std::sync::Arc;

use gpui_kit::RenderImage;
use rustconn_core::display_geometry::{FramePlacement, FrameScaling, place_frame};

/// Pixels as BGRA, four bytes each.
#[derive(Default)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    data: Vec<u8>,
    painted: bool,
}

impl Frame {
    pub fn has_data(&self) -> bool {
        self.painted && self.width > 0 && self.height > 0
    }
    pub fn resize(&mut self, w: u32, h: u32) {
        (self.width, self.height) = (w, h);
        self.data = [0, 0, 0, 255].repeat((w * h) as usize);
        self.painted = false;
    }
    pub fn resize_keeping_content(&mut self, w: u32, h: u32) {
        if (w, h) == (self.width, self.height) {
            return;
        }
        let old = std::mem::take(self);
        self.resize(w, h);
        self.blit(0, 0, old.width.min(w), old.height.min(h), &old.data, old.width as usize * 4);
        self.painted = old.painted;
    }
    fn blit(&mut self, x: u32, y: u32, w: u32, h: u32, src: &[u8], src_stride: usize) {
        if x >= self.width || y >= self.height {
            return;
        }
        let (w, h) = (w.min(self.width - x) as usize * 4, h.min(self.height - y) as usize);
        let stride = self.width as usize * 4;
        for row in 0..h {
            let from = row * src_stride;
            let to = (y as usize + row) * stride + x as usize * 4;
            let Some(line) = src.get(from..from + w) else { return };
            self.data[to..to + w].copy_from_slice(line);
        }
    }
    /// Copies a rectangle of tightly packed pixels in.
    pub fn update_region(&mut self, x: u32, y: u32, w: u32, h: u32, src: &[u8]) {
        self.blit(x, y, w, h, src, w as usize * 4);
        self.painted = true;
    }
    pub fn copy_rect(&mut self, from: (u32, u32), to: (u32, u32), w: u32, h: u32) {
        let w = w.min(self.width.saturating_sub(from.0));
        let h = h.min(self.height.saturating_sub(from.1));
        let stride = self.width as usize * 4;
        let mut tmp = Vec::with_capacity((w * h) as usize * 4);
        for row in 0..h {
            let at = (from.1 + row) as usize * stride + from.0 as usize * 4;
            tmp.extend_from_slice(&self.data[at..at + w as usize * 4]);
        }
        self.blit(to.0, to.1, w, h, &tmp, w as usize * 4);
    }
    fn image(&self) -> Option<Arc<RenderImage>> {
        // The alpha byte of a desktop is not reliable; the picture is opaque.
        let mut data = self.data.clone();
        for p in data.chunks_exact_mut(4) {
            p[3] = 255;
        }
        bgra_image(self.width, self.height, data)
    }
}

pub fn bgra_image(w: u32, h: u32, data: Vec<u8>) -> Option<Arc<RenderImage>> {
    let buf = image::RgbaImage::from_raw(w, h, data)?;
    Some(Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(buf)])))
}

/// What the pointer looks like over the picture.
#[derive(Clone, Default)]
pub enum Pointer {
    #[default]
    Arrow,
    Hidden,
    /// Image with its hot spot, in remote pixels.
    Image { image: Arc<RenderImage>, w: u32, h: u32, hot: (u32, u32) },
}

/// A remote picture with everything needed to draw and aim at it.
#[derive(Default)]
pub struct Screen {
    pub frame: RefCell<Frame>,
    dirty: Cell<bool>,
    image: RefCell<Option<Arc<RenderImage>>>,
    /// Images that the window can forget.
    pub stale: RefCell<Vec<Arc<RenderImage>>>,
    /// Size of the drawing area in logical pixels, set while painting.
    area: Cell<(f64, f64)>,
    pub window_scale: Cell<f64>,
    /// Remote pixels per logical pixel at 1:1.
    pub scale: Cell<f64>,
    pub actual_size: Cell<bool>,
    pub pan: Cell<(f64, f64)>,
    pub pointer: RefCell<Pointer>,
    pub pointer_at: Cell<(f64, f64)>,
    pub buttons: Cell<u8>,
}

impl Screen {
    pub fn changed(&self) {
        self.dirty.set(true);
        crate::ui::refresh_terminals();
    }
    pub fn current_image(&self) -> Option<Arc<RenderImage>> {
        if self.dirty.replace(false) {
            let f = self.frame.borrow();
            let new = f.has_data().then(|| f.image()).flatten();
            if let Some(old) = self.image.replace(new) {
                self.stale.borrow_mut().push(old);
            }
        }
        self.image.borrow().clone()
    }
    /// Records the drawing area. True when it changed.
    pub fn set_area(&self, w: f64, h: f64, window_scale: f64) -> bool {
        self.window_scale.set(window_scale);
        self.area.replace((w, h)) != (w, h)
    }
    pub fn area(&self) -> (f64, f64) {
        self.area.get()
    }
    /// Width of the area in whole logical pixels, with the widget-like name.
    pub fn width(&self) -> i32 {
        self.area.get().0 as i32
    }
    pub fn height(&self) -> i32 {
        self.area.get().1 as i32
    }
    pub fn fractional_scale(&self) -> f64 {
        Some(self.window_scale.get()).filter(|s| *s > 0.0).unwrap_or(1.0)
    }
    fn px(&self) -> f64 {
        Some(self.scale.get()).filter(|s| *s > 0.0).unwrap_or(1.0)
    }
    pub fn frame_size(&self) -> (f64, f64) {
        let f = self.frame.borrow();
        (f64::from(f.width) / self.px(), f64::from(f.height) / self.px())
    }
    pub fn placement(&self) -> FramePlacement {
        let (area, frame) = (self.area.get(), self.frame_size());
        let near = (area.0 - frame.0).abs() <= 4.0 && (area.1 - frame.1).abs() <= 4.0;
        let mode = if self.actual_size.get() || near { FrameScaling::ActualSize } else { FrameScaling::Fit };
        place_frame(area, frame, mode, self.pan.get())
    }
    /// Remote pixel under a point of the drawing area.
    pub fn to_remote(&self, x: f64, y: f64) -> (u16, u16) {
        let frame = self.frame_size();
        let (fx, fy) = self.placement().frame_point(x, y, frame);
        let f = self.frame.borrow();
        let clamp = |v: f64, max: u32| (v * self.px()).clamp(0.0, f64::from(max.saturating_sub(1))) as u16;
        (clamp(fx, f.width), clamp(fy, f.height))
    }
    pub fn set_pointer_image(&self, w: u16, h: u16, hot: (u16, u16), data: Vec<u8>) {
        let need = usize::from(w) * usize::from(h) * 4;
        let p = if need == 0 {
            Pointer::Hidden
        } else if data.len() < need {
            return;
        } else {
            let mut data = data;
            data.truncate(need);
            match bgra_image(w.into(), h.into(), data) {
                Some(image) => Pointer::Image {
                    image,
                    w: w.into(),
                    h: h.into(),
                    hot: (hot.0.into(), hot.1.into()),
                },
                None => Pointer::Arrow,
            }
        };
        self.set_pointer(p);
    }
    pub fn set_pointer(&self, p: Pointer) {
        if let Pointer::Image { image, .. } = self.pointer.replace(p) {
            self.stale.borrow_mut().push(image);
        }
        crate::ui::refresh_terminals();
    }
}

/// X11 keysym of a GPUI key name, for protocols that send keysyms.
pub fn keysym(key: &str, typed: Option<&str>) -> Option<u32> {
    let one = |s: &str| {
        let mut c = s.chars();
        c.next().filter(|_| c.next().is_none())
    };
    if let Some(c) = typed.and_then(one).or_else(|| one(key)) {
        let cp = c as u32;
        if cp >= 0x20 {
            return Some(if cp < 0x100 { cp } else { 0x0100_0000 | cp });
        }
    }
    if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n)
    {
        return Some(0xffbd + n);
    }
    Some(match key {
        "space" => 0x20,
        "backspace" => 0xff08,
        "tab" => 0xff09,
        "enter" => 0xff0d,
        "escape" => 0xff1b,
        "home" => 0xff50,
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "pageup" => 0xff55,
        "pagedown" => 0xff56,
        "end" => 0xff57,
        "insert" => 0xff63,
        "delete" => 0xffff,
        "menu" => 0xff67,
        "pause" => 0xff13,
        "scrolllock" => 0xff14,
        "printscreen" | "print" => 0xff61,
        "shift" => 0xffe1,
        "control" => 0xffe3,
        "capslock" => 0xffe5,
        "alt" => 0xffe9,
        "platform" => 0xffeb,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn regions_are_clipped_and_copied() {
        let mut f = Frame::default();
        f.resize(4, 4);
        assert!(!f.has_data());
        f.update_region(3, 3, 2, 2, &[9; 16]);
        assert!(f.has_data());
        assert_eq!(f.data[(3 * 4 + 3) * 4], 9);
        f.copy_rect((3, 3), (0, 0), 1, 1);
        assert_eq!(f.data[0], 9);
        f.resize_keeping_content(2, 2);
        assert_eq!((f.data[0], f.data.len()), (9, 16));
    }
    #[test]
    fn points_map_back_through_the_fit() {
        let s = Screen::default();
        s.frame.borrow_mut().resize(200, 100);
        s.set_area(100.0, 100.0, 1.0);
        assert_eq!(s.to_remote(50.0, 50.0), (100, 50));
        assert_eq!(s.to_remote(100.0, 99.0), (199, 98));
        assert_eq!(s.to_remote(0.0, 0.0), (0, 0));
    }
    #[test]
    fn keysyms() {
        assert_eq!(keysym("a", Some("A")), Some(0x41));
        assert_eq!(keysym("enter", Some("\n")), Some(0xff0d));
        assert_eq!(keysym("f12", None), Some(0xffc9));
        assert_eq!(keysym("ф", None), Some(0x0100_0444));
    }
}
