//! The terminal of a session: an Alacritty grid plus the hooks (output, input,
//! exit, prompt marks) that the session logic subscribes to.
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::{Rc, Weak};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::search::RegexSearch;
use alacritty_terminal::term::{Config, Osc52, TermMode};
use alacritty_terminal::vte::ansi::{CursorShape, CursorStyle, Processor, Rgb};
use rustconn_core::config::TerminalSettings;
use rustconn_core::models::{BackspaceSends, DeleteSends};
use rustconn_core::terminal_themes::TerminalTheme;

/// Text format of [`Terminal::text_range_format`]; only plain text exists.
pub enum Format {
    Text,
}

/// Collects what the grid asks for while it parses output.
#[derive(Clone, Default)]
pub struct Proxy(Rc<RefCell<VecDeque<Event>>>);
impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        self.0.borrow_mut().push_back(event);
    }
}

pub type Grid = alacritty_terminal::Term<Proxy>;

/// Grid dimensions in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub cols: usize,
    pub rows: usize,
}
impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

type Hook<A> = Rc<dyn Fn(&Terminal, A)>;
type Commit = Rc<dyn Fn(&Terminal, &str, u32)>;

/// Identifies a connected hook so that it can be removed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SignalHandlerId(u64);

/// A shell prompt seen through OSC 133.
#[derive(Clone, Copy, Debug)]
pub struct PromptMark {
    pub row: i64,
    pub exit: Option<u64>,
}

pub struct Inner {
    pub grid: RefCell<Grid>,
    parser: RefCell<Processor>,
    proxy: Proxy,
    pub size: Cell<Size>,
    pub laid_out: Cell<bool>,
    pub cell_px: Cell<(f32, f32)>,
    contents: RefCell<Vec<(u64, Hook<()>)>>,
    cursor: RefCell<Vec<Hook<()>>>,
    commit: RefCell<Vec<(u64, Commit)>>,
    exited: RefCell<Vec<(u64, Hook<i32>)>>,
    postexec: RefCell<Vec<Hook<Option<u64>>>>,
    next_id: Cell<u64>,
    pub settings: RefCell<TerminalSettings>,
    pub theme: RefCell<TerminalTheme>,
    pub font_scale: Cell<f32>,
    pub erase: Cell<(BackspaceSends, DeleteSends)>,
    pub title: RefCell<Option<String>>,
    pub marks: RefCell<Vec<PromptMark>>,
    pub search: RefCell<Option<RegexSearch>>,
    /// Marks every match of the search.
    pub search_all: RefCell<Option<rustconn_core::CompiledHighlightRules>>,
    pub search_hit: RefCell<Option<alacritty_terminal::term::search::Match>>,
    pub highlight: RefCell<Option<rustconn_core::CompiledHighlightRules>>,
    pub wants_focus: Cell<bool>,
    pub bell: Cell<bool>,
    osc: RefCell<Vec<u8>>,
    pub read_only: Cell<bool>,
    pub last_input: Cell<std::time::Instant>,
}

#[derive(Clone)]
pub struct Terminal(pub Rc<Inner>);
pub struct WeakTerminal(Weak<Inner>);
impl WeakTerminal {
    pub fn upgrade(&self) -> Option<Terminal> {
        self.0.upgrade().map(Terminal)
    }
}

