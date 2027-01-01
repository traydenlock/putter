//! Draws a terminal and turns keys and the mouse into what the program inside
//! it expects.
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point as Pos, Side};
use alacritty_terminal::selection::SelectionType;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};
use gpui_kit::*;
use rustconn_core::models::{BackspaceSends, DeleteSends};
use rustconn_core::terminal_themes::TerminalTheme;

use crate::vte4::{Size, Terminal, indexed_rgb, to_rgb};

#[derive(Default)]
struct Pointer {
    /// The terminal in which a button went down.
    selecting: RefCell<Option<Terminal>>,
    /// A button that the program in the terminal was told about.
    reported: Cell<Option<u8>>,
    last_cell: Cell<Option<(i32, usize)>>,
    link: RefCell<Option<String>>,
    /// Link under the pointer: row, first and last column, address.
    hover: RefCell<Option<(i32, usize, usize, String)>>,
    rest: Cell<f32>,
}
thread_local! {
    static POINTER: Pointer = Pointer::default();
    static URL: regex::Regex = regex::Regex::new(r"(?i:https?)://[^\s]+").expect("a valid pattern");
}

/// The family that fontconfig gives for a generic name such as "Monospace".
pub fn family(name: &str) -> SharedString {
    thread_local! {
        static FOUND: RefCell<std::collections::HashMap<String, SharedString>> = RefCell::default();
    }
    if let Some(f) = FOUND.with(|f| f.borrow().get(name).cloned()) {
        return f;
    }
    if let Some(own) = system_font(name) {
        return own.into();
    }
    let out = std::process::Command::new("fc-match").args(["-f", "%{family[0]}", name]).output();
    let found: SharedString = out
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| name.to_string())
        .into();
    FOUND.with(|f| f.borrow_mut().insert(name.to_string(), found.clone()));
    found
}

/// The fonts that stand for the generic names where there is no fontconfig.
fn system_font(name: &str) -> Option<&'static str> {
    let mono = name.eq_ignore_ascii_case("monospace");
    if cfg!(target_os = "macos") {
        Some(if mono { "Menlo" } else { return None })
    } else if cfg!(windows) {
        Some(if mono { "Cascadia Mono" } else { return None })
    } else {
        None
    }
}

#[derive(Clone)]
struct Metrics {
    font: Font,
    size: Pixels,
    cell: (f32, f32),
}

fn metrics(t: &Terminal, window: &Window) -> Metrics {
    let s = t.0.settings.borrow();
    let font = font(family(&s.font_family));
    // Points to pixels, as the original draws them.
    let size = px((s.font_size as f32 * 4. / 3. * t.0.font_scale.get()).clamp(5., 200.));
    let ts = window.text_system();
    let id = ts.resolve_font(&font);
    let width = ts.advance(id, size, 'm').map_or(f32::from(size) * 0.6, |a| f32::from(a.width));
    let height = f32::from(ts.ascent(id, size)) + f32::from(ts.descent(id, size)).abs();
    let scale = window.scale_factor();
    let snap = |v: f32| (v * scale).ceil() / scale;
    Metrics { font, size, cell: (width.max(2.), snap(height.max(4.))) }
}

fn hsla(c: Rgb) -> Hsla {
    Rgba { r: f32::from(c.r) / 255., g: f32::from(c.g) / 255., b: f32::from(c.b) / 255., a: 1. }.into()
}

fn resolve(c: Color, theme: &TerminalTheme, set: &alacritty_terminal::term::color::Colors) -> Rgb {
    let named = |i: usize| set[i].unwrap_or_else(|| to_rgb(&theme.palette[i.min(15)]));
    match c {
        Color::Spec(rgb) => rgb,
        Color::Indexed(i) if i < 16 => named(i.into()),
        Color::Indexed(i) => set[i as usize].unwrap_or_else(|| indexed_rgb(i)),
        Color::Named(n) => match n {
            NamedColor::Background => set[n].unwrap_or_else(|| to_rgb(&theme.background)),
            NamedColor::Cursor => set[n].unwrap_or_else(|| to_rgb(&theme.cursor)),
            NamedColor::Foreground | NamedColor::BrightForeground => {
                set[NamedColor::Foreground].unwrap_or_else(|| to_rgb(&theme.foreground))
            }
            NamedColor::DimForeground => dim(to_rgb(&theme.foreground)),
            n if (n as usize) < 16 => named(n as usize),
            n => dim(named((n as usize).saturating_sub(NamedColor::DimBlack as usize))),
        },
    }
}
fn dim(c: Rgb) -> Rgb {
    let d = |v: u8| (f32::from(v) * 0.66) as u8;
    Rgb { r: d(c.r), g: d(c.g), b: d(c.b) }
}

struct Piece {
    col: usize,
    text: String,
    cells: usize,
    fg: Rgb,
    flags: Flags,
}

/// Trailing punctuation is not part of an address in running text.
fn trim_link(s: &str) -> &str {
    let mut s = s.trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '"', '>', '»', '”']);
    for (open, close) in [('(', ')'), ('[', ']'), ('{', '}')] {
        while s.ends_with(close) && s.matches(close).count() > s.matches(open).count() {
            s = &s[..s.len() - 1];
        }
    }
    s
}

