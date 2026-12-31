//! VNC sessions, drawn in a tab or handed to an external viewer.
use std::cell::{Cell, RefCell};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

use rustconn_core::models::{VncClientMode, VncConfig, VncDesktopSize};
use rustconn_core::protocol::{HostInfo, VncPasswordFile, VncProtocol, install_plan};
use rustconn_core::vnc_client::{
    VncClient, VncClientCommand, VncClientConfig, VncClientEvent, VncCommandSender, VncTransport,
};
use thiserror::Error;

use crate::glib;
use crate::i18n::{i18n, i18n_f};
use crate::screen::{Pointer, Screen, keysym};

/// Session state machine for tracking connection lifecycle
///
/// This enum represents the possible states of a remote session.
/// State transitions follow a defined pattern:
/// - Disconnected → Connecting → (Authenticating →)? Connected
/// - Any state → Disconnected or Error
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SessionState {
    /// Not connected to any remote host
    #[default]
    Disconnected,

    /// Connection attempt in progress
    Connecting,

    /// Waiting for authentication credentials
    Authenticating,

    /// Successfully connected and displaying remote content
    Connected,

    /// Connection failed with an error
    Error(SessionError),
}

impl SessionState {
    /// Returns whether the session is in a connected state
    #[must_use]
    pub fn is_connected(&self) -> bool {
        matches!(self, Self::Connected)
    }

    /// Returns whether the session is in a connecting state
    #[must_use]
    pub fn is_connecting(&self) -> bool {
        matches!(self, Self::Connecting)
    }

    /// Returns whether the session is in an authenticating state
    #[must_use]
    pub fn is_authenticating(&self) -> bool {
        matches!(self, Self::Authenticating)
    }

    /// Returns whether the session is disconnected
    #[must_use]
    pub fn is_disconnected(&self) -> bool {
        matches!(self, Self::Disconnected)
    }

    /// Returns whether the session is in an error state
    #[must_use]
    pub fn is_error(&self) -> bool {
        matches!(self, Self::Error(_))
    }

    /// Checks if a transition to the target state is valid
    ///
    /// Valid transitions:
    /// - Disconnected → Connecting
    /// - Connecting → Authenticating, Connected, Disconnected, Error
    /// - Authenticating → Connected, Disconnected, Error
    /// - Connected → Disconnected, Error
    /// - Error → Disconnected, Connecting
    #[must_use]
    pub fn can_transition_to(&self, target: &Self) -> bool {
        match (self, target) {
            // From Disconnected
            (Self::Disconnected, Self::Connecting) => true,
            (Self::Disconnected, Self::Disconnected) => true,

            // From Connecting
            (Self::Connecting, Self::Authenticating) => true,
            (Self::Connecting, Self::Connected) => true,
            (Self::Connecting, Self::Disconnected) => true,
            (Self::Connecting, Self::Error(_)) => true,

            // From Authenticating
            (Self::Authenticating, Self::Connected) => true,
            (Self::Authenticating, Self::Disconnected) => true,
            (Self::Authenticating, Self::Error(_)) => true,

            // From Connected
            (Self::Connected, Self::Disconnected) => true,
            (Self::Connected, Self::Error(_)) => true,

            // From Error - can retry or disconnect
            (Self::Error(_), Self::Disconnected) => true,
            (Self::Error(_), Self::Connecting) => true,

            // All other transitions are invalid
            _ => false,
        }
    }
}

impl std::fmt::Display for SessionState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Disconnected => write!(f, "Disconnected"),
            Self::Connecting => write!(f, "Connecting"),
            Self::Authenticating => write!(f, "Authenticating"),
            Self::Connected => write!(f, "Connected"),
            Self::Error(err) => write!(f, "Error: {err}"),
        }
    }
}

