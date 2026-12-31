//! RDP sessions: the built-in IronRDP client drawn in a tab, with FreeRDP in a
//! window of its own as the fallback for servers and settings it can't serve.
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::process::Child;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use rustconn_core::models::{RdpKeyboardHook, RdpServerOs, Snippet};
use rustconn_core::rdp_client::{
    ClipboardFormatInfo, FirstFrameWatchdog, GraphicsMode, RdpClient, RdpClientCommand,
    RdpClientConfig, RdpClientEvent,
};
use secrecy::ExposeSecret;
use tokio::sync::mpsc::UnboundedSender;

use crate::glib;
use crate::i18n::{i18n, i18n_f};
use crate::screen::{Pointer, Screen, keysym};
use crate::toast::show_warning_toast_on_active_window as warn_toast;

pub mod cert;
pub mod connection {
    pub use super::failure_api::*;
}
pub mod detect;
pub mod ephemeral_args;
mod failure;
pub mod launcher;
mod thread;
pub mod types;

mod failure_api {
    pub fn warn_unsupported_freerdp(v: Option<rustconn_core::protocol::FreeRdpVersion>) {
        super::failure::warn_unsupported_freerdp(v);
    }
    pub fn no_supported_freerdp_message() -> String {
        super::failure::no_supported_freerdp_message()
    }
    pub fn reports_changed_certificate(s: &str) -> bool {
        super::failure::reports_changed_certificate(s)
    }
    pub fn certificate_changed_message(l: &super::launcher::StdoutLines) -> String {
        super::failure::certificate_changed_message(l)
    }
}

use failure::{FreeRdpRequirement, FreerdpFailure};
pub(crate) use launcher::{SafeFreeRdpLauncher, StderrLines, StdoutLines};
use thread::{ChunkOutcome, ClipboardFileTransfer, FILE_DOWNLOAD_CHUNK_SIZE};
pub use types::*;

pub fn is_credentials_required_message(m: &str) -> bool {
    failure::is_credentials_required_message(m)
}
pub fn is_invalid_credentials_message(m: &str) -> bool {
    failure::is_invalid_credentials_message(m)
}

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(8);
const FIRST_FRAME_EXTENSION: Duration = Duration::from_secs(12);
const GATEWAY_TARGET_PORT: u16 = 3389;

type Slot<F> = RefCell<Option<Rc<F>>>;

#[derive(Default)]
struct Hooks {
    state: Slot<dyn Fn(RdpConnectionState)>,
    error: Slot<dyn Fn(&str)>,
    reconnect: Slot<dyn Fn()>,
    fallback: Slot<dyn Fn(&str)>,
    legacy: Slot<dyn Fn(LegacySecurityDecision)>,
    cert: Slot<dyn Fn(&str, u16, &str)>,
    view_only: Slot<dyn Fn(bool)>,
    frame: Slot<dyn Fn()>,
    connecting: Slot<dyn Fn(bool)>,
}
fn get<F: ?Sized>(s: &Slot<F>) -> Option<Rc<F>> {
    s.borrow().clone()
}

#[derive(Default)]
pub struct Inner {
    pub screen: Screen,
    state: Cell<RdpConnectionState>,
    config: RefCell<Option<RdpConfig>>,
    stale: Cell<bool>,
    generation: Cell<u64>,
    tx: RefCell<Option<UnboundedSender<RdpClientCommand>>>,
    embedded: Cell<bool>,
    pub view_only: Cell<bool>,
    toolbar_enabled: Cell<bool>,
    /// Text of the banner over a picture that is no longer live.
    pub banner: RefCell<Option<String>>,
    status: RefCell<Option<(String, Instant)>>,
    remote_text: RefCell<Option<String>>,
    /// Local clipboard text the server already knows.
    announced: RefCell<Option<String>>,
    files: RefCell<ClipboardFileTransfer>,
    offered_files: Cell<bool>,
    process: RefCell<Option<Child>>,
    attempt: Cell<u32>,
    reconnect_timer: RefCell<Option<glib::SourceId>>,
    resize_timer: RefCell<Option<glib::SourceId>>,
    jiggler: RefCell<Option<glib::SourceId>>,
    force_legacy_next: Cell<bool>,
    gfx_retry: Cell<bool>,
    tls_only: Cell<bool>,
    requested: Cell<(u32, u32)>,
    hook: Cell<Option<RdpKeyboardHook>>,
    held: RefCell<Vec<Key>>,
    snippets: RefCell<Vec<Snippet>>,
    refused_folders: RefCell<Vec<String>>,
    audio: RefCell<Option<crate::audio::RdpAudioPlayer>>,
    mic: RefCell<Option<crate::audio::RdpMicrophone>>,
    hooks: Hooks,
}

#[derive(Clone, Copy, PartialEq)]
enum Key {
    Scan(u16, bool),
    Char(char),
}

pub struct EmbeddedRdpWidget(pub Rc<Inner>);

impl Default for EmbeddedRdpWidget {
    fn default() -> Self {
        Self::new()
    }
}

fn scale_percent(scale: f64) -> u16 {
    (scale * 100.0) as u16
}

impl EmbeddedRdpWidget {
    pub fn new() -> Self {
        let i = Inner::default();
        i.toolbar_enabled.set(true);
        Self(Rc::new(i))
    }
    pub const fn widget(&self) -> crate::gtk4::Widget {
        crate::gtk4::Widget
    }
    pub fn drawing_area(&self) -> &Screen {
        &self.0.screen
    }
    pub fn state(&self) -> RdpConnectionState {
        self.0.state.get()
    }
    pub fn is_embedded(&self) -> bool {
        self.0.embedded.get()
    }
    pub fn is_connected(&self) -> bool {
        self.state() == RdpConnectionState::Connected
    }
    /// Marks a session whose server may be gone after the computer slept.
    pub fn mark_stale(&self) {
        if self.is_connected() && !self.0.stale.replace(true) {
            *self.0.banner.borrow_mut() =
                Some(i18n("Connection may have been lost while the computer slept"));
            crate::ui::refresh();
        }
    }
    pub fn is_disconnected(&self) -> bool {
        matches!(self.state(), RdpConnectionState::Disconnected | RdpConnectionState::Error)
    }
    pub fn host(&self) -> String {
        self.0.config.borrow().as_ref().map(|c| c.host.clone()).unwrap_or_default()
    }
    pub fn show_toolbar(&self) {}
    pub fn set_toolbar_enabled(&self, on: bool) {
        self.0.toolbar_enabled.set(on);
    }
    pub fn toolbar_enabled(&self) -> bool {
        self.0.toolbar_enabled.get()
    }
    pub fn set_keyboard_hook(&self, h: Option<RdpKeyboardHook>) {
        self.0.hook.set(h);
    }
    pub fn keyboard_hook(&self) -> Option<RdpKeyboardHook> {
        self.0.hook.get()
    }
    pub fn status(&self) -> Option<String> {
        let s = self.0.status.borrow();
        s.as_ref().filter(|s| s.1 > Instant::now()).map(|s| s.0.clone())
    }
    pub fn status_for(&self, text: String, secs: u64) {
        self.0.say(text, secs);
    }
    pub fn update_scripts_menu(&self, snippets: &[&Snippet]) {
        *self.0.snippets.borrow_mut() = snippets.iter().map(|s| (*s).clone()).collect();
    }
    pub fn scripts(&self) -> Vec<Snippet> {
        self.0.snippets.borrow().clone()
    }
    /// Runs a snippet on the remote side, after a question if it asks for one.
    pub fn run_script(&self, s: &Snippet) {
        if !self.accepts_input() {
            return;
        }
        let (i, s2) = (self.0.clone(), s.clone());
        if !s.confirm_before_run {
            i.send_script(&s2);
            return;
        }
        crate::alert::show_confirm(
            &crate::gtk4::Widget,
            &i18n("Execute Snippet?"),
            &i18n_f(
                "This runs “{}” in the active session:\n\n{}",
                &[&s.name, &crate::window::snippets::truncate_command(&s.command)],
            ),
            &i18n("Run"),
            true,
            move |ok| {
                if ok {
                    i.send_script(&s2);
                }
            },
        );
    }
    /// Asks the server for a desktop of the size it is drawn at.
    pub fn fit_resolution(&self) {
        if self.is_connected() && self.0.embedded.get() {
            self.0.fit_desktop();
        }
    }
    pub fn server_os(&self) -> RdpServerOs {
        self.0.config.borrow().as_ref().map(|c| c.server_os).unwrap_or_default()
    }