/// The link in the cell, as (line, first column, last column, address).
fn link_at(t: &Terminal, line: i32, col: usize) -> Option<(i32, usize, usize, String)> {
    if !t.0.settings.borrow().allow_hyperlinks {
        return None;
    }
    let g = t.0.grid.borrow();
    let row = &g.grid()[Line(line)];
    let cols = g.columns();
    if col >= cols {
        return None;
    }
    if let Some(h) = row[Column(col)].hyperlink() {
        let same = |c: usize| row[Column(c)].hyperlink().as_ref() == Some(&h);
        let a = (0..=col).rev().take_while(|c| same(*c)).last().unwrap_or(col);
        let b = (col..cols).take_while(|c| same(*c)).last().unwrap_or(col);
        return Some((line, a, b, h.uri().to_string()));
    }
    let chars: Vec<char> = (0..cols).map(|c| row[Column(c)].c).collect();
    let text: String = chars.iter().collect();
    URL.with(|u| {
        u.find_iter(&text).find_map(|m| {
            let link = trim_link(m.as_str());
            let a = text[..m.start()].chars().count();
            let b = a + link.chars().count();
            (a..b).contains(&col).then(|| (line, a, b - 1, link.to_string()))
        })
    })
}

/// The selection with its colors, for pasting into documents.
pub fn selection_html(t: &Terminal) -> Option<String> {
    let theme = t.0.theme.borrow().clone();
    let g = t.0.grid.borrow();
    let content = g.renderable_content();
    let range = content.selection?;
    let css = |c: Rgb| format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b);
    let bg_default = resolve(Color::Named(NamedColor::Background), &theme, content.colors);
    let fg_default = resolve(Color::Named(NamedColor::Foreground), &theme, content.colors);
    let mut out = format!(
        "<pre style=\"font-family:monospace;color:{};background-color:{}\">",
        css(fg_default),
        css(bg_default)
    );
    for line in range.start.line.0..=range.end.line.0 {
        let row = &g.grid()[Line(line)];
        let mut last = String::new();
        let mut open = false;
        let mut text = String::new();
        for c in 0..g.columns() {
            let pos = Pos::new(Line(line), Column(c));
            let cell = &row[Column(c)];
            if !range.contains(pos) || cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let (mut fg, mut bg) =
                (resolve(cell.fg, &theme, content.colors), resolve(cell.bg, &theme, content.colors));
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            let mut style = String::new();
            if fg != fg_default {
                style.push_str(&format!("color:{};", css(fg)));
            }
            if bg != bg_default {
                style.push_str(&format!("background-color:{};", css(bg)));
            }
            for (f, v) in [
                (Flags::BOLD, "font-weight:bold;"),
                (Flags::ITALIC, "font-style:italic;"),
                (Flags::ALL_UNDERLINES, "text-decoration:underline;"),
            ] {
                if cell.flags.intersects(f) {
                    style.push_str(v);
                }
            }
            if style != last {
                if open {
                    text.push_str("</span>");
                }
                open = !style.is_empty();
                if open {
                    text.push_str(&format!("<span style=\"{style}\">"));
                }
                last = style;
            }
            match cell.c {
                '&' => text.push_str("&amp;"),
                '<' => text.push_str("&lt;"),
                '>' => text.push_str("&gt;"),
                '\0' => text.push(' '),
                ch => text.push(ch),
            }
        }
        if open {
            text.push_str("</span>");
        }
        out.push_str(text.trim_end());
        if line < range.end.line.0 {
            out.push('\n');
        }
    }
    out.push_str("</pre>");
    Some(out)
}