impl PartialEq for Terminal {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

pub fn to_rgb(c: &rustconn_core::terminal_themes::Color) -> Rgb {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Rgb { r: b(c.r), g: b(c.g), b: b(c.b) }
}

fn grid_config(s: &TerminalSettings) -> Config {
    let shape = match s.cursor_shape.as_str() {
        "IBeam" => CursorShape::Beam,
        "Underline" => CursorShape::Underline,
        _ => CursorShape::Block,
    };
    Config {
        scrolling_history: s.scrollback_lines.min(1_000_000) as usize,
        default_cursor_style: CursorStyle { shape, blinking: s.cursor_blink != "Off" },
        osc52: if s.allow_osc52_clipboard { Osc52::OnlyCopy } else { Osc52::Disabled },
        ..Config::default()
    }
}

impl Terminal {
    pub fn new(settings: &TerminalSettings, theme: TerminalTheme) -> Self {
        let proxy = Proxy::default();
        let size = Size { cols: 80, rows: 24 };
        Self(Rc::new(Inner {
            grid: RefCell::new(Grid::new(grid_config(settings), &size, proxy.clone())),
            parser: RefCell::new(Processor::new()),
            proxy,
            size: Cell::new(size),
            laid_out: Cell::new(false),
            cell_px: Cell::new((8.0, 16.0)),
            contents: RefCell::default(),
            cursor: RefCell::default(),
            commit: RefCell::default(),
            exited: RefCell::default(),
            postexec: RefCell::default(),
            next_id: Cell::new(1),
            settings: RefCell::new(settings.clone()),
            theme: RefCell::new(theme),
            font_scale: Cell::new(1.0),
            erase: Cell::new((BackspaceSends::Automatic, DeleteSends::Automatic)),
            title: RefCell::default(),
            marks: RefCell::default(),
            search: RefCell::default(),
            search_all: RefCell::default(),
            search_hit: RefCell::default(),
            highlight: RefCell::default(),
            wants_focus: Cell::new(false),
            bell: Cell::new(false),
            osc: RefCell::default(),
            read_only: Cell::new(false),
            last_input: Cell::new(std::time::Instant::now()),
        }))
    }
    pub fn downgrade(&self) -> WeakTerminal {
        WeakTerminal(Rc::downgrade(&self.0))
    }
    pub fn apply_settings(&self, s: &TerminalSettings, theme: TerminalTheme) {
        self.0.grid.borrow_mut().set_options(grid_config(s));
        *self.0.settings.borrow_mut() = s.clone();
        *self.0.theme.borrow_mut() = theme;
        crate::ui::refresh();
    }
    pub fn grab_focus(&self) {
        self.0.wants_focus.set(true);
        crate::ui::refresh();
    }
    pub fn mode(&self) -> TermMode {
        *self.0.grid.borrow().mode()
    }

    // ---- output -------------------------------------------------------------

    /// Shows bytes that the session (or Putter itself) wrote.
    pub fn feed(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        // Stop right after each OSC 133 mark so that its row is the cursor's.
        let mut from = 0;
        for (end, exit) in self.scan_marks(bytes) {
            self.advance(&bytes[from..end]);
            from = end;
            let row = self.cursor_position().1;
            match exit {
                MarkKind::Prompt => self.0.marks.borrow_mut().push(PromptMark { row, exit: None }),
                MarkKind::Finished(code) => {
                    if let Some(m) = self.0.marks.borrow_mut().last_mut() {
                        m.exit = code;
                    }
                    let hooks = self.0.postexec.borrow().clone();
                    for h in hooks {
                        h(self, code);
                    }
                }
            }
        }
        self.advance(&bytes[from..]);
        if self.0.settings.borrow().scroll_on_output {
            self.scroll_to_bottom();
        }
        let hooks: Vec<Hook<()>> = self.0.contents.borrow().iter().map(|(_, h)| h.clone()).collect();
        for h in hooks {
            h(self, ());
        }
        for h in self.0.cursor.borrow().clone() {
            h(self, ());
        }
        crate::ui::refresh_terminals();
    }

    fn advance(&self, bytes: &[u8]) {
        self.0.parser.borrow_mut().advance(&mut *self.0.grid.borrow_mut(), bytes);
        loop {
            let Some(ev) = self.0.proxy.0.borrow_mut().pop_front() else { break };
            self.on_event(ev);
        }
    }

    fn on_event(&self, ev: Event) {
        match ev {
            Event::PtyWrite(s) => self.reply(&s),
            Event::Title(t) => {
                *self.0.title.borrow_mut() = Some(t).filter(|t| !t.trim().is_empty());
            }
            Event::ResetTitle => *self.0.title.borrow_mut() = None,
            Event::Bell => self.0.bell.set(true),
            Event::ClipboardStore(_, text) => {
                if self.0.settings.borrow().allow_osc52_clipboard {
                    crate::ui::copy_text(text);
                }
            }
            // The remote side never gets to read the clipboard.
            Event::ClipboardLoad(..) => {}
            Event::ColorRequest(i, f) => {
                let theme = self.0.theme.borrow();
                let c = match i {
                    0..=15 => to_rgb(&theme.palette[i]),
                    257 => to_rgb(&theme.background),
                    258 => to_rgb(&theme.cursor),
                    16..=255 => indexed_rgb(i as u8),
                    _ => to_rgb(&theme.foreground),
                };
                drop(theme);
                self.reply(&f(c));
            }
            Event::TextAreaSizeRequest(f) => {
                let (size, (w, h)) = (self.0.size.get(), self.0.cell_px.get());
                self.reply(&f(WindowSize {
                    num_lines: size.rows as u16,
                    num_cols: size.cols as u16,
                    cell_width: w as u16,
                    cell_height: h as u16,
                }));
            }
            _ => {}
        }
    }