    // ---- hooks --------------------------------------------------------------

    pub fn connect_state_changed(&self, f: impl Fn(RdpConnectionState) + 'static) {
        *self.0.hooks.state.borrow_mut() = Some(Rc::new(f));
    }
    pub fn connect_error(&self, f: impl Fn(&str) + 'static) {
        *self.0.hooks.error.borrow_mut() = Some(Rc::new(f));
    }
    pub fn connect_reconnect(&self, f: impl Fn() + 'static) {
        *self.0.hooks.reconnect.borrow_mut() = Some(Rc::new(f));
    }
    pub fn connect_fallback(&self, f: impl Fn(&str) + 'static) {
        *self.0.hooks.fallback.borrow_mut() = Some(Rc::new(f));
    }
    pub fn connect_legacy_security_required(&self, f: impl Fn(LegacySecurityDecision) + 'static) {
        *self.0.hooks.legacy.borrow_mut() = Some(Rc::new(f));
    }
    pub fn connect_cert_changed(&self, f: impl Fn(&str, u16, &str) + 'static) {
        *self.0.hooks.cert.borrow_mut() = Some(Rc::new(f));
    }
    pub fn connect_view_only_changed(&self, f: impl Fn(bool) + 'static) {
        *self.0.hooks.view_only.borrow_mut() = Some(Rc::new(f));
    }
    pub fn connect_frame_arrived(&self, f: impl Fn() + 'static) {
        *self.0.hooks.frame.borrow_mut() = Some(Rc::new(f));
    }
    pub fn connect_connecting_changed(&self, f: impl Fn(bool) + 'static) {
        *self.0.hooks.connecting.borrow_mut() = Some(Rc::new(f));
    }

    // ---- connecting ---------------------------------------------------------

    pub fn connect(&self, config: &RdpConfig) -> Result<(), EmbeddedRdpError> {
        self.0.connect(config)
    }
    pub fn reconnect(&self) -> Result<(), EmbeddedRdpError> {
        let cfg = self.0.config.borrow().clone();
        let Some(mut cfg) = cfg else {
            return Err(EmbeddedRdpError::Connection("No previous configuration to reconnect".into()));
        };
        if !self.0.force_legacy_next.replace(false) {
            cfg.force_legacy_graphics = false;
        }
        self.connect(&cfg)
    }
    /// What the Reconnect button does.
    pub fn request_reconnect(&self) {
        self.0.attempt.set(0);
        self.0.ask_reconnect();
    }
    pub fn disconnect(&self) {
        let i = &self.0;
        i.generation.set(i.generation.get() + 1);
        i.attempt.set(0);
        if let Some(t) = i.reconnect_timer.borrow_mut().take() {
            t.remove();
        }
        i.drop_client();
        i.kill_process();
        i.files.borrow_mut().clear();
        i.set_state(RdpConnectionState::Disconnected);
    }

    // ---- input --------------------------------------------------------------

    pub fn accepts_input(&self) -> bool {
        input_allowed(self.0.embedded.get(), self.0.state.get(), self.0.view_only.get())
    }
    pub fn set_view_only(&self, on: bool) {
        if self.0.view_only.replace(on) != on {
            self.release_keys();
            if on {
                self.0.stop_jiggler();
            }
            if let Some(f) = get(&self.0.hooks.view_only) {
                f(on);
            }
            crate::ui::refresh();
        }
    }
    /// `key` is a GPUI key name, `typed` the character it would type.
    pub fn key(&self, key: &str, typed: Option<&str>, pressed: bool) {
        if !self.accepts_input() {
            return;
        }
        let scan = |sym| rustconn_core::rdp_client::keyval_to_scancode(sym);
        // The scancode names the key; the server applies its own layout.
        let k = keysym(key, None)
            .and_then(scan)
            .or_else(|| keysym(key, typed).and_then(scan))
            .map(|s| Key::Scan(s.code, s.extended))
            .or_else(|| typed.and_then(|t| t.chars().next()).map(Key::Char));
        let Some(k) = k else { return };
        let mut held = self.0.held.borrow_mut();
        held.retain(|h| *h != k);
        if pressed {
            held.push(k);
        }
        drop(held);
        self.0.send_key(k, pressed);
    }
    pub fn release_keys(&self) {
        for k in self.0.held.take() {
            self.0.send_key(k, false);
        }
    }
    pub fn pointer_moved(&self, x: f64, y: f64) {
        let s = &self.0.screen;
        s.pointer_at.set((x, y));
        if self.accepts_input() {
            let (x, y) = s.to_remote(x, y);
            self.0.send(RdpClientCommand::PointerEvent { x, y, buttons: s.buttons.get() });
        }
    }
    /// Buttons: 1 left, 2 middle, 3 right, 8 back, 9 forward.
    pub fn button(&self, x: f64, y: f64, button: u32, pressed: bool) {
        if !self.accepts_input() {
            return;
        }
        let s = &self.0.screen;
        let (x, y) = s.to_remote(x, y);
        let (mask, code) = match button {
            1 => (1, 1),
            2 => (4, 3),
            3 => (2, 2),
            8 => (0, 4),
            9 => (0, 5),
            _ => return,
        };
        s.buttons.set(if pressed { s.buttons.get() | mask } else { s.buttons.get() & !mask });
        self.0.send(if pressed {
            RdpClientCommand::MouseButtonPress { x, y, button: code }
        } else {
            RdpClientCommand::MouseButtonRelease { x, y, button: code }
        });
    }
    pub fn wheel(&self, dx: f64, dy: f64) {
        if self.accepts_input() {
            let v = |d: f64| (d * 120.0).clamp(-1200.0, 1200.0) as i16;
            self.0.send(RdpClientCommand::WheelEvent { horizontal: v(-dx), vertical: v(dy) });
        }
    }
    pub fn send_ctrl_alt_del(&self) {
        if self.accepts_input() {
            self.0.send(RdpClientCommand::SendCtrlAltDel);
        }
    }
    /// Runs one of the core's quick actions, such as `task-manager`.
    pub fn quick_action(&self, id: &str) {
        if !self.accepts_input() {
            return;
        }
        if let Some(keys) = rustconn_core::build_hotkey_sequence(id) {
            self.0.send(RdpClientCommand::SendKeySequence { keys });
        } else if let Some(cmd) = rustconn_core::run_command_for(id) {
            self.run_dialog(cmd);
        }
    }
    /// Types a command into the Windows Run dialog.
    pub fn run_dialog(&self, command: &str) {
        if !self.accepts_input() {
            return;
        }
        self.0.send(RdpClientCommand::SendKeySequence { keys: rustconn_core::build_open_run_dialog() });
        self.0.send(RdpClientCommand::AutotypeText {
            text: command.to_string(),
            inter_char_delay_ms: 30,
            initial_delay_ms: 300,
        });
        self.0.send(RdpClientCommand::SendKeySequence { keys: rustconn_core::build_enter_sequence() });
    }
    /// Types text key by key, for places that refuse a paste.
    pub fn type_text(&self, text: &str) {
        if !self.accepts_input() || text.is_empty() {
            return;
        }
        let (delay, initial) = self
            .0
            .config
            .borrow()
            .as_ref()
            .map_or((20, 0), |c| (c.autotype_delay_ms, c.autotype_initial_delay_ms));
        self.0.send(RdpClientCommand::AutotypeText {
            text: text.to_string(),
            inter_char_delay_ms: delay,
            initial_delay_ms: initial,
        });
        self.0.say(i18n_f("Typing {} chars", &[&text.chars().count().to_string()]), 2);
    }