fn paint_grid(t: &Terminal, m: &Metrics, b: Bounds<Pixels>, focused: bool, window: &mut Window, cx: &mut App) {
    let theme = t.0.theme.borrow().clone();
    let g = t.0.grid.borrow();
    let content = g.renderable_content();
    let (cw, ch) = m.cell;
    let bg_default = resolve(Color::Named(NamedColor::Background), &theme, content.colors);
    window.paint_quad(fill(b, hsla(bg_default)));
    let offset = content.display_offset as i32;
    let selection = content.selection;
    let cursor = content.cursor;
    let hit = t.0.search_hit.borrow().clone();
    let rules = t.0.highlight.borrow();
    let found = t.0.search_all.borrow();
    let settings = t.0.settings.borrow();
    let origin = b.origin;
    let at = |col: usize, row: usize| {
        origin + point(px(col as f32 * cw), px(row as f32 * ch))
    };
    let accent = super::style::pal().accent;
    let hover = POINTER.with(|p| p.hover.borrow().clone());
    let blink_on = {
        let idle = t.0.last_input.get().elapsed().as_millis();
        settings.cursor_blink == "Off" || !focused || idle > 20_000 || (idle / 530).is_multiple_of(2)
    };
    let show_cursor = offset == 0 && cursor.shape != CursorShape::Hidden && blink_on;
    let block = show_cursor && focused && cursor.shape == CursorShape::Block;
    let cols = g.columns();

    for row in 0..g.screen_lines() {
        let line = Line(row as i32 - offset);
        let cells = &g.grid()[line];
        // Colors that the highlight rules give to parts of this line.
        let mut marks: Vec<(usize, usize, Option<Rgb>, Option<Rgb>)> = vec![];
        let sets: Vec<_> = rules.iter().chain(found.iter()).filter(|r| !r.is_empty()).collect();
        if !sets.is_empty() {
            let mut text = String::new();
            let mut starts = vec![];
            for c in 0..cols {
                if !cells[Column(c)].flags.contains(Flags::WIDE_CHAR_SPACER) {
                    starts.push((text.len(), c));
                    text.push(cells[Column(c)].c);
                }
            }
            let text = text.trim_end();
            if !text.is_empty() {
                let col = |byte: usize| {
                    starts.iter().take_while(|s| s.0 < byte).count()
                };
                let to = |c: Option<(f64, f64, f64)>| {
                    c.map(|c| Rgb { r: (c.0 * 255.) as u8, g: (c.1 * 255.) as u8, b: (c.2 * 255.) as u8 })
                };
                marks = sets
                    .iter()
                    .flat_map(|r| r.find_matches(text))
                    .map(|m| {
                        let a = starts.get(col(m.start)).map_or(cols, |s| s.1);
                        let b = starts.get(col(m.end)).map_or(cols, |s| s.1);
                        (a, b, to(m.foreground_rgb), to(m.background_rgb))
                    })
                    .collect();
            }
        }
        let mut pieces: Vec<Piece> = vec![];
        let mut backs: Vec<(usize, usize, Hsla)> = vec![];
        for c in 0..cols {
            let cell = &cells[Column(c)];
            let spacer = cell.flags.contains(Flags::WIDE_CHAR_SPACER);
            let pos = Pos::new(line, Column(c));
            let mut fg = resolve(cell.fg, &theme, content.colors);
            let mut bg = resolve(cell.bg, &theme, content.colors);
            if cell.flags.contains(Flags::DIM) {
                fg = dim(fg);
            }
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            for (a, b, f, k) in &marks {
                if (*a..*b).contains(&c) {
                    fg = f.unwrap_or(fg);
                    bg = k.unwrap_or(bg);
                }
            }
            let mut back = (bg != bg_default).then(|| hsla(bg));
            if hit.as_ref().is_some_and(|h| *h.start() <= pos && pos <= *h.end()) {
                back = Some(hsla(Rgb { r: 0xf5, g: 0xc2, b: 0x11 }));
                fg = Rgb { r: 0, g: 0, b: 0 };
            } else if selection.is_some_and(|s| s.contains(pos)) {
                back = Some(super::style::fade(accent, 0.6));
                fg = to_rgb(&theme.foreground);
            }
            let under_cursor = block && cursor.point == pos;
            if under_cursor {
                back = Some(hsla(resolve(Color::Named(NamedColor::Cursor), &theme, content.colors)));
                fg = bg_default;
            }
            if let Some(color) = back {
                match backs.last_mut() {
                    Some(l) if l.1 == c && l.2 == color => l.1 = c + 1,
                    _ => backs.push((c, c + 1, color)),
                }
            }
            if spacer || cell.flags.contains(Flags::HIDDEN) {
                continue;
            }
            let mut flags = cell.flags
                & (Flags::BOLD | Flags::ITALIC | Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
            if hover.as_ref().is_some_and(|h| h.0 == line.0 && (h.1..=h.2).contains(&c)) {
                flags |= Flags::UNDERLINE;
            }
            let wide = cell.flags.contains(Flags::WIDE_CHAR);
            let blank = cell.c == ' ' && !flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
            if blank || cell.c == '\0' || cell.c == '\t' {
                continue;
            }
            // Characters that a font may lack get a piece of their own, so a
            // fallback font can not move the ones after it.
            let plain = cell.c.is_ascii() && cell.zerowidth().is_none();
            match pieces.last_mut() {
                Some(p)
                    if plain
                        && p.col + p.cells == c
                        && p.fg == fg
                        && p.flags == flags
                        && p.text.is_ascii() =>
                {
                    p.text.push(cell.c);
                    p.cells += 1;
                }
                _ => {
                    let mut text = String::from(cell.c);
                    text.extend(cell.zerowidth().into_iter().flatten());
                    pieces.push(Piece { col: c, text, cells: if wide { 2 } else { 1 }, fg, flags });
                }
            }
        }
        for (a, b, color) in backs {
            let r = Bounds::new(at(a, row), size(px((b - a) as f32 * cw), px(ch)));
            window.paint_quad(fill(r, color));
        }
        for p in pieces {
            if paint_box_char(&p, at(p.col, row), m.cell, window) {
                continue;
            }
            let color = hsla(p.fg);
            let mut font = m.font.clone();
            if p.flags.contains(Flags::BOLD) {
                font.weight = FontWeight::BOLD;
            }
            if p.flags.contains(Flags::ITALIC) {
                font.style = FontStyle::Italic;
            }
            let run = TextRun {
                len: p.text.len(),
                font,
                color,
                background_color: None,
                underline: p.flags.intersects(Flags::ALL_UNDERLINES).then(|| UnderlineStyle {
                    thickness: px(1.),
                    color: Some(color),
                    wavy: p.flags.contains(Flags::UNDERCURL),
                }),
                strikethrough: p
                    .flags
                    .contains(Flags::STRIKEOUT)
                    .then(|| StrikethroughStyle { thickness: px(1.), color: Some(color) }),
            };
            let force = p.text.is_ascii().then_some(px(cw));
            let shaped = window.text_system().shape_line(p.text.into(), m.size, &[run], force);
            let _ = shaped.paint(at(p.col, row), px(ch), TextAlign::Left, None, window, cx);
        }
    }

    if show_cursor && !block {
        let p = cursor.point;
        let row = p.line.0 + offset;
        if row >= 0 {
            let o = at(p.column.0, row as usize);
            let color = hsla(resolve(Color::Named(NamedColor::Cursor), &theme, content.colors));
            let r = match cursor.shape {
                CursorShape::Beam if focused => Bounds::new(o, size(px(2.), px(ch))),
                CursorShape::Underline if focused => {
                    Bounds::new(o + point(px(0.), px(ch - 2.)), size(px(cw), px(2.)))
                }
                _ => {
                    let r = Bounds::new(o, size(px(cw), px(ch)));
                    window.paint_quad(outline(r, color, BorderStyle::Solid));
                    return;
                }
            };
            window.paint_quad(fill(r, color));
        }
    }
}

/// Box lines and blocks are drawn, so that they join without gaps.
fn paint_box_char(p: &Piece, o: Point<Pixels>, (cw, ch): (f32, f32), window: &mut Window) -> bool {
    let mut it = p.text.chars();
    let (Some(c), None) = (it.next(), it.next()) else { return false };
    let color = hsla(p.fg);
    let mut rect = |x: f32, y: f32, w: f32, h: f32, a: f32| {
        let r = Bounds::new(o + point(px(x), px(y)), size(px(w), px(h)));
        window.paint_quad(fill(r, super::style::fade(color, a)));
    };
    let code = c as u32;
    match code {
        0x2588 => rect(0., 0., cw, ch, 1.),
        0x2580 => rect(0., 0., cw, ch / 2., 1.),
        0x2581..=0x2587 => {
            let h = ch * (code - 0x2580) as f32 / 8.;
            rect(0., ch - h, cw, h, 1.);
        }
        0x2589..=0x258f => rect(0., 0., cw * (0x2590 - code) as f32 / 8., ch, 1.),
        0x2590 => rect(cw / 2., 0., cw / 2., ch, 1.),
        0x2591..=0x2593 => rect(0., 0., cw, ch, (code - 0x2590) as f32 * 0.25),
        0x2500..=0x254b | 0x2574..=0x257b => {
            // Left, right, up, down: 0 none, 1 light, 2 heavy.
            let arms = match c {
                '─' => (1, 1, 0, 0),
                '━' => (2, 2, 0, 0),
                '│' => (0, 0, 1, 1),
                '┃' => (0, 0, 2, 2),
                '┌' => (0, 1, 0, 1),
                '┏' => (0, 2, 0, 2),
                '┐' => (1, 0, 0, 1),
                '┓' => (2, 0, 0, 2),
                '└' => (0, 1, 1, 0),
                '┗' => (0, 2, 2, 0),
                '┘' => (1, 0, 1, 0),
                '┛' => (2, 0, 2, 0),
                '├' => (0, 1, 1, 1),
                '┣' => (0, 2, 2, 2),
                '┤' => (1, 0, 1, 1),
                '┫' => (2, 0, 2, 2),
                '┬' => (1, 1, 0, 1),
                '┳' => (2, 2, 0, 2),
                '┴' => (1, 1, 1, 0),
                '┻' => (2, 2, 2, 0),
                '┼' => (1, 1, 1, 1),
                '╋' => (2, 2, 2, 2),
                '╴' => (1, 0, 0, 0),
                '╵' => (0, 0, 1, 0),
                '╶' => (0, 1, 0, 0),
                '╷' => (0, 0, 0, 1),
                '╸' => (2, 0, 0, 0),
                '╹' => (0, 0, 2, 0),
                '╺' => (0, 2, 0, 0),
                '╻' => (0, 0, 0, 2),
                _ => return false,
            };
            let th = |n: i32| if n == 2 { 2.5 } else { 1.2 };
            let (mx, my) = ((cw / 2.).floor(), (ch / 2.).floor());
            let (l, r, u, d) = arms;
            if l > 0 {
                rect(0., my, mx + 1., th(l), 1.);
            }
            if r > 0 {
                rect(mx, my, cw - mx, th(r), 1.);
            }
            if u > 0 {
                rect(mx, 0., th(u), my + 1., 1.);
            }
            if d > 0 {
                rect(mx, my, th(d), ch - my, 1.);
            }
        }
        _ => return false,
    }
    true
}

// ---- keys -------------------------------------------------------------------------

/// The bytes a key press sends to the program.
pub fn encode_key(
    k: &Keystroke,
    mode: TermMode,
    erase: (BackspaceSends, DeleteSends),
) -> Option<Vec<u8>> {
    let m = &k.modifiers;
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    let code = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.control);
    let plain = code == 1;
    let s = |t: &str| Some(t.as_bytes().to_vec());
    let letter = |c: char| {
        if !plain {
            Some(format!("\x1b[1;{code}{c}").into_bytes())
        } else if app_cursor {
            Some(format!("\x1bO{c}").into_bytes())
        } else {
            Some(format!("\x1b[{c}").into_bytes())
        }
    };
    let tilde = |n: u8| {
        Some(if plain { format!("\x1b[{n}~") } else { format!("\x1b[{n};{code}~") }.into_bytes())
    };
    match k.key.as_str() {
        "enter" if m.alt => return s("\x1b\r"),
        "enter" => return s("\r"),
        "tab" if m.shift => return s("\x1b[Z"),
        "tab" => return s("\t"),
        "escape" => return s(if m.alt { "\x1b\x1b" } else { "\x1b" }),
        "backspace" => {
            let mut b = match erase.0 {
                BackspaceSends::Backspace => vec![8],
                _ => vec![0x7f],
            };
            if m.control {
                b = if b == [8] { vec![0x7f] } else { vec![8] };
            }
            if m.alt {
                b.insert(0, 0x1b);
            }
            return Some(b);
        }
        "delete" => {
            return match erase.1 {
                DeleteSends::Backspace if plain => Some(vec![8]),
                DeleteSends::Delete if plain => Some(vec![0x7f]),
                _ => tilde(3),
            };
        }
        "up" => return letter('A'),
        "down" => return letter('B'),
        "right" => return letter('C'),
        "left" => return letter('D'),
        "home" => return letter('H'),
        "end" => return letter('F'),
        "insert" => return tilde(2),
        "pageup" => return tilde(5),
        "pagedown" => return tilde(6),
        "f1" | "f2" | "f3" | "f4" => {
            let c = char::from(b'P' + k.key.as_bytes()[1] - b'1');
            return Some(if plain { format!("\x1bO{c}") } else { format!("\x1b[1;{code}{c}") }.into_bytes());
        }
        "f5" => return tilde(15),
        "f6" => return tilde(17),
        "f7" => return tilde(18),
        "f8" => return tilde(19),
        "f9" => return tilde(20),
        "f10" => return tilde(21),
        "f11" => return tilde(23),
        "f12" => return tilde(24),
        _ => {}
    }
    if m.platform {
        return None;
    }
    if m.control {
        let c = if k.key == "space" { ' ' } else { k.key.chars().next().filter(|_| k.key.chars().count() == 1)? };
        let b = match c.to_ascii_lowercase() {
            c @ 'a'..='z' => c as u8 - b'a' + 1,
            ' ' | '@' | '2' => 0,
            '[' | '3' => 27,
            '\\' | '4' | '|' => 28,
            ']' | '5' => 29,
            '^' | '6' | '~' => 30,
            '_' | '/' | '7' | '-' => 31,
            '8' | '?' => 127,
            _ => return k.key_char.as_ref().map(|c| c.clone().into_bytes()),
        };
        return Some(if m.alt { vec![27, b] } else { vec![b] });
    }
    let text = k.key_char.clone().or_else(|| {
        (k.key.chars().count() == 1).then(|| if m.shift { k.key.to_uppercase() } else { k.key.clone() })
    });
    let text = if k.key == "space" { Some(" ".to_string()) } else { text }?;
    let mut out = text.into_bytes();
    if m.alt {
        out.insert(0, 27);
    }
    Some(out)
}