/// Session error types for connection failures
///
/// These errors represent the various failure modes that can occur
/// during session establishment and maintenance.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SessionError {
    /// Connection to remote host failed
    #[error("Connection failed: {0}")]
    ConnectionFailed(String),

    /// Authentication with remote host failed
    #[error("Authentication failed: {0}")]
    AuthenticationFailed(String),

    /// Session was disconnected unexpectedly
    #[error("Disconnected: {0}")]
    Disconnected(String),

    /// Protocol-specific error occurred
    #[error("Protocol error: {0}")]
    ProtocolError(String),

    /// Widget creation or initialization failed
    #[error("Widget error: {0}")]
    WidgetError(String),
}

impl SessionError {
    /// Creates a connection failed error
    #[must_use]
    pub fn connection_failed(msg: impl Into<String>) -> Self {
        Self::ConnectionFailed(msg.into())
    }

    /// Creates an authentication failed error
    #[must_use]
    pub fn authentication_failed(msg: impl Into<String>) -> Self {
        Self::AuthenticationFailed(msg.into())
    }

    /// Creates a disconnected error
    #[must_use]
    pub fn disconnected(msg: impl Into<String>) -> Self {
        Self::Disconnected(msg.into())
    }

    /// Creates a protocol error
    #[must_use]
    pub fn protocol_error(msg: impl Into<String>) -> Self {
        Self::ProtocolError(msg.into())
    }

    /// Creates a widget error
    #[must_use]
    pub fn widget_error(msg: impl Into<String>) -> Self {
        Self::WidgetError(msg.into())
    }
}

/// Registry id of the viewers `resolve_vnc_viewer` picks from.
const VNC_VIEWER_COMPONENT: &str = "vnc-viewer";

/// What a session that has no external VNC viewer to fall back to tells the
/// user, in the interface language.
///
/// The advice is the component registry's install plan for `host`: the command
/// for its package manager, or the plan's note where there is none (macOS, an
/// unknown distribution, a sandbox, a RHEL-family host).
fn missing_viewer_message(host: HostInfo) -> String {
    let Some(plan) = install_plan(VNC_VIEWER_COMPONENT, &host) else {
        return i18n("No VNC viewer found. Install TigerVNC or Remmina.");
    };
    let commands: Vec<&str> = plan
        .commands
        .iter()
        .map(|command| command.command)
        .collect();
    if commands.is_empty() {
        let note = plan.note.as_deref().map(i18n).unwrap_or_default();
        i18n_f("No VNC viewer found. {}", &[&note])
    } else {
        i18n_f(
            "No VNC viewer found. Install one with: {}",
            &[&commands.join("; ")],
        )
    }
}

type Hook<F> = RefCell<Option<Rc<F>>>;

pub struct Inner {
    pub screen: Screen,
    state: RefCell<SessionState>,
    last: RefCell<Option<(String, u16, Option<String>, VncConfig, VncTransport)>>,
    generation: Cell<u64>,
    tx: RefCell<Option<VncCommandSender>>,
    pub view_only: Cell<bool>,
    toolbar_enabled: Cell<bool>,
    external: Cell<bool>,
    process: RefCell<Option<Child>>,
    password_file: RefCell<Option<VncPasswordFile>>,
    remote_text: RefCell<Option<String>>,
    announced: RefCell<Option<String>>,
    requested: Cell<(u16, u16)>,
    resize_timer: RefCell<Option<glib::SourceId>>,
    on_state: Hook<dyn Fn(SessionState)>,
    on_reconnect: Hook<dyn Fn()>,
    on_view_only: Hook<dyn Fn(bool)>,
    on_frame: Hook<dyn Fn()>,
    on_connecting: Hook<dyn Fn(bool)>,
}

pub struct VncSessionWidget(pub Rc<Inner>);

impl Default for VncSessionWidget {
    fn default() -> Self {
        Self::new()
    }
}