    // ---- clipboard ----------------------------------------------------------

    pub fn copy_remote_clipboard(&self) {
        if !self.0.shares_clipboard() {
            self.0.say(i18n("Clipboard sharing is off"), 2);
            return;
        }
        match self.0.remote_text.borrow().clone() {
            Some(t) => {
                self.0.say(i18n_f("Copied {} chars", &[&t.len().to_string()]), 2);
                *self.0.announced.borrow_mut() = Some(t.clone());
                crate::ui::copy_text(t);
            }
            None => self.0.say(i18n("No remote clipboard data"), 2),
        }
    }
    pub fn paste_local_clipboard(&self) {
        if !self.0.shares_clipboard() {
            self.0.say(i18n("Clipboard sharing is off"), 2);
            return;
        }
        if !self.accepts_input() {
            return;
        }
        let i = self.0.clone();
        crate::ui::read_clipboard(move |text| {
            let Some(text) = text.filter(|t| !t.is_empty()) else {
                i.say(i18n("Local clipboard is empty"), 2);
                return;
            };
            i.say(i18n_f("Pasted {} chars", &[&text.len().to_string()]), 2);
            i.send(RdpClientCommand::ClipboardText(text));
            glib::timeout_add_local_once(Duration::from_millis(150), move || {
                let keys =
                    vec![(0x1D, true, false), (0x2F, true, false), (0x2F, false, false), (0x1D, false, false)];
                i.send(RdpClientCommand::SendKeySequence { keys });
            });
        });
    }
    /// Called while the session has the focus with what the clipboard holds.
    pub fn local_clipboard(&self, text: Option<String>) {
        let i = &self.0;
        let Some(text) = text else { return };
        if !self.accepts_input() || !i.shares_clipboard() || i.offered_files.get() {
            return;
        }
        if i.announced.borrow().as_ref() == Some(&text) {
            return;
        }
        *i.announced.borrow_mut() = Some(text);
        if i.files.borrow().holds_local_announce() {
            i.files.borrow_mut().defer_announce();
            return;
        }
        i.announce_text();
    }
    /// How many files the remote clipboard offers.
    pub fn offered_file_count(&self) -> usize {
        self.0.files.borrow().available_files.len()
    }
    pub fn save_files_to(&self, dir: PathBuf) {
        let first = {
            let mut f = self.0.files.borrow_mut();
            if f.begin_batch(dir) == 0 { None } else { f.start_next_download() }
        };
        match first {
            Some((stream, file)) => {
                self.0.say(i18n("Downloading files…"), 600);
                self.0.ask_size(stream, file);
            }
            None => self.0.release_announce_hold(),
        }
    }
    /// Offers local files to the server; it fetches them on paste.
    pub fn offer_files(&self, paths: Vec<PathBuf>) {
        use rustconn_core::rdp_client::ClipboardFileInfo;
        if !self.accepts_input() || !self.0.shares_clipboard() {
            return;
        }
        let paths: Vec<PathBuf> = paths.into_iter().filter(|p| p.is_file()).collect();
        let files: Vec<ClipboardFileInfo> = paths
            .iter()
            .enumerate()
            .map(|(n, p)| {
                let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
                let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                ClipboardFileInfo::new(name, size, 0x80, 0, n as u32)
            })
            .collect();
        if files.is_empty() {
            return;
        }
        self.0.offered_files.set(true);
        self.0.say(i18n_f("{} files ready. Paste them on the remote side.", &[&files.len().to_string()]), 4);
        self.0.send(RdpClientCommand::InitiateFileCopy { paths, files });
    }