/// Sends a key press to the terminal. False when the key means nothing to it.
pub fn key(t: &Terminal, k: &Keystroke) -> bool {
    let m = &k.modifiers;
    if m.shift && !m.control && !m.alt && !t.mode().contains(TermMode::ALT_SCREEN) {
        let s = match k.key.as_str() {
            "pageup" => Some(Scroll::PageUp),
            "pagedown" => Some(Scroll::PageDown),
            "home" => Some(Scroll::Top),
            "end" => Some(Scroll::Bottom),
            _ => None,
        };
        if let Some(s) = s {
            t.scroll(s);
            super::refresh();
            return true;
        }
        if k.key == "insert" {
            crate::terminal::safe_paste::paste_into_terminal(t);
            return true;
        }
    }
    if m.control && k.key == "insert" {
        copy(t);
        return true;
    }
    let Some(bytes) = encode_key(k, t.mode(), t.0.erase.get()) else { return false };
    t.clear_selection();
    t.feed_child(&bytes);
    super::refresh();
    true
}

pub fn copy(t: &Terminal) {
    if let Some(s) = t.selection_text() {
        super::copy_text(s);
    }
}

// ---- the mouse ----------------------------------------------------------------------

fn cell_at(t: &Terminal, b: Bounds<Pixels>, p: Point<Pixels>) -> (i32, usize, Side) {
    let (cw, ch) = t.0.cell_px.get();
    let s = t.0.size.get();
    let x = (f32::from(p.x - b.origin.x) / cw).clamp(0., s.cols as f32 - 0.01);
    let y = (f32::from(p.y - b.origin.y) / ch).floor().clamp(0., s.rows as f32 - 1.) as i32;
    let side = if x.fract() < 0.5 { Side::Left } else { Side::Right };
    (y, x as usize, side)
}
fn buffer_line(t: &Terminal, row: i32) -> i32 {
    row - t.0.grid.borrow().grid().display_offset() as i32
}