impl VncSessionWidget {
    pub fn new() -> Self {
        Self(Rc::new(Inner {
            screen: Screen::default(),
            state: RefCell::default(),
            last: RefCell::default(),
            generation: Cell::new(0),
            tx: RefCell::default(),
            view_only: Cell::new(false),
            toolbar_enabled: Cell::new(true),
            external: Cell::new(false),
            process: RefCell::default(),
            password_file: RefCell::default(),
            remote_text: RefCell::default(),
            announced: RefCell::default(),
            requested: Cell::new((0, 0)),
            resize_timer: RefCell::default(),
            on_state: RefCell::default(),
            on_reconnect: RefCell::default(),
            on_view_only: RefCell::default(),
            on_frame: RefCell::default(),
            on_connecting: RefCell::default(),
        }))
    }
    pub const fn widget(&self) -> crate::gtk4::Widget {
        crate::gtk4::Widget
    }
    pub fn drawing_area(&self) -> &Screen {
        &self.0.screen
    }
    pub fn state(&self) -> SessionState {
        self.0.state.borrow().clone()
    }
    pub fn is_external(&self) -> bool {
        self.0.external.get()
    }
    pub fn toolbar_enabled(&self) -> bool {
        self.0.toolbar_enabled.get()
    }
    pub fn host(&self) -> String {
        self.0.last.borrow().as_ref().map(|l| l.0.clone()).unwrap_or_default()
    }
    pub fn connect_state_changed(&self, f: impl Fn(SessionState) + 'static) {
        *self.0.on_state.borrow_mut() = Some(Rc::new(f));
    }
    pub fn connect_reconnect(&self, f: impl Fn() + 'static) {
        *self.0.on_reconnect.borrow_mut() = Some(Rc::new(f));
    }
    pub fn connect_view_only_changed(&self, f: impl Fn(bool) + 'static) {
        *self.0.on_view_only.borrow_mut() = Some(Rc::new(f));
    }
    pub fn connect_frame_arrived(&self, f: impl Fn() + 'static) {
        *self.0.on_frame.borrow_mut() = Some(Rc::new(f));
    }
    pub fn connect_connecting_changed(&self, f: impl Fn(bool) + 'static) {
        *self.0.on_connecting.borrow_mut() = Some(Rc::new(f));
    }

    pub fn connect_with_config(
        &self,
        host: &str,
        port: u16,
        password: Option<&str>,
        config: &VncConfig,
        transport: VncTransport,
    ) -> Result<(), SessionError> {
        let current = self.state();
        if !current.can_transition_to(&SessionState::Connecting) {
            return Err(SessionError::connection_failed(format!("Cannot connect from state: {current}")));
        }
        let i = &self.0;
        *i.last.borrow_mut() =
            Some((host.into(), port, password.map(str::to_string), config.clone(), transport));
        i.toolbar_enabled.set(!config.hide_floating_toolbar);
        i.set_state(SessionState::Connecting);
        if config.client_mode == VncClientMode::External {
            return i.connect_external(host, port, password, config);
        }
        match i.connect_embedded(host, port, password, config, transport) {
            Ok(()) => Ok(()),
            Err(e) => {
                tracing::warn!(%e, "built-in VNC client failed to start; trying an external viewer");
                i.connect_external(host, port, password, config)
            }
        }
    }
    pub fn reconnect(&self) -> Result<(), SessionError> {
        let last = self.0.last.borrow().clone();
        let Some((host, port, password, config, transport)) = last else {
            return Err(SessionError::connection_failed("No previous configuration to reconnect"));
        };
        if !self.state().can_transition_to(&SessionState::Connecting) {
            self.0.stop();
        }
        self.connect_with_config(&host, port, password.as_deref(), &config, transport)
    }
    pub fn request_reconnect(&self) {
        let f = self.0.on_reconnect.borrow().clone();
        if let Some(f) = f {
            f();
        }
    }
    pub fn disconnect(&self) {
        self.0.stop();
        self.0.set_state(SessionState::Disconnected);
    }