    /// Called after the drawing area changed its size.
    pub fn resized(&self) {
        let i = self.0.clone();
        if !self.is_connected() || !i.embedded.get() {
            return;
        }
        if !i.config.borrow().as_ref().is_some_and(|c| c.dynamic_resolution) {
            return;
        }
        let weak = Rc::downgrade(&i);
        let t = glib::timeout_add_local_once(Duration::from_millis(400), move || {
            if let Some(i) = weak.upgrade() {
                i.fit_desktop();
            }
        });
        if let Some(old) = i.resize_timer.borrow_mut().replace(t) {
            old.remove();
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.drop_client();
        self.kill_process();
    }
}

impl Inner {
    fn send_script(self: &Rc<Self>, s: &Snippet) {
        use rustconn_core::models::ScriptDelivery as D;
        let paste = match s.delivery {
            D::Clipboard => true,
            D::Autotype => false,
            D::Auto => self.config.borrow().as_ref().is_none_or(|c| c.script_paste_via_clipboard),
        } && self.shares_clipboard();
        if self.tx.borrow().is_none() {
            self.say(i18n("Channel not ready"), 3);
            return;
        }
        let i = self.clone();
        let enter = move || {
            i.send(RdpClientCommand::SendKeySequence { keys: rustconn_core::build_enter_sequence() });
            i.say(i18n("Script sent"), 3);
        };
        if !paste {
            self.send(RdpClientCommand::AutotypeText {
                text: s.command.clone(),
                inter_char_delay_ms: 5,
                initial_delay_ms: 0,
            });
            glib::timeout_add_local_once(Duration::from_millis(500), enter);
            return;
        }
        self.send(RdpClientCommand::ClipboardText(s.command.clone()));
        let i = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(150), move || {
            let keys = vec![(0x1D, true, false), (0x2F, true, false), (0x2F, false, false), (0x1D, false, false)];
            i.send(RdpClientCommand::SendKeySequence { keys });
            glib::timeout_add_local_once(Duration::from_millis(200), enter);
        });
    }
    fn send(&self, c: RdpClientCommand) {
        if let Some(tx) = &*self.tx.borrow() {
            let _ = tx.send(c);
        }
    }
    fn send_key(&self, k: Key, pressed: bool) {
        self.send(match k {
            Key::Scan(scancode, extended) => RdpClientCommand::KeyEvent { scancode, pressed, extended },
            Key::Char(character) => RdpClientCommand::UnicodeEvent { character, pressed },
        });
    }
    fn say(&self, text: String, secs: u64) {
        *self.status.borrow_mut() = Some((text, Instant::now() + Duration::from_secs(secs)));
        glib::timeout_add_local_once(Duration::from_secs(secs) + Duration::from_millis(50), crate::ui::refresh);
        crate::ui::refresh();
    }
    fn set_state(&self, s: RdpConnectionState) {
        self.state.set(s);
        if let Some(f) = get(&self.hooks.connecting) {
            f(s == RdpConnectionState::Connecting);
        }
        if let Some(f) = get(&self.hooks.state) {
            f(s);
        }
        crate::ui::refresh();
    }
    fn fail(&self, message: &str) {
        self.drop_client();
        self.set_state(RdpConnectionState::Error);
        if let Some(f) = get(&self.hooks.error) {
            f(message);
        }
    }
    fn report_fallback(&self, message: &str) {
        if let Some(f) = get(&self.hooks.fallback) {
            f(message);
        }
    }
    fn ask_reconnect(&self) {
        if let Some(f) = get(&self.hooks.reconnect) {
            f();
        }
    }
    fn shares_clipboard(&self) -> bool {
        self.config.borrow().as_ref().is_none_or(|c| c.clipboard_direction.enabled())
    }
    fn stop_jiggler(&self) {
        if let Some(t) = self.jiggler.borrow_mut().take() {
            t.remove();
        }
    }
    /// The polling loop sees the missing sender and drops the client.
    fn drop_client(&self) {
        self.embedded.set(false);
        self.held.borrow_mut().clear();
        self.stop_jiggler();
        self.send(RdpClientCommand::Disconnect);
        *self.tx.borrow_mut() = None;
        self.audio.borrow_mut().take();
        self.mic.borrow_mut().take();
    }
    fn kill_process(&self) {
        if let Some(mut c) = self.process.borrow_mut().take() {
            let _ = c.kill();
            std::thread::spawn(move || c.wait());
        }
    }

    fn connect(self: &Rc<Self>, config: &RdpConfig) -> Result<(), EmbeddedRdpError> {
        self.drop_client();
        self.kill_process();
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.view_only.set(false);
        *self.config.borrow_mut() = Some(config.clone());
        if self.attempt.get() == 0 {
            *self.banner.borrow_mut() = None;
        }
        self.set_state(RdpConnectionState::Connecting);
        if matches!(config.security_layer, rustconn_core::models::RdpSecurityLayer::Rdp) {
            self.ask_legacy_consent(generation, None);
            return Ok(());
        }
        if let Some(need) = FreeRdpRequirement::of(config) {
            self.report_fallback(&need.message());
        } else {
            if !config.extra_args.is_empty() {
                warn_toast(&i18n(
                    "Custom FreeRDP arguments are ignored by the embedded client. Set the RDP client mode to External to apply them.",
                ));
            }
            match self.connect_ironrdp(config, generation) {
                Ok(()) => return Ok(()),
                Err(e) => self.report_fallback(&format!("IronRDP connection failed: {e}")),
            }
        }
        self.launch_external(generation, Some(i18n("RDP session will open in an external window")));
        Ok(())
    }

    /// Desktop size to ask for: the drawing area in device pixels.
    fn wanted_size(&self, config: &RdpConfig) -> (u32, u32, u32) {
        let scale = config.scale_override.resolved_scale(self.screen.fractional_scale());
        self.screen.scale.set(scale);
        let percent = scale_percent(scale);
        let (w, h) = self.screen.area();
        if w > 100.0 && h > 100.0 {
            let r = rustconn_core::display_geometry::desktop_request_for_area(
                (w * scale) as u32,
                (h * scale) as u32,
                640,
                480,
                percent,
            );
            ((r.width & !1).min(7680), (r.height & !1).min(4320), r.scale_percent.into())
        } else {
            (config.width, config.height, percent.into())
        }
    }

    fn connect_ironrdp(self: &Rc<Self>, config: &RdpConfig, generation: u64) -> Result<(), EmbeddedRdpError> {
        let gateway = config.gateway_hostname.clone().filter(|h| !h.is_empty());
        if gateway.is_some() && config.port != GATEWAY_TARGET_PORT {
            return Err(EmbeddedRdpError::GatewayNotSupported);
        }
        let (width, height, percent) = self.wanted_size(config);
        self.requested.set((width, height));
        let folders = config
            .shared_folders
            .iter()
            .map(|f| rustconn_core::rdp_client::SharedFolder::new(&f.share_name, &f.local_path))
            .collect();
        let u16_of = |v: u32| u16::try_from(v).unwrap_or(u16::MAX);
        let mut c = RdpClientConfig::new(&config.host)
            .with_port(config.port)
            .with_resolution(u16_of(width), u16_of(height))
            .with_clipboard_direction(config.clipboard_direction)
            .with_shared_folders(folders)
            .with_printer(config.printer_enabled)
            .with_audio(config.audio_mode.is_local_playback())
            .with_performance_mode(config.performance_mode)
            .with_color_depth(config.performance_mode.color_depth())
            .with_scale_factor(percent);
        c.microphone_enabled = config.microphone_enabled;
        c.load_balance_info.clone_from(&config.load_balance_info);
        if let Some(u) = &config.username {
            c = c.with_username(u);
        }
        if let Some(p) = &config.password {
            c = c.with_password(p.expose_secret());
        }
        if let Some(d) = &config.domain {
            c = c.with_domain(d);
        }
        if config.username.is_none() || config.password.is_none() {
            c = c.with_nla(false);
        }
        if let Some(k) = config.keyboard_layout {
            c = c.with_keyboard_layout(k);
        }
        if let Some(gw) = &gateway {
            c = c.with_gateway(rustconn_core::rdp_client::GatewayConfig::always_for_target(
                gw.as_str(),
                config.gateway_port,
                config.gateway_username.clone(),
            ));
        }
        if config.graphics_mode != GraphicsMode::Auto {
            c = c.with_graphics_mode(config.graphics_mode);
        }
        c.mptcp = config.mptcp;
        if config.kerberos_enabled {
            c = c.with_kerberos(true);
            if let Some(url) = config.kdc_proxy_url.as_ref().filter(|u| !u.is_empty()) {
                c = c.with_kdc_proxy_url(url.clone());
            }
            if c.nla_enabled {
                failure::warn_about_kerberos_settings(&c.host, c.username.as_deref(), c.domain.as_deref());
            }
        }
        c.ignore_certificate = config.ignore_certificate;
        if config.force_legacy_graphics {
            c = c.with_graphics_mode(GraphicsMode::Legacy);
        }
        let mut client = RdpClient::new(c);
        client.connect().map_err(|e| EmbeddedRdpError::Connection(format!("IronRDP connection failed: {e}")))?;
        *self.tx.borrow_mut() = client.command_sender();
        self.embedded.set(true);
        self.files.borrow_mut().clear();
        self.offered_files.set(false);
        if !config.show_local_cursor {
            self.screen.set_pointer(Pointer::Hidden);
        }
        // A reconnect keeps the last picture until the new one arrives.
        if self.attempt.get() == 0 {
            self.screen.frame.borrow_mut().resize(width, height);
            self.screen.changed();
        }
        self.poll(client, generation, config);
        Ok(())
    }