/// Tells the program about the mouse in the form it asked for.
fn report(t: &Terminal, button: u8, m: &Modifiers, cell: (i32, usize), pressed: bool) {
    let mode = t.mode();
    let b = button + 4 * u8::from(m.shift) + 8 * u8::from(m.alt) + 16 * u8::from(m.control);
    let (x, y) = (cell.1 + 1, cell.0 + 1);
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if pressed { 'M' } else { 'm' };
        t.feed_child(format!("\x1b[<{b};{x};{y}{end}").as_bytes());
    } else if x < 95 && y < 95 {
        // Coordinates above that do not survive as UTF-8 text.
        let b = if pressed { b } else { (b & !3) | 3 };
        let c = |v: usize| char::from(32 + v as u8);
        t.feed_child(format!("\x1b[M{}{}{}", c(b.into()), c(x), c(y as usize)).as_bytes());
    }
}
fn wants_mouse(t: &Terminal, m: &Modifiers) -> bool {
    t.mode().intersects(TermMode::MOUSE_MODE) && !m.shift
}
const fn number(b: MouseButton) -> Option<u8> {
    match b {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        _ => None,
    }
}

fn mouse_down(t: &Terminal, b: Bounds<Pixels>, e: &MouseDownEvent, cx: &mut App) {
    let (row, col, side) = cell_at(t, b, e.position);
    let settings = t.0.settings.borrow().clone();
    let captured = wants_mouse(t, &e.modifiers);
    if e.button == MouseButton::Left && !e.modifiers.shift {
        let bare = crate::terminal::mouse_capture::enabled();
        if (bare || e.modifiers.control)
            && let Some(l) = link_at(t, buffer_line(t, row), col)
        {
            POINTER.with(|p| *p.link.borrow_mut() = Some(l.3));
            return;
        }
    }
    if captured && !(e.button == MouseButton::Right && settings.right_click_menu_when_captured) {
        if let Some(n) = number(e.button) {
            POINTER.with(|p| {
                p.reported.set(Some(n));
                *p.selecting.borrow_mut() = Some(t.clone());
                p.last_cell.set(Some((row, col)));
            });
            report(t, n, &e.modifiers, (row, col), true);
        }
        return;
    }
    match e.button {
        MouseButton::Left => {
            let pos = Pos::new(Line(buffer_line(t, row)), Column(col));
            if e.modifiers.shift && t.has_selection() {
                t.update_selection(pos, side);
            } else {
                let ty = match (e.click_count, e.modifiers.control && e.modifiers.alt) {
                    (_, true) => SelectionType::Block,
                    (2, _) => SelectionType::Semantic,
                    (3.., _) => SelectionType::Lines,
                    _ => SelectionType::Simple,
                };
                t.start_selection(pos, side, ty);
            }
            POINTER.with(|p| *p.selecting.borrow_mut() = Some(t.clone()));
        }
        MouseButton::Middle => {
            #[cfg(target_os = "linux")]
            let copied = cx.read_from_primary();
            // No primary selection there: the middle button pastes what was copied.
            #[cfg(not(target_os = "linux"))]
            let copied = cx.read_from_clipboard();
            if let Some(text) = copied.and_then(|c| c.text()) {
                crate::terminal::safe_paste::paste(t, text);
            }
        }
        MouseButton::Right if settings.right_click_pastes && !e.modifiers.control => {
            crate::terminal::safe_paste::paste_into_terminal(t);
        }
        MouseButton::Right => {
            let (t, at) = (t.clone(), e.position);
            super::post(move |v, _, cx| v.terminal_menu(&t, at, cx));
        }
        _ => {}
    }
    super::refresh();
}