    pub fn accepts_input(&self) -> bool {
        !self.0.external.get() && self.0.state.borrow().is_connected() && !self.0.view_only.get()
    }
    pub fn set_view_only(&self, on: bool) {
        if self.0.view_only.replace(on) != on {
            let f = self.0.on_view_only.borrow().clone();
            if let Some(f) = f {
                f(on);
            }
            crate::ui::refresh();
        }
    }
    pub fn key(&self, key: &str, typed: Option<&str>, pressed: bool) {
        if self.accepts_input()
            && let Some(keysym) = keysym(key, typed)
        {
            self.0.send(VncClientCommand::KeyEvent { keysym, pressed });
        }
    }
    pub fn release_keys(&self) {
        for k in ["shift", "control", "alt", "platform"] {
            self.key(k, None, false);
        }
    }
    pub fn pointer_moved(&self, x: f64, y: f64) {
        self.0.screen.pointer_at.set((x, y));
        self.send_pointer(x, y);
    }
    fn send_pointer(&self, x: f64, y: f64) {
        if self.accepts_input() {
            let (x, y) = self.0.screen.to_remote(x, y);
            self.0.send(VncClientCommand::PointerEvent { x, y, buttons: self.0.screen.buttons.get() });
        }
    }
    pub fn button(&self, x: f64, y: f64, button: u32, pressed: bool) {
        let mask = match button {
            1 => 1,
            2 => 2,
            3 => 4,
            _ => return,
        };
        let b = &self.0.screen.buttons;
        b.set(if pressed { b.get() | mask } else { b.get() & !mask });
        self.send_pointer(x, y);
    }
    /// The wheel is buttons 4 to 7 in VNC: each notch is a press and release.
    pub fn wheel(&self, dx: f64, dy: f64) {
        let (x, y) = self.0.screen.pointer_at.get();
        let b = &self.0.screen.buttons;
        for (amount, up, down) in [(dy, 8, 16), (dx, 32, 64)] {
            let mask = if amount > 0.0 { up } else { down };
            for _ in 0..(amount.abs().round() as usize).min(10) {
                b.set(b.get() | mask);
                self.send_pointer(x, y);
                b.set(b.get() & !mask);
                self.send_pointer(x, y);
            }
        }
    }
    pub fn send_ctrl_alt_del(&self) {
        if self.accepts_input() {
            self.0.send(VncClientCommand::SendCtrlAltDel);
        }
    }
    pub fn type_text(&self, text: &str) {
        if self.accepts_input() && !text.is_empty() {
            self.0.send(VncClientCommand::TypeText(text.to_string()));
        }
    }
    fn shares_clipboard(&self) -> bool {
        self.0.last.borrow().as_ref().is_some_and(|l| l.3.clipboard_enabled)
    }
    pub fn copy_remote_clipboard(&self) {
        if let Some(t) = self.0.remote_text.borrow().clone() {
            *self.0.announced.borrow_mut() = Some(t.clone());
            crate::ui::copy_text(t);
        }
    }
    pub fn paste_local_clipboard(&self) {
        if !self.accepts_input() {
            return;
        }
        let i = self.0.clone();
        crate::ui::read_clipboard(move |t| {
            if let Some(t) = t.filter(|t| !t.is_empty()) {
                i.send(VncClientCommand::ClipboardText(t.clone()));
                i.send(VncClientCommand::TypeText(t));
            }
        });
    }
    /// Passes new local clipboard text on while the session has the focus.
    pub fn local_clipboard(&self, text: Option<String>) {
        let Some(t) = text else { return };
        if self.accepts_input() && self.shares_clipboard() && self.0.announced.borrow().as_ref() != Some(&t) {
            *self.0.announced.borrow_mut() = Some(t.clone());
            self.0.send(VncClientCommand::ClipboardText(t));
        }
    }
    pub fn resized(&self) {
        let weak = Rc::downgrade(&self.0);
        let t = glib::timeout_add_local_once(Duration::from_millis(400), move || {
            if let Some(i) = weak.upgrade() {
                i.fit_desktop(false);
            }
        });
        if let Some(old) = self.0.resize_timer.borrow_mut().replace(t) {
            old.remove();
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Inner {
    fn send(&self, c: VncClientCommand) -> bool {
        self.tx.borrow().as_ref().is_some_and(|tx| tx.try_send(c).is_ok())
    }
    fn set_state(&self, s: SessionState) {
        *self.state.borrow_mut() = s.clone();
        let f = self.on_connecting.borrow().clone();
        if let Some(f) = f {
            f(s.is_connecting());
        }
        let f = self.on_state.borrow().clone();
        if let Some(f) = f {
            f(s);
        }
        crate::ui::refresh();
    }
    fn stop(&self) {
        self.generation.set(self.generation.get() + 1);
        self.send(VncClientCommand::Disconnect);
        self.tx.borrow_mut().take();
        if let Some(mut c) = self.process.borrow_mut().take() {
            let _ = c.kill();
            std::thread::spawn(move || c.wait());
        }
        self.password_file.borrow_mut().take();
        self.external.set(false);
    }

    fn connect_embedded(
        self: &Rc<Self>,
        host: &str,
        port: u16,
        password: Option<&str>,
        config: &VncConfig,
        transport: VncTransport,
    ) -> Result<(), String> {
        let mut c = VncClientConfig::new(host)
            .with_port(port)
            .with_shared(true)
            .with_view_only(config.view_only);
        if let Some(p) = password {
            c = c.with_password(p);
        }
        c.mptcp = config.mptcp;
        c.transport = transport;
        if let Some(name) = config.encoding.as_deref() {
            c.prefer_encoding(name);
        }
        let mut client = VncClient::new(c);
        client.connect().map_err(|e| e.to_string())?;
        *self.tx.borrow_mut() = client.command_sender();
        self.view_only.set(config.view_only);
        self.screen.scale.set(config.scale_override.resolved_scale(self.screen.fractional_scale()));
        self.screen.set_pointer(if config.show_local_cursor { Pointer::Arrow } else { Pointer::Hidden });
        self.requested.set((0, 0));
        self.generation.set(self.generation.get() + 1);
        self.poll(client, self.generation.get(), (host.to_string(), port, password.map(str::to_string), config.clone()));
        Ok(())
    }

    fn poll(
        self: &Rc<Self>,
        client: VncClient,
        generation: u64,
        fallback: (String, u16, Option<String>, VncConfig),
    ) {
        let weak = Rc::downgrade(self);
        let mut client = Some(client);
        glib::timeout_add_local(Duration::from_millis(16), move || {
            let stop = |c: &mut Option<VncClient>| {
                if let Some(mut c) = c.take() {
                    c.disconnect();
                }
                glib::ControlFlow::Break
            };
            let Some(i) = weak.upgrade().filter(|i| i.generation.get() == generation) else {
                return stop(&mut client);
            };
            let Some(c) = client.as_ref() else { return glib::ControlFlow::Break };
            let mut redraw = false;
            while let Some(ev) = c.try_recv_event() {
                match ev {
                    VncClientEvent::Connected => {
                        i.set_state(SessionState::Connected);
                        i.fit_desktop(true);
                    }
                    VncClientEvent::Disconnected => {
                        i.set_state(SessionState::Disconnected);
                        return stop(&mut client);
                    }
                    VncClientEvent::ResolutionChanged { width, height } => {
                        let old = {
                            let mut f = i.screen.frame.borrow_mut();
                            let old = (f.width, f.height);
                            f.resize_keeping_content(width, height);
                            old
                        };
                        if old != (width, height) {
                            i.send(VncClientCommand::RefreshScreen);
                        }
                        redraw = true;
                    }
                    VncClientEvent::FrameUpdate { rect: r, data } => {
                        let f = i.on_frame.borrow().clone();
                        if let Some(f) = f {
                            f();
                        }
                        i.screen.frame.borrow_mut().update_region(
                            r.x.into(),
                            r.y.into(),
                            r.width.into(),
                            r.height.into(),
                            &data,
                        );
                        redraw = true;
                    }
                    VncClientEvent::CopyRect { dst, src } => {
                        i.screen.frame.borrow_mut().copy_rect(
                            (src.x.into(), src.y.into()),
                            (dst.x.into(), dst.y.into()),
                            src.width.into(),
                            src.height.into(),
                        );
                        redraw = true;
                    }
                    VncClientEvent::CursorUpdate { rect: r, data } => {
                        i.screen.set_pointer_image(r.width, r.height, (r.x, r.y), data);
                    }
                    VncClientEvent::ClipboardText(t) if !t.is_empty() => {
                        *i.announced.borrow_mut() = Some(t.clone());
                        *i.remote_text.borrow_mut() = Some(t.clone());
                        crate::ui::copy_text(t);
                    }
                    VncClientEvent::Error(m) => {
                        i.tx.borrow_mut().take();
                        i.failed(&m, &fallback);
                        return stop(&mut client);
                    }
                    _ => {}
                }
            }
            if redraw {
                i.screen.changed();
            }
            glib::ControlFlow::Continue
        });
    }
    fn failed(self: &Rc<Self>, m: &str, f: &(String, u16, Option<String>, VncConfig)) {
        if m.contains("unexpected end of file") || m.contains("already closed") {
            self.set_state(SessionState::Disconnected);
            return;
        }
        let unsupported = ["Unsupported security type", "Unknown VNC security type", "unknown security type"];
        if unsupported.iter().any(|u| m.contains(u)) {
            let has_viewer =
                rustconn_core::protocol::resolve_vnc_viewer(f.3.vnc_viewer_override.as_deref()).is_some();
            if has_viewer && self.connect_external(&f.0, f.1, f.2.as_deref(), &f.3).is_ok() {
                crate::toast::show_info_toast_on_active_window(&i18n(
                    "Using external viewer (unsupported encryption)",
                ));
                return;
            }
            self.set_state(SessionState::Error(SessionError::connection_failed(i18n(
                "VNC encryption not supported. Install TigerVNC and enable 'Accept Certificate'.",
            ))));
            return;
        }
        self.set_state(SessionState::Error(SessionError::connection_failed(m)));
    }
    fn fit_desktop(&self, on_connect: bool) {
        use rustconn_core::display_geometry::vnc_desktop_request;
        let Some(cfg) = self.last.borrow().as_ref().map(|l| l.3.clone()) else { return };
        let want = match cfg.desktop_size {
            VncDesktopSize::Server => None,
            VncDesktopSize::Fixed => cfg
                .resolution
                .as_ref()
                .filter(|_| on_connect)
                .map(|r| vnc_desktop_request(r.width, r.height, 1.0)),
            VncDesktopSize::FitWindow => {
                let (w, h) = self.screen.area();
                let scale = cfg.scale_override.resolved_scale(self.screen.fractional_scale());
                (w >= 1.0 && h >= 1.0).then(|| vnc_desktop_request(w as u32, h as u32, scale))
            }
        };
        if let Some((width, height)) = want
            && self.requested.get() != (width, height)
            && self.send(VncClientCommand::SetDesktopSize { width, height })
        {
            self.requested.set((width, height));
        }
    }
    fn connect_external(
        &self,
        host: &str,
        port: u16,
        password: Option<&str>,
        config: &VncConfig,
    ) -> Result<(), SessionError> {
        let fail = |m: String| {
            self.set_state(SessionState::Disconnected);
            Err(SessionError::connection_failed(m))
        };
        let Some(viewer) =
            rustconn_core::protocol::resolve_vnc_viewer(config.vnc_viewer_override.as_deref())
        else {
            let m = missing_viewer_message(HostInfo::detect());
            crate::toast::show_error_toast_on_active_window(&m);
            return fail(m);
        };
        let secret = password.map(|p| secrecy::SecretString::from(p.to_owned()));
        let file = VncPasswordFile::for_viewer(&viewer, secret.as_ref());
        let (program, args) = VncProtocol::build_external_viewer_command(
            &viewer,
            host,
            port,
            config,
            file.as_ref().map(VncPasswordFile::path),
        );
        match Command::new(&program).args(&args).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            Ok(child) => {
                *self.process.borrow_mut() = Some(child);
                *self.password_file.borrow_mut() = file;
                self.external.set(true);
                self.set_state(SessionState::Connected);
                Ok(())
            }
            Err(e) => fail(format!("Failed to start VNC viewer '{viewer}': {e}")),
        }
    }
}