    fn poll(self: &Rc<Self>, client: RdpClient, generation: u64, config: &RdpConfig) {
        let weak: Weak<Self> = Rc::downgrade(self);
        let mut client = Some(client);
        let interval = Duration::from_millis(u64::from(config.polling_interval_ms.clamp(4, 100)));
        let show_cursor = config.show_local_cursor;
        let mut graphics = config.assumed_graphics_mode();
        let (mut connected, mut got_frame): (Option<Instant>, bool) = (None, false);
        let (mut active, mut extended) = (false, false);
        glib::timeout_add_local(interval, move || {
            let stop = |c: &mut Option<RdpClient>| {
                if let Some(mut c) = c.take() {
                    c.disconnect();
                }
                glib::ControlFlow::Break
            };
            let Some(i) = weak.upgrade() else { return stop(&mut client) };
            if i.generation.get() != generation || !i.embedded.get() {
                return stop(&mut client);
            }
            let Some(c) = client.as_ref() else { return glib::ControlFlow::Break };
            let mut error: Option<(String, bool)> = None;
            let mut redraw = false;
            while let Some(ev) = c.try_recv_event() {
                active = !matches!(ev, RdpClientEvent::Connected { .. });
                match ev {
                    RdpClientEvent::Connected { width, height } => {
                        extended = false;
                        connected = Some(Instant::now());
                        i.attempt.set(0);
                        i.screen.frame.borrow_mut().resize_keeping_content(width.into(), height.into());
                        i.connected();
                    }
                    RdpClientEvent::Disconnected => {
                        i.drop_client();
                        i.screen.set_pointer(Pointer::Arrow);
                        i.set_state(RdpConnectionState::Disconnected);
                        return stop(&mut client);
                    }
                    RdpClientEvent::Error(m) => {
                        error = Some((m, false));
                        break;
                    }
                    RdpClientEvent::ConnectionLost(m) => {
                        error = Some((m, true));
                        break;
                    }
                    RdpClientEvent::CertificateChanged { host, port, new_fingerprint, old_fingerprint } => {
                        i.drop_client();
                        let m = failure::certificate_changed_dialog_body(&new_fingerprint, &old_fingerprint);
                        if let Some(f) = get(&i.hooks.cert) {
                            f(&host, port, &m);
                        } else {
                            i.fail(&m);
                        }
                        return stop(&mut client);
                    }
                    RdpClientEvent::FrameUpdate { rect: r, data } => {
                        i.screen.frame.borrow_mut().update_region(
                            r.x.into(),
                            r.y.into(),
                            r.width.into(),
                            r.height.into(),
                            &data,
                        );
                        (redraw, got_frame) = (true, i.frame_arrived(got_frame));
                    }
                    RdpClientEvent::FullFrameUpdate { width, height, data } => {
                        let mut f = i.screen.frame.borrow_mut();
                        f.resize_keeping_content(width.into(), height.into());
                        f.update_region(0, 0, width.into(), height.into(), &data);
                        drop(f);
                        (redraw, got_frame) = (true, i.frame_arrived(got_frame));
                    }
                    RdpClientEvent::ResolutionChanged { width, height } => {
                        i.screen.frame.borrow_mut().resize_keeping_content(width.into(), height.into());
                        i.send(RdpClientCommand::RefreshScreen);
                        redraw = true;
                    }
                    RdpClientEvent::CursorDefault if show_cursor => i.screen.set_pointer(Pointer::Arrow),
                    RdpClientEvent::CursorHidden => i.screen.set_pointer(Pointer::Hidden),
                    RdpClientEvent::CursorUpdate { hotspot_x, hotspot_y, width, height, data } => {
                        i.screen.set_pointer_image(width, height, (hotspot_x, hotspot_y), rgba_to_bgra(data));
                    }
                    RdpClientEvent::DisplayControlReady => i.fit_desktop(),
                    RdpClientEvent::DisplayControlUnavailable { width, height, layout_ignored } => {
                        i.resize_by_reconnect(width, height, layout_ignored);
                    }
                    RdpClientEvent::GraphicsModeActive { mode } => graphics = mode,
                    RdpClientEvent::Rtt { rtt_ms } => {
                        let mptcp = i.config.borrow().as_ref().is_some_and(|c| c.mptcp);
                        let tail = if mptcp { " | MPTCP" } else { "" };
                        i.say(format!("RTT: {rtt_ms} ms | {}{tail}", graphics.display_name()), 5);
                    }
                    RdpClientEvent::GfxDecodeFailure { .. } => {
                        error = Some(("gfx pipeline decode failure (server codec incompatible with client)".into(), false));
                        break;
                    }
                    RdpClientEvent::GfxUnsupportedCodec { codec, dropped_frames } => {
                        error = Some((
                            format!("gfx unsupported codec: {codec} ({dropped_frames} surface updates dropped)"),
                            false,
                        ));
                        break;
                    }
                    RdpClientEvent::H264Unavailable { reason } => h264_notice(reason),
                    RdpClientEvent::SharedFolderRejected { name } => {
                        if !i.refused_folders.borrow().contains(&name) {
                            warn_toast(&i18n_f("The server refused the shared folder “{}”", &[&name]));
                            i.refused_folders.borrow_mut().push(name);
                        }
                    }
                    other => i.media_event(other),
                }
            }
            if redraw {
                i.screen.changed();
            }
            if error.is_none() && !got_frame
                && let Some(at) = connected
            {
                match rustconn_core::rdp_client::first_frame_watchdog_action(
                    at.elapsed(),
                    FIRST_FRAME_TIMEOUT,
                    FIRST_FRAME_EXTENSION,
                    active,
                    extended,
                ) {
                    FirstFrameWatchdog::KeepWaiting => {}
                    FirstFrameWatchdog::Extend => extended = true,
                    FirstFrameWatchdog::FallBack => {
                        error = Some((
                            "no-frame-watchdog: server connected but sent no displayable frames".into(),
                            false,
                        ));
                    }
                }
            }
            if let Some((m, lost)) = error {
                i.drop_client();
                if lost {
                    i.connection_lost(&m);
                } else {
                    i.session_error(&m);
                }
                return stop(&mut client);
            }
            glib::ControlFlow::Continue
        });
    }