fn mouse_move(t: &Terminal, b: Bounds<Pixels>, e: &MouseMoveEvent, inside: bool) {
    let (row, col, side) = cell_at(t, b, e.position);
    let mine = POINTER.with(|p| p.selecting.borrow().as_ref() == Some(t));
    let held = POINTER.with(|p| p.reported.get());
    if mine && let Some(n) = held {
        let moved = POINTER.with(|p| p.last_cell.replace(Some((row, col)))) != Some((row, col));
        if moved && t.mode().intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
            report(t, 32 + n, &e.modifiers, (row, col), true);
        }
        return;
    }
    if mine && e.pressed_button == Some(MouseButton::Left) {
        let y = f32::from(e.position.y - b.origin.y);
        if y < 0. {
            t.scroll(Scroll::Delta(1));
        } else if y > f32::from(b.size.height) {
            t.scroll(Scroll::Delta(-1));
        }
        t.update_selection(Pos::new(Line(buffer_line(t, row)), Column(col)), side);
        super::refresh();
        return;
    }
    if !inside {
        return;
    }
    if wants_mouse(t, &e.modifiers) && t.mode().contains(TermMode::MOUSE_MOTION) {
        let moved = POINTER.with(|p| p.last_cell.replace(Some((row, col)))) != Some((row, col));
        if moved {
            report(t, 35, &e.modifiers, (row, col), true);
        }
    }
    let link = link_at(t, buffer_line(t, row), col);
    let changed = POINTER.with(|p| p.hover.borrow().as_ref() != link.as_ref());
    if changed {
        POINTER.with(|p| *p.hover.borrow_mut() = link);
        super::refresh();
    }
}