    /// Finds OSC 133 marks, also those split over two reads.
    fn scan_marks(&self, bytes: &[u8]) -> Vec<(usize, MarkKind)> {
        let mut out = Vec::new();
        let mut acc = self.0.osc.borrow_mut();
        for (i, &b) in bytes.iter().enumerate() {
            if acc.is_empty() {
                if b == 0x1b {
                    acc.push(b);
                }
                continue;
            }
            const HEAD: &[u8] = b"\x1b]133;";
            if acc.len() < HEAD.len() {
                if b == HEAD[acc.len()] {
                    acc.push(b);
                } else {
                    acc.clear();
                    if b == 0x1b {
                        acc.push(b);
                    }
                }
                continue;
            }
            if b == 0x07 || (b == b'\\' && acc.last() == Some(&0x1b)) {
                let body = String::from_utf8_lossy(&acc[HEAD.len()..])
                    .trim_end_matches('\x1b')
                    .to_string();
                acc.clear();
                let mut parts = body.split(';');
                match parts.next() {
                    Some("A") => out.push((i + 1, MarkKind::Prompt)),
                    Some("D") => {
                        let code = parts.next().and_then(|c| c.trim().parse().ok());
                        out.push((i + 1, MarkKind::Finished(code)));
                    }
                    _ => {}
                }
            } else if acc.len() > 256 {
                acc.clear();
            } else {
                acc.push(b);
            }
        }
        out
    }

    pub fn reset(&self, clear_history: bool) {
        self.advance(b"\x1bc");
        if clear_history {
            self.advance(b"\x1b[3J");
            self.0.marks.borrow_mut().clear();
        }
        crate::ui::refresh();
    }

    // ---- input --------------------------------------------------------------

    /// Terminal replies skip read-only mode and the input observers' echo rules.
    fn reply(&self, text: &str) {
        self.emit_commit(text);
    }

    /// Sends text to the child the way typing does.
    pub fn feed_child(&self, bytes: &[u8]) {
        if self.0.read_only.get() {
            return;
        }
        self.0.last_input.set(std::time::Instant::now());
        self.emit_commit(&String::from_utf8_lossy(bytes));
        if self.0.settings.borrow().scroll_on_keystroke {
            self.scroll_to_bottom();
        }
    }

    fn emit_commit(&self, text: &str) {
        let hooks: Vec<Commit> = self.0.commit.borrow().iter().map(|(_, h)| h.clone()).collect();
        for h in hooks {
            h(self, text, text.len() as u32);
        }
    }

    /// Pastes with bracketed paste when the application asked for it.
    pub fn paste_text(&self, text: &str) {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.mode().contains(TermMode::BRACKETED_PASTE) {
            let clean = text.replace('\x1b', "");
            self.feed_child(format!("\x1b[200~{clean}\x1b[201~").as_bytes());
        } else {
            self.feed_child(text.as_bytes());
        }
    }

    // ---- hooks --------------------------------------------------------------

    fn id(&self) -> u64 {
        let id = self.0.next_id.get();
        self.0.next_id.set(id + 1);
        id
    }
    pub fn connect_contents_changed(&self, f: impl Fn(&Self) + 'static) -> SignalHandlerId {
        let id = self.id();
        self.0.contents.borrow_mut().push((id, Rc::new(move |t, ()| f(t))));
        SignalHandlerId(id)
    }
    pub fn connect_cursor_moved(&self, f: impl Fn(&Self) + 'static) {
        self.0.cursor.borrow_mut().push(Rc::new(move |t, ()| f(t)));
    }
    pub fn connect_commit(&self, f: impl Fn(&Self, &str, u32) + 'static) -> SignalHandlerId {
        let id = self.id();
        self.0.commit.borrow_mut().push((id, Rc::new(f)));
        SignalHandlerId(id)
    }
    pub fn connect_child_exited(&self, f: impl Fn(&Self, i32) + 'static) -> SignalHandlerId {
        let id = self.id();
        self.0.exited.borrow_mut().push((id, Rc::new(f)));
        SignalHandlerId(id)
    }
    pub fn connect_command_finished(&self, f: impl Fn(Option<u64>) + 'static) {
        self.0.postexec.borrow_mut().push(Rc::new(move |_, c| f(c)));
    }
    pub fn disconnect(&self, id: SignalHandlerId) {
        self.0.contents.borrow_mut().retain(|(i, _)| *i != id.0);
        self.0.commit.borrow_mut().retain(|(i, _)| *i != id.0);
        self.0.exited.borrow_mut().retain(|(i, _)| *i != id.0);
    }
    pub fn emit_child_exited(&self, status: i32) {
        let hooks: Vec<Hook<i32>> = self.0.exited.borrow().iter().map(|(_, h)| h.clone()).collect();
        for h in hooks {
            h(self, status);
        }
        crate::ui::refresh();
    }