    fn connected(self: &Rc<Self>) {
        self.set_state(RdpConnectionState::Connected);
        let (view_only, jiggle) = self
            .config
            .borrow()
            .as_ref()
            .map_or((false, None), |c| (c.view_only, c.jiggler_enabled.then_some(c.jiggler_interval_secs)));
        if view_only {
            self.view_only.set(true);
            if let Some(f) = get(&self.hooks.view_only) {
                f(true);
            }
        }
        if let Some(secs) = jiggle.filter(|_| !view_only) {
            let weak = Rc::downgrade(self);
            let flip = Cell::new(false);
            let t = glib::timeout_add_local(Duration::from_secs(secs.clamp(10, 600).into()), move || {
                let Some(i) = weak.upgrade() else { return glib::ControlFlow::Break };
                let f = i.screen.frame.borrow();
                flip.set(!flip.get());
                let x = (f.width / 2) as u16 + u16::from(flip.get());
                i.send(RdpClientCommand::PointerEvent { x, y: (f.height / 2) as u16, buttons: 0 });
                // Scroll Lock twice counts as activity and changes nothing.
                for pressed in [true, false, true, false] {
                    i.send(RdpClientCommand::KeyEvent { scancode: 0x46, pressed, extended: false });
                }
                glib::ControlFlow::Continue
            });
            *self.jiggler.borrow_mut() = Some(t);
        }
    }

    fn frame_arrived(&self, had_one: bool) -> bool {
        if !had_one || self.stale.replace(false) {
            self.banner.borrow_mut().take();
            if let Some(f) = get(&self.hooks.frame) {
                f();
            }
        }
        true
    }