fn mouse_up(t: &Terminal, b: Bounds<Pixels>, e: &MouseUpEvent, cx: &mut App) {
    let (row, col, _) = cell_at(t, b, e.position);
    if let Some(url) = POINTER.with(|p| p.link.take()) {
        if link_at(t, buffer_line(t, row), col).is_some_and(|l| l.3 == url) {
            open_link(t, row, &url);
        }
        return;
    }
    if POINTER.with(|p| p.selecting.borrow().as_ref() != Some(t)) {
        return;
    }
    POINTER.with(|p| p.selecting.take());
    if let Some(n) = POINTER.with(|p| p.reported.take()) {
        report(t, n, &e.modifiers, (row, col), false);
        return;
    }
    if let Some(s) = t.selection_text() {
        #[cfg(target_os = "linux")]
        cx.write_to_primary(ClipboardItem::new_string(s.clone()));
        if t.0.settings.borrow().copy_on_select {
            super::copy_text(s);
        }
    }
    super::refresh();
}

/// Opens a link. One whose address the text does not show is confirmed first.
fn open_link(t: &Terminal, row: i32, url: &str) {
    use crate::i18n::i18n;
    let shown = {
        let g = t.0.grid.borrow();
        let line = Line(buffer_line(t, row));
        let text: String = (0..g.columns()).map(|c| g.grid()[line][Column(c)].c).collect();
        text.contains(url)
    };
    if shown {
        super::open_url(url);
        return;
    }
    let u = url.to_string();
    super::alert(
        &i18n("Open Link?"),
        url,
        vec![
            ("cancel", i18n("Cancel"), super::Look::Default),
            ("open", i18n("Open"), super::Look::Suggested),
        ],
        move |r| {
            if r == "open" {
                super::open_url(&u);
            }
        },
    );
}

fn wheel(t: &Terminal, b: Bounds<Pixels>, e: &ScrollWheelEvent) {
    let ch = t.0.cell_px.get().1;
    let dy = match e.delta {
        ScrollDelta::Lines(l) => l.y * 3.,
        ScrollDelta::Pixels(p) => f32::from(p.y) / ch,
    };
    if e.modifiers.control {
        zoom(t, dy.signum());
        return;
    }
    let total = POINTER.with(|p| p.rest.get()) + dy;
    let lines = total.trunc();
    POINTER.with(|p| p.rest.set(total - lines));
    let lines = lines as i32;
    if lines == 0 {
        return;
    }
    let mode = t.mode();
    if wants_mouse(t, &e.modifiers) {
        let (row, col, _) = cell_at(t, b, e.position);
        let button = if lines > 0 { 64 } else { 65 };
        for _ in 0..lines.unsigned_abs().div_ceil(3) {
            report(t, button, &e.modifiers, (row, col), true);
        }
    } else if mode.contains(TermMode::ALT_SCREEN) {
        if t.0.settings.borrow().wheel_pages_on_alt_screen {
            t.feed_child(if lines > 0 { b"\x1b[5~" } else { b"\x1b[6~" });
        } else if mode.contains(TermMode::ALTERNATE_SCROLL) {
            let app = mode.contains(TermMode::APP_CURSOR);
            let key = match (lines > 0, app) {
                (true, true) => "\x1bOA",
                (true, false) => "\x1b[A",
                (false, true) => "\x1bOB",
                (false, false) => "\x1b[B",
            };
            t.feed_child(key.repeat(lines.unsigned_abs() as usize).as_bytes());
        }
    } else {
        t.scroll(Scroll::Delta(lines));
    }
    super::refresh();
}

/// Changes the text size of one terminal by a step. 0 restores it.
pub fn zoom(t: &Terminal, step: f32) {
    let s = t.0.font_scale.get();
    t.0.font_scale.set(if step == 0. { 1. } else { (s * 1.1_f32.powf(step)).clamp(0.3, 5.) });
    super::refresh();
}

