//! Plays a session recording into a terminal of its own.
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use rustconn_core::config::TerminalSettings;
use rustconn_core::session::recording::{RecordingEntry, RecordingReader};
use rustconn_core::terminal_themes::TerminalTheme;

use crate::glib;
use crate::vte4::Terminal;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState {
    Idle,
    Playing,
    Stopped,
    Completed,
}

pub struct Playback {
    pub terminal: Terminal,
    pub entry: RefCell<RecordingEntry>,
    pub state: Cell<PlaybackState>,
    reader: RefCell<Option<RecordingReader>>,
    timer: RefCell<Option<glib::SourceId>>,
}

impl Playback {
    pub fn new(entry: &RecordingEntry, settings: &TerminalSettings, theme: TerminalTheme) -> Rc<Self> {
        let p = Rc::new(Self {
            terminal: Terminal::new(settings, theme),
            entry: RefCell::new(entry.clone()),
            state: Cell::new(PlaybackState::Idle),
            reader: RefCell::new(None),
            timer: RefCell::new(None),
        });
        p.terminal.0.read_only.set(true);
        p.load(entry.clone());
        p
    }
    /// Opens a recording, ready to play from its start.
    pub fn load(&self, entry: RecordingEntry) {
        self.stop();
        match RecordingReader::open(&entry.data_path, &entry.timing_path) {
            Ok(r) => *self.reader.borrow_mut() = Some(r),
            Err(e) => {
                *self.reader.borrow_mut() = None;
                crate::toast::show_error_toast_on_active_window(&e.to_string());
            }
        }
        *self.entry.borrow_mut() = entry;
        self.terminal.reset(true);
        self.set(PlaybackState::Idle);
    }
    fn set(&self, s: PlaybackState) {
        self.state.set(s);
        crate::ui::refresh();
    }
    pub fn play(self: &Rc<Self>) {
        match self.state.get() {
            PlaybackState::Playing => return,
            PlaybackState::Completed => {
                let e = self.entry.borrow().clone();
                self.load(e);
            }
            _ => {}
        }
        if self.reader.borrow().is_some() {
            self.set(PlaybackState::Playing);
            self.next();
        }
    }
    pub fn stop(&self) {
        if let Some(t) = self.timer.borrow_mut().take() {
            t.remove();
        }
        if self.state.get() == PlaybackState::Playing {
            self.set(PlaybackState::Stopped);
        }
    }
    pub fn repeat(self: &Rc<Self>) {
        let e = self.entry.borrow().clone();
        self.load(e);
        self.play();
    }
    fn next(self: &Rc<Self>) {
        let chunk = self.reader.borrow_mut().as_mut().and_then(RecordingReader::next_chunk);
        let Some((delay, data)) = chunk else {
            self.set(PlaybackState::Completed);
            return;
        };
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(delay, move || {
            if let Some(p) = weak.upgrade()
                && p.state.get() == PlaybackState::Playing
            {
                p.terminal.feed(&data);
                p.next();
            }
        });
        *self.timer.borrow_mut() = Some(timer);
    }
}