    /// Asks the server for a desktop as large as the tab.
    fn fit_desktop(&self) {
        let Some(cfg) = self.config.borrow().clone() else { return };
        let (w, h, percent) = self.wanted_size(&cfg);
        let old = self.requested.get();
        if w.abs_diff(old.0) <= 4 && h.abs_diff(old.1) <= 4 {
            return;
        }
        self.requested.set((w, h));
        if cfg.resize_needs_reconnect() {
            *self.config.borrow_mut() = Some(cfg.with_resolution(w, h));
            self.ask_reconnect();
            return;
        }
        self.send(RdpClientCommand::SetDesktopSize {
            width: w as u16,
            height: h as u16,
            scale_percent: Some(percent),
        });
    }
    fn resize_by_reconnect(self: &Rc<Self>, w: u16, h: u16, layout_ignored: bool) {
        let cfg = self.config.borrow().clone();
        let Some(next) = cfg.and_then(|c| c.after_display_control_unavailable(w, h, layout_ignored)) else {
            return;
        };
        *self.config.borrow_mut() = Some(next);
        self.send(RdpClientCommand::Disconnect);
        let i = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(500), move || i.ask_reconnect());
    }

    // ---- clipboard and sound ------------------------------------------------

    fn announce_text(&self) {
        self.send(RdpClientCommand::AnnounceClipboardFormats(vec![ClipboardFormatInfo::unicode_text()]));
    }
    fn release_announce_hold(&self) {
        let go = {
            let mut f = self.files.borrow_mut();
            !f.holds_local_announce() && f.take_deferred_announce()
        };
        if go && !self.offered_files.get() {
            self.announce_text();
        }
    }
    fn ask_size(&self, stream_id: u32, file_index: u32) {
        self.send(RdpClientCommand::RequestFileContents {
            stream_id,
            file_index,
            request_size: true,
            offset: 0,
            length: 0,
        });
    }
    fn ask_range(&self, stream_id: u32, file_index: u32, offset: u64) {
        self.send(RdpClientCommand::RequestFileContents {
            stream_id,
            file_index,
            request_size: false,
            offset,
            length: FILE_DOWNLOAD_CHUNK_SIZE,
        });
    }
    fn next_file(&self) {
        let next = self.files.borrow_mut().start_next_download();
        if let Some((s, f)) = next {
            self.ask_size(s, f);
            return;
        }
        let done = {
            let f = self.files.borrow();
            f.all_complete().then(|| (f.saved_count(), f.save_failures() + f.refused_count()))
        };
        if let Some((saved, missing)) = done {
            let text = if missing == 0 {
                i18n_f("Saved {} files", &[&saved.to_string()])
            } else {
                i18n_f("Saved {} files, {} could not be saved", &[&saved.to_string(), &missing.to_string()])
            };
            if missing > 0 {
                crate::toast::show_error_toast_on_active_window(&text);
            }
            self.say(text, 3);
            self.release_announce_hold();
        }
    }
    fn media_event(self: &Rc<Self>, ev: RdpClientEvent) {
        match ev {
            RdpClientEvent::ClipboardText(t) if self.shares_clipboard() => {
                self.files.borrow_mut().drop_deferred_announce();
                *self.announced.borrow_mut() = Some(t.clone());
                *self.remote_text.borrow_mut() = Some(t.clone());
                crate::ui::copy_text(t);
            }
            RdpClientEvent::ClipboardInitiateCopy(f) => self.send(RdpClientCommand::ClipboardCopy(f)),
            RdpClientEvent::ClipboardDataRequest(f) if self.shares_clipboard() && !self.view_only.get() => {
                let i = self.clone();
                crate::ui::read_clipboard(move |text| {
                    let Some(text) = text else { return };
                    let data = if f.id == ClipboardFormatInfo::UNICODE_TEXT {
                        text.encode_utf16().flat_map(u16::to_le_bytes).chain([0, 0]).collect()
                    } else {
                        let mut d = text.into_bytes();
                        d.push(0);
                        d
                    };
                    i.send(RdpClientCommand::ClipboardData { format_id: f.id, data });
                });
            }
            RdpClientEvent::ClipboardPasteRequest(f) => {
                self.send(RdpClientCommand::RequestClipboardData { format_id: f.id });
            }
            RdpClientEvent::ClipboardDataReady { format_id, data } => {
                self.send(RdpClientCommand::ClipboardData { format_id, data });
            }
            RdpClientEvent::ClipboardFileList(files) => {
                let files: Vec<_> = files.into_iter().filter(|f| !f.is_directory()).collect();
                if files.is_empty() {
                    self.files.borrow_mut().withdraw_offer();
                } else {
                    self.files.borrow_mut().set_available_files(files);
                }
                crate::ui::refresh();
            }
            RdpClientEvent::ClipboardFileSize { stream_id, size } => {
                if self.files.borrow_mut().refuse_if_oversized(stream_id, size) {
                    self.next_file();
                    return;
                }
                let file = {
                    let mut f = self.files.borrow_mut();
                    f.update_size(stream_id, size);
                    f.file_index_of(stream_id)
                };
                if let Some(n) = file {
                    self.ask_range(stream_id, n, 0);
                }
            }
            RdpClientEvent::ClipboardFileContents { stream_id, data } => {
                let short = (data.len() as u32) < FILE_DOWNLOAD_CHUNK_SIZE;
                let (outcome, file) = {
                    let mut f = self.files.borrow_mut();
                    (f.append_data(stream_id, &data, short), f.file_index_of(stream_id))
                };
                match outcome {
                    ChunkOutcome::NeedMore { next_offset } => {
                        if let Some(n) = file {
                            self.ask_range(stream_id, n, next_offset);
                        }
                    }
                    ChunkOutcome::TooLarge => self.next_file(),
                    ChunkOutcome::Unknown => {}
                    ChunkOutcome::Complete => {
                        let saved = self.files.borrow_mut().save_download(stream_id);
                        if let Err(e) = saved {
                            tracing::warn!(%e, "could not save a file from the remote clipboard");
                            self.files.borrow_mut().record_save_failure();
                        }
                        self.next_file();
                    }
                }
            }
            RdpClientEvent::ClipboardFileError { stream_id } => {
                self.files.borrow_mut().cancel_download(stream_id);
                self.next_file();
            }
            RdpClientEvent::FileContentsRequested {
                stream_id,
                file_index,
                is_size_request,
                offset,
                requested_size,
            } => {
                self.offered_files.set(false);
                self.release_announce_hold();
                self.send(RdpClientCommand::ProvideFileContents {
                    stream_id,
                    file_index,
                    request_size: is_size_request,
                    offset,
                    length: requested_size,
                });
            }
            RdpClientEvent::AudioFormatChanged(f) => {
                let mut a = self.audio.borrow_mut();
                if let Err(e) = a.get_or_insert_with(crate::audio::RdpAudioPlayer::new).configure(f) {
                    tracing::warn!(?e, "remote sound can't be played");
                }
            }
            RdpClientEvent::AudioData { data, .. } => {
                if let Some(a) = &*self.audio.borrow() {
                    a.queue_data(&data);
                }
            }
            RdpClientEvent::AudioVolume { left, right } => {
                if let Some(a) = &*self.audio.borrow() {
                    a.set_volume(left, right);
                }
            }
            RdpClientEvent::AudioClose => {
                if let Some(a) = &mut *self.audio.borrow_mut() {
                    a.stop();
                }
            }
            RdpClientEvent::MicrophoneOpened { channels, samples_per_sec, packet_size, .. } => {
                self.mic.borrow_mut().take();
                let Some(tx) = self.tx.borrow().clone() else { return };
                match crate::audio::RdpMicrophone::start(channels, samples_per_sec, packet_size, move |p| {
                    let _ = tx.send(RdpClientCommand::MicrophoneData(p));
                }) {
                    Ok(m) => *self.mic.borrow_mut() = Some(m),
                    Err(e) => tracing::warn!(?e, "microphone capture failed to start"),
                }
            }
            RdpClientEvent::MicrophoneClosed => {
                self.mic.borrow_mut().take();
            }
            _ => {}
        }
    }

    // ---- failures -----------------------------------------------------------

    fn connection_lost(self: &Rc<Self>, msg: &str) {
        let auto = self.config.borrow().as_ref().is_some_and(|c| c.auto_reconnect);
        if crate::app::is_shutting_down() {
            self.set_state(RdpConnectionState::Disconnected);
        } else if !auto || !self.schedule_reconnect() {
            self.session_error(msg);
        }
    }
    fn schedule_reconnect(self: &Rc<Self>) -> bool {
        use rustconn_core::rdp_client::{AUTO_RECONNECT_MAX_ATTEMPTS as MAX, auto_reconnect_delay};
        let attempt = self.attempt.get() + 1;
        if attempt > MAX {
            return false;
        }
        self.attempt.set(attempt);
        *self.banner.borrow_mut() = Some(i18n_f(
            "Connection lost. Reconnecting (attempt {} of {})…",
            &[&attempt.to_string(), &MAX.to_string()],
        ));
        if attempt == 1 {
            self.set_state(RdpConnectionState::Disconnected);
        } else {
            self.state.set(RdpConnectionState::Disconnected);
        }
        let (weak, generation) = (Rc::downgrade(self), self.generation.get());
        let t = glib::timeout_add_local_once(auto_reconnect_delay(attempt), move || {
            if let Some(i) = weak.upgrade()
                && i.generation.get() == generation
            {
                i.ask_reconnect();
            }
        });
        if let Some(old) = self.reconnect_timer.borrow_mut().replace(t) {
            old.remove();
        }
        true
    }
    fn session_error(self: &Rc<Self>, msg: &str) {
        use rustconn_core::rdp_client as rdp;
        if crate::app::is_shutting_down() {
            self.set_state(RdpConnectionState::Disconnected);
            return;
        }
        tracing::warn!(error = %msg, "RDP session failed");
        let class = rdp::classify_rdp_failure(msg);
        if self.attempt.get() > 0 {
            if class == rdp::RdpFailureClass::Other && self.schedule_reconnect() {
                return;
            }
            self.attempt.set(0);
            *self.banner.borrow_mut() = None;
        }
        let generation = self.generation.get();
        let Some(cfg) = self.config.borrow().clone() else { return self.fail(msg) };
        let update = |f: &dyn Fn(&mut RdpConfig)| {
            if let Some(c) = &mut *self.config.borrow_mut() {
                f(c);
            }
        };
        if !self.tls_only.get() && rdp::warrants_nla_external_fallback(msg) {
            self.tls_only.set(true);
            update(&|c| {
                c.security_layer = rustconn_core::models::RdpSecurityLayer::Nla;
                c.disable_nla = false;
            });
            self.launch_external(generation, Some(fallback_notice(msg)));
            return;
        }
        if !self.tls_only.get()
            && (rdp::warrants_tls_only_fallback(msg, cfg.server_os) || rdp::warrants_tls_only_stall_fallback(msg))
        {
            self.tls_only.set(true);
            update(&|c| {
                c.security_layer = rustconn_core::models::RdpSecurityLayer::Tls;
                c.color_depth = None;
                fixed_size(c);
            });
            self.launch_external(generation, Some(fallback_notice(msg)));
            return;
        }
        if cfg.password.is_none() && rdp::server_requires_nla(msg) {
            return self.fail(&failure::credentials_required_message());
        }
        if !class.warrants_freerdp_fallback() {
            return self.fail(&failure::parse_ironrdp_error(msg, Some(&cfg)));
        }
        if class == rdp::RdpFailureClass::GraphicsPipeline
            && !self.gfx_retry.replace(true)
            && cfg.graphics_mode == GraphicsMode::Auto
            && !cfg.force_legacy_graphics
        {
            update(&|c| c.force_legacy_graphics = true);
            self.force_legacy_next.set(true);
            let i = self.clone();
            glib::timeout_add_local_once(Duration::from_secs(1), move || i.ask_reconnect());
            return;
        }
        if rdp::is_standard_security_only(msg) {
            update(&fixed_size);
        }
        if class.requires_explicit_consent() {
            self.ask_legacy_consent(generation, Some(fallback_notice(msg)));
        } else {
            self.launch_external(generation, Some(fallback_notice(msg)));
        }
    }
    fn ask_legacy_consent(self: &Rc<Self>, generation: u64, notice: Option<String>) {
        let i = self.clone();
        let decide: LegacySecurityDecision = Box::new(move |ok| {
            if i.generation.get() != generation {
                return;
            }
            if ok {
                i.launch_external(generation, notice);
            } else {
                i.fail(&i18n("Connection cancelled because the server requires legacy RDP security."));
            }
        });
        match get(&self.hooks.legacy) {
            Some(f) => f(decide),
            None => decide(false),
        }
    }

    // ---- FreeRDP in its own window ------------------------------------------

    fn launch_external(self: &Rc<Self>, generation: u64, notice: Option<String>) {
        let Some(config) = self.config.borrow().clone() else { return };
        let handle = SafeFreeRdpLauncher::new().launch_background(config.clone());
        let weak = Rc::downgrade(self);
        let notice = Cell::new(notice);
        glib::timeout_add_local(Duration::from_millis(50), move || {
            let result = match handle.try_recv() {
                Ok(r) => r,
                Err(std::sync::mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if let Some(i) = weak.upgrade() {
                        i.fail(&i18n("The external RDP client could not be started."));
                    }
                    return glib::ControlFlow::Break;
                }
            };
            let current = weak.upgrade().filter(|i| i.generation.get() == generation);
            match (current, result) {
                (Some(i), Ok((child, err, out))) => {
                    *i.process.borrow_mut() = Some(child);
                    i.set_state(RdpConnectionState::Connecting);
                    if let Some(n) = notice.take() {
                        i.report_fallback(&n);
                    }
                    i.watch_external(generation, &config, err, out);
                }
                (Some(i), Err(e)) => {
                    let detail = e.to_string();
                    let missing = detail.contains("not found") || detail.contains("No such file");
                    let m = match e {
                        EmbeddedRdpError::NoSupportedFreeRdp(v) => {
                            failure::warn_unsupported_freerdp(v);
                            failure::no_supported_freerdp_message()
                        }
                        _ if missing => failure::no_supported_freerdp_message(),
                        _ => i18n_f("Failed to start FreeRDP: {}", &[&detail]),
                    };
                    i.fail(&m);
                }
                (None, Ok((mut child, _, _))) => {
                    std::thread::spawn(move || {
                        let _ = child.kill();
                        child.wait()
                    });
                }
                (None, Err(_)) => {}
            }
            glib::ControlFlow::Break
        });
    }
    fn watch_external(self: &Rc<Self>, generation: u64, c: &RdpConfig, err: StderrLines, out: StdoutLines) {
        const EXIT_POLLS: u32 = 6;
        const CERT_POLLS: u32 = 60;
        let (weak, host, port) = (Rc::downgrade(self), c.host.clone(), c.port);
        let mut polls = 0;
        glib::timeout_add_local(Duration::from_millis(500), move || {
            let Some(i) = weak.upgrade().filter(|i| i.generation.get() == generation) else {
                return glib::ControlFlow::Break;
            };
            polls += 1;
            let text = |l: &std::sync::Mutex<Vec<String>>| {
                l.lock().unwrap_or_else(std::sync::PoisonError::into_inner).join(" ")
            };
            let report = |f: FreerdpFailure| match f {
                FreerdpFailure::CertificateMismatch(m) => match get(&i.hooks.cert) {
                    Some(f) => f(&host, port, &m),
                    None => i.fail(&m),
                },
                FreerdpFailure::Error(m) => i.fail(&m),
            };
            if polls <= CERT_POLLS && failure::reports_changed_certificate(&text(&out)) {
                i.kill_process();
                report(FreerdpFailure::CertificateMismatch(failure::certificate_changed_message(&out)));
                return glib::ControlFlow::Break;
            }
            let status = match i.process.borrow_mut().as_mut() {
                Some(c) => c.try_wait().ok().flatten(),
                None => return glib::ControlFlow::Break,
            };
            let Some(status) = status else {
                if polls > EXIT_POLLS {
                    if i.state.get() == RdpConnectionState::Connecting {
                        i.set_state(RdpConnectionState::Connected);
                    }
                    let gone = |s: &str| {
                        s.contains("Network disconnect") || s.contains("ERRCONNECT_CONNECT_CANCELLED")
                    };
                    if gone(&text(&err)) || gone(&text(&out)) {
                        i.kill_process();
                        i.set_state(RdpConnectionState::Disconnected);
                        return glib::ControlFlow::Break;
                    }
                }
                return glib::ControlFlow::Continue;
            };
            i.process.borrow_mut().take();
            if polls > EXIT_POLLS || status.success() {
                i.set_state(RdpConnectionState::Disconnected);
            } else {
                report(failure::classify_freerdp_failure(&err, &out, &status.to_string()));
            }
            glib::ControlFlow::Break
        });
    }
}