/// The terminal as an element that fills its parent.
pub fn view(t: &Terminal, focused: bool, on_press: Rc<dyn Fn(&mut Window, &mut App)>) -> impl IntoElement {
    const PAD: f32 = 4.;
    let (t1, t2) = (t.clone(), t.clone());
    canvas(
        move |b, window, _| {
            let m = metrics(&t1, window);
            t1.0.cell_px.set(m.cell);
            let inner = Bounds::new(
                b.origin + point(px(PAD), px(PAD / 2.)),
                size(b.size.width - px(PAD * 2.), b.size.height - px(PAD)),
            );
            let cols = (f32::from(inner.size.width) / m.cell.0).floor().max(2.) as usize;
            let rows = (f32::from(inner.size.height) / m.cell.1).floor().max(1.) as usize;
            t1.resize(Size { cols, rows });
            (m, inner, window.insert_hitbox(b, HitboxBehavior::Normal))
        },
        move |b, (m, inner, hitbox), window, cx| {
            window.paint_quad(fill(b, hsla(to_rgb(&t2.0.theme.borrow().background))));
            window.with_content_mask(Some(ContentMask { bounds: b, ..Default::default() }), |window| {
                paint_grid(&t2, &m, inner, focused, window, cx);
                scrollbar(&t2, b, window);
            });
            let over_link = POINTER.with(|p| p.hover.borrow().is_some());
            window.set_cursor_style(
                if over_link { CursorStyle::PointingHand } else { CursorStyle::IBeam },
                &hitbox,
            );
            let (t, h) = (t2.clone(), hitbox.clone());
            window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                if phase.bubble() && h.is_hovered(window) {
                    on_press(window, cx);
                    mouse_down(&t, inner, e, cx);
                    cx.stop_propagation();
                }
            });
            let (t, h) = (t2.clone(), hitbox.clone());
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, _| {
                if phase.bubble() {
                    mouse_move(&t, inner, e, h.is_hovered(window));
                }
            });
            let t = t2.clone();
            window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                if phase.bubble() {
                    mouse_up(&t, inner, e, cx);
                }
            });
            let (t, h) = (t2.clone(), hitbox);
            window.on_mouse_event(move |e: &ScrollWheelEvent, phase, window, cx| {
                if phase.bubble() && h.should_handle_scroll(window) {
                    wheel(&t, inner, e);
                    cx.stop_propagation();
                }
            });
        },
    )
    .size_full()
}

/// A slim indicator of the position in the history.
fn scrollbar(t: &Terminal, b: Bounds<Pixels>, window: &mut Window) {
    if !t.0.settings.borrow().show_scrollbar {
        return;
    }
    let g = t.0.grid.borrow();
    let (hist, off, rows) = (g.grid().history_size(), g.grid().display_offset(), g.screen_lines());
    if hist == 0 || t.mode().contains(TermMode::ALT_SCREEN) {
        return;
    }
    let h = f32::from(b.size.height);
    let total = (hist + rows) as f32;
    let len = (h * rows as f32 / total).max(24.);
    let top = (h - len) * (hist - off) as f32 / hist as f32;
    let r = Bounds::new(
        point(b.origin.x + b.size.width - px(6.), b.origin.y + px(top)),
        size(px(4.), px(len)),
    );
    let mut c = hsla(to_rgb(&t.0.theme.borrow().foreground));
    c.a = if off > 0 { 0.5 } else { 0.25 };
    window.paint_quad(fill(r, c).corner_radii(px(2.)));
}

#[cfg(test)]
mod tests {
    use std::prelude::v1::test;

    use super::*;
    fn k(s: &'static str) -> Keystroke {
        let mut k = Keystroke::parse(s).unwrap();
        if k.key.chars().count() == 1 && !k.modifiers.control {
            k.key_char = Some(k.key.clone());
        }
        k
    }
    fn enc(s: &'static str, mode: TermMode) -> String {
        let auto = (BackspaceSends::Automatic, DeleteSends::Automatic);
        String::from_utf8(encode_key(&k(s), mode, auto).unwrap()).unwrap()
    }
    #[test]
    fn keys_become_the_usual_sequences() {
        let n = TermMode::empty();
        assert_eq!(enc("a", n), "a");
        assert_eq!(enc("ctrl-c", n), "\x03");
        assert_eq!(enc("alt-x", n), "\x1bx");
        assert_eq!(enc("up", n), "\x1b[A");
        assert_eq!(enc("up", TermMode::APP_CURSOR), "\x1bOA");
        assert_eq!(enc("ctrl-right", n), "\x1b[1;5C");
        assert_eq!(enc("shift-tab", n), "\x1b[Z");
        assert_eq!(enc("f5", n), "\x1b[15~");
        assert_eq!(enc("backspace", n), "\x7f");
        assert_eq!(enc("delete", n), "\x1b[3~");
        assert_eq!(enc("space", n), " ");
    }
    #[test]
    fn links_lose_the_punctuation_around_them() {
        assert_eq!(trim_link("https://a.b/c."), "https://a.b/c");
        assert_eq!(trim_link("https://a.b/c)."), "https://a.b/c");
        assert_eq!(trim_link("https://a.b/c_(d)"), "https://a.b/c_(d)");
    }
}