    // ---- geometry and text --------------------------------------------------

    pub fn width(&self) -> i32 {
        i32::from(self.0.laid_out.get())
    }
    pub fn height(&self) -> i32 {
        self.width()
    }
    pub fn column_count(&self) -> i64 {
        self.0.size.get().cols as i64
    }
    pub fn row_count(&self) -> i64 {
        self.0.size.get().rows as i64
    }
    pub fn resize(&self, size: Size) {
        self.0.laid_out.set(true);
        if size != self.0.size.get() && size.cols > 1 && size.rows > 0 {
            self.0.size.set(size);
            self.0.grid.borrow_mut().resize(size);
        }
    }
    /// Column and row of the cursor; rows count from the top of the history.
    pub fn cursor_position(&self) -> (i64, i64) {
        let g = self.0.grid.borrow();
        let p = g.grid().cursor.point;
        (p.column.0 as i64, g.grid().history_size() as i64 + i64::from(p.line.0))
    }
    pub fn total_rows(&self) -> i64 {
        self.0.grid.borrow().grid().total_lines() as i64
    }
    /// Text of the rows `from..=to`, counted from the top of the history.
    pub fn text_range_format(
        &self,
        _: Format,
        from: i64,
        _c0: i64,
        to: i64,
        _c1: i64,
    ) -> (Option<String>, usize) {
        let g = self.0.grid.borrow();
        let hist = g.grid().history_size() as i64;
        let last = g.grid().total_lines() as i64 - 1;
        let (from, to) = (from.clamp(0, last), to.clamp(0, last));
        if from > to {
            return (None, 0);
        }
        let p = |row: i64, col| Point::new(Line((row - hist) as i32), Column(col));
        let s = g.bounds_to_string(p(from, 0), p(to, g.columns() - 1));
        let n = s.len();
        (Some(s), n)
    }
    /// The visible screen, as text.
    pub fn screen_text(&self) -> String {
        let g = self.0.grid.borrow();
        g.bounds_to_string(
            Point::new(Line(0), Column(0)),
            Point::new(Line(g.screen_lines() as i32 - 1), Column(g.columns() - 1)),
        )
    }
    pub fn all_text(&self) -> String {
        self.text_range_format(Format::Text, 0, 0, i64::MAX, 0).0.unwrap_or_default()
    }

    // ---- selection, scrolling, search ---------------------------------------