fn fixed_size(c: &mut RdpConfig) {
    c.external_display_mode = rustconn_core::models::RdpDisplayMode::Custom;
    c.external_resolution = Some(rustconn_core::models::Resolution::new(1280, 800));
    c.dynamic_resolution = false;
    c.smart_sizing = true;
}

fn fallback_notice(reason: &str) -> String {
    if rustconn_core::rdp_client::is_license_exchange_failure(reason) {
        i18n("Using external RDP client (server requires RDS licensing)")
    } else {
        i18n("Using external RDP client (server incompatible)")
    }
}

/// The client delivers cursor images as straight RGBA; GPUI wants BGRA with
/// the colors already multiplied.
fn rgba_to_bgra(mut data: Vec<u8>) -> Vec<u8> {
    for p in data.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    data
}

fn h264_notice(reason: rustconn_core::rdp_client::graphics::H264UnavailableReason) {
    use rustconn_core::rdp_client::graphics::H264UnavailableReason as R;
    let m = match reason {
        R::RejectedNonCisco => i18n(
            "H.264 is off — the installed OpenH264 isn't a Cisco build. Open Settings → Connection → Media Codecs to download it.",
        ),
        R::NotFound => i18n(
            "H.264 is off — no OpenH264 codec is installed. Open Settings → Connection → Media Codecs to download it.",
        ),
        R::LoadFailed => i18n(
            "H.264 is off — the OpenH264 codec could not be loaded. Open Settings → Connection → Media Codecs to re-download it.",
        ),
    };
    crate::toast::show_warning_toast_with_action_on_active_window(&m, &i18n("Open Settings"), "win.settings");
}