    pub fn has_selection(&self) -> bool {
        self.0.grid.borrow().selection.as_ref().is_some_and(|s| !s.is_empty())
    }
    pub fn selection_text(&self) -> Option<String> {
        self.0.grid.borrow().selection_to_string().filter(|s| !s.is_empty())
    }
    pub fn start_selection(&self, p: Point, side: Side, ty: SelectionType) {
        self.0.grid.borrow_mut().selection = Some(Selection::new(ty, p, side));
    }
    pub fn update_selection(&self, p: Point, side: Side) {
        if let Some(s) = self.0.grid.borrow_mut().selection.as_mut() {
            s.update(p, side);
        }
    }
    pub fn select_all(&self) {
        let mut g = self.0.grid.borrow_mut();
        let start = Point::new(g.topmost_line(), Column(0));
        let end = Point::new(g.bottommost_line(), g.last_column());
        let mut s = Selection::new(SelectionType::Simple, start, Side::Left);
        s.update(end, Side::Right);
        g.selection = Some(s);
    }
    pub fn clear_selection(&self) {
        self.0.grid.borrow_mut().selection = None;
    }
    pub fn scroll(&self, s: Scroll) {
        self.0.grid.borrow_mut().scroll_display(s);
    }
    pub fn scroll_to_bottom(&self) {
        self.scroll(Scroll::Bottom);
    }
    /// Brings a row, counted from the top of the history, to the top.
    pub fn scroll_to_row(&self, row: i64) {
        let mut g = self.0.grid.borrow_mut();
        let hist = g.grid().history_size() as i64;
        let want = (hist - row).clamp(0, hist);
        let now = g.grid().display_offset() as i64;
        g.scroll_display(Scroll::Delta((want - now) as i32));
    }
    pub fn first_visible_row(&self) -> i64 {
        let g = self.0.grid.borrow();
        g.grid().history_size() as i64 - g.grid().display_offset() as i64
    }
    /// Jumps to the previous or next shell prompt. False when there is none.
    pub fn jump_prompt(&self, forward: bool) -> bool {
        let top = self.first_visible_row();
        let marks = self.0.marks.borrow();
        let hit = if forward {
            marks.iter().map(|m| m.row).find(|r| *r > top)
        } else {
            marks.iter().rev().map(|m| m.row).find(|r| *r < top)
        };
        drop(marks);
        hit.map(|r| self.scroll_to_row(r)).is_some()
    }
    /// Sets what the search looks for; false when the pattern is not valid.
    pub fn set_search(&self, pattern: Option<&str>) -> bool {
        *self.0.search_hit.borrow_mut() = None;
        match pattern.map(RegexSearch::new) {
            None => {
                *self.0.search.borrow_mut() = None;
                true
            }
            Some(Ok(r)) => {
                *self.0.search.borrow_mut() = Some(r);
                true
            }
            Some(Err(_)) => {
                *self.0.search.borrow_mut() = None;
                false
            }
        }
    }
    /// Moves to the next match; false when nothing matches.
    pub fn search_step(&self, forward: bool) -> bool {
        let mut rx = self.0.search.borrow_mut();
        let Some(rx) = rx.as_mut() else { return false };
        let mut g = self.0.grid.borrow_mut();
        let dir = if forward { Direction::Right } else { Direction::Left };
        let origin = match (&*self.0.search_hit.borrow(), forward) {
            (Some(m), true) => m.end().add(&*g, alacritty_terminal::index::Boundary::None, 1),
            (Some(m), false) => m.start().sub(&*g, alacritty_terminal::index::Boundary::None, 1),
            (None, _) => Point::new(g.bottommost_line(), g.last_column()),
        };
        let side = if forward { Side::Left } else { Side::Right };
        let hit = g.search_next(rx, origin, dir, side, None);
        if let Some(m) = &hit {
            g.scroll_to_point(*m.start());
        }
        let found = hit.is_some();
        *self.0.search_hit.borrow_mut() = hit;
        found
    }
}

enum MarkKind {
    Prompt,
    Finished(Option<u64>),
}

/// The fixed part of the 256-color palette.
pub fn indexed_rgb(i: u8) -> Rgb {
    if i >= 232 {
        let v = 8 + 10 * (i - 232);
        return Rgb { r: v, g: v, b: v };
    }
    let i = i.saturating_sub(16);
    let c = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
    Rgb { r: c(i / 36), g: c(i / 6 % 6), b: c(i % 6) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn term() -> Terminal {
        Terminal::new(&TerminalSettings::default(), TerminalTheme::dark_theme())
    }
    #[test]
    fn output_lands_on_screen_and_cursor_follows() {
        let t = term();
        t.feed(b"hello\r\nworld");
        assert_eq!(t.cursor_position(), (5, 1));
        assert!(t.screen_text().starts_with("hello\nworld"));
    }
    #[test]
    fn device_status_query_is_answered_through_commit() {
        let t = term();
        let got = Rc::new(RefCell::new(String::new()));
        let g = got.clone();
        t.connect_commit(move |_, s, _| g.borrow_mut().push_str(s));
        t.feed(b"\x1b[6n");
        assert_eq!(*got.borrow(), "\x1b[1;1R");
    }
    #[test]
    fn prompt_marks_survive_split_reads() {
        let t = term();
        let codes = Rc::new(RefCell::new(vec![]));
        let c = codes.clone();
        t.connect_command_finished(move |x| c.borrow_mut().push(x));
        t.feed(b"\x1b]133;A\x07$ false\r\n\x1b]13");
        t.feed(b"3;D;1\x1b\\");
        assert_eq!(*codes.borrow(), vec![Some(1)]);
        assert_eq!(t.0.marks.borrow()[0].row, 0);
    }
    #[test]
    fn search_finds_and_selects_text() {
        let t = term();
        t.feed(b"alpha\r\nbeta\r\nalpha");
        assert!(t.set_search(Some("beta")));
        assert!(t.search_step(false));
        assert_eq!(t.0.search_hit.borrow().as_ref().unwrap().start().line.0, 1);
        t.set_search(Some("gamma"));
        assert!(!t.search_step(false));
    }
    #[test]
    fn bracketed_paste_wraps_and_strips_escapes() {
        let t = term();
        let got = Rc::new(RefCell::new(String::new()));
        let g = got.clone();
        t.connect_commit(move |_, s, _| g.borrow_mut().push_str(s));
        t.feed(b"\x1b[?2004h");
        t.paste_text("a\nb\x1b[201~");
        assert_eq!(*got.borrow(), "\x1b[200~a\rb[201~\x1b[201~");
    }
}

pub mod prelude {}
