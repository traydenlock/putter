//! System tray icon implementation
//!
//! This module provides tray icon support using the StatusNotifierItem D-Bus protocol
//! via the ksni crate, which is the standard for system tray icons on modern Linux
//! desktops (GNOME, KDE, etc.) and works with Wayland.
//!
//! # Icon Rendering
//!
//! The tray icon is rendered from SVG to ARGB32 pixmap format using resvg.
//! This ensures compatibility with all StatusNotifierItem implementations
//! including GNOME's AppIndicator extension.
//!
//! # System Requirements
//!
//! This feature requires the `libdbus-1-dev` package to be installed:
//! - Ubuntu/Debian: `sudo apt install libdbus-1-dev pkg-config`
//! - Fedora: `sudo dnf install dbus-devel pkgconf-pkg-config`
//!
//! # Feature Flag
//!
//! The tray icon feature is enabled by default but can be disabled by building
//! with `--no-default-features` if the D-Bus dependency is not available.

use std::sync::{Arc, Mutex};

#[cfg(not(target_os = "linux"))]
use crate::gettextrs::gettext;
#[cfg(target_os = "linux")]
use gettextrs::gettext;
use uuid::Uuid;

/// Messages sent from the tray icon to the main application
#[derive(Debug, Clone)]
pub enum TrayMessage {
    /// Show the main window and bring it to the front
    ShowWindow,
    /// A click on the icon: hide the window if it is the active one, show and
    /// raise it otherwise
    ToggleWindow,
    /// Connect to a specific connection by ID
    Connect(Uuid),
    /// Open quick connect dialog
    QuickConnect,
    /// Open local shell
    LocalShell,
    /// Quit the application
    Quit,
}

/// Tray icon state
#[derive(Debug, Clone, Default)]
pub struct TrayState {
    /// Number of active sessions
    pub active_sessions: u32,
    /// Favorite (pinned) connections (id, name), ordered by `pin_order`.
    pub favorites: Vec<(Uuid, String)>,
    /// Recent connections (id, name)
    pub recent_connections: Vec<(Uuid, String)>,
}

/// The tray tooltip's line about sessions. The count lives here and not in the
/// menu: a menu holds commands.
fn sessions_description(active_sessions: u32) -> String {
    if active_sessions > 0 {
        rustconn_core::placeholders::fill(
            &gettext("{} active session(s)"),
            &[&active_sessions.to_string()],
        )
    } else {
        gettext("No active sessions")
    }
}

/// Latest XDG activation token the desktop handed to a tray click (KDE does,
/// GNOME's AppIndicator does not). Consumed by [`present_activated`].
static ACTIVATION_TOKEN: Mutex<Option<String>> = Mutex::new(None);

fn take_activation_token() -> Option<String> {
    match ACTIVATION_TOKEN.lock() {
        Ok(mut t) => t.take(),
        Err(e) => e.into_inner().take(),
    }
}

/// Embedded SVG icon data (tray-specific variant with cream halo for
/// visibility on dark KDE/Plasma panels — see issue #157).
const ICON_SVG: &[u8] = include_bytes!("../assets/icons/tray.svg");

/// The icon as straight RGBA, and its width.
fn render_svg_rgba(size: u32) -> Option<(Vec<u8>, u32)> {
    let tree = resvg::usvg::Tree::from_data(
        ICON_SVG,
        &resvg::usvg::Options::default(),
        &resvg::usvg::Resolvers::default(),
    )
    .ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size)?;
    let svg_size = tree.size();
    let scale = (size as f32 / svg_size.width()).min(size as f32 / svg_size.height());
    let transform = resvg::tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let rgba = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    Some((rgba, size))
}

#[cfg(not(target_os = "linux"))]
#[path = "tray_native.rs"]
mod tray_impl;

#[cfg(target_os = "linux")]
mod tray_impl {
    use std::sync::mpsc;

    use ksni::blocking::{Handle, TrayMethods};
    use ksni::menu::StandardItem;
    use ksni::{Icon, MenuItem, Tray};

    use super::*;

    /// Render SVG to ARGB32 pixmap for tray icon
    /// Returns `Vec<Icon>` with rendered icon at specified size
    pub fn render_svg_to_pixmap(size: u32) -> Vec<Icon> {
        let Some((rgba_data, _)) = render_svg_rgba(size) else { return Vec::new() };
        let (rgba_pixels, _rest) = rgba_data.as_chunks::<4>();
        let argb_data: Vec<u8> = rgba_pixels
            .iter()
            .flat_map(|rgba| [rgba[3], rgba[0], rgba[1], rgba[2]])
            .collect();
        vec![Icon {
            width: size as i32,
            height: size as i32,
            data: argb_data,
        }]
    }

    /// Sends `msg` to the GTK main loop together with the click's activation token.
    ///
    /// ksni 0.4 waits up to 20 ms (its default) for a token that arrives after
    /// the click before it calls back; GNOME never sends one.
    fn forward(
        sender: &async_channel::Sender<TrayMessage>,
        msg: TrayMessage,
        token: Option<String>,
    ) {
        match ACTIVATION_TOKEN.lock() {
            Ok(mut t) => *t = token,
            Err(e) => *e.into_inner() = token,
        }
        let _ = sender.try_send(msg);
    }

    /// RustConn tray icon implementation
    pub struct PutterTray {
        pub state: Arc<Mutex<TrayState>>,
        /// Unbounded channel to the GTK main loop; `try_send` never blocks
        /// the ksni D-Bus thread and wakes the main loop only on real events.
        pub sender: async_channel::Sender<TrayMessage>,
        pub icon_pixmap: Vec<Icon>,
    }

    impl Tray for PutterTray {
        fn icon_name(&self) -> String {
            String::new()
        }
        fn icon_theme_path(&self) -> String {
            String::new()
        }
        fn icon_pixmap(&self) -> Vec<Icon> {
            self.icon_pixmap.clone()
        }
        fn title(&self) -> String {
            "Putter".to_string()
        }
        fn tool_tip(&self) -> ksni::ToolTip {
            let state = match self.state.lock() {
                Ok(s) => s,
                Err(e) => e.into_inner(),
            };
            let description = sessions_description(state.active_sessions);
            ksni::ToolTip {
                icon_name: String::new(),
                icon_pixmap: Vec::new(),
                title: "Putter".to_string(),
                description,
            }
        }
        fn id(&self) -> String {
            "dev.putter.Putter".to_string()
        }
        fn activate(&mut self, _x: i32, _y: i32, xdg_token: Option<String>) {
            forward(&self.sender, TrayMessage::ToggleWindow, xdg_token);
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            // Read state — lock is held briefly just to clone data.
            let (favorites, recent_connections) = {
                let state = match self.state.lock() {
                    Ok(s) => s,
                    Err(e) => e.into_inner(),
                };
                (state.favorites.clone(), state.recent_connections.clone())
            };

            // Three groups, separated only between them: the window, what to
            // connect to, and Quit. A separator never follows a submenu or
            // another separator; the session count is in the tooltip, since a
            // menu holds commands and a disabled entry reads as one that is
            // unavailable.
            let mut items: Vec<MenuItem<Self>> = Vec::new();

            // Always "show": it raises a window that is behind others too, which
            // is what reaching for the tray icon usually means. Hiding stays on
            // the icon itself, for a window that is in front.
            items.push(MenuItem::Standard(StandardItem {
                label: gettext("Show Window"),
                activate: Box::new(|tray: &mut Self, token: Option<String>| {
                    forward(&tray.sender, TrayMessage::ShowWindow, token);
                }),
                ..Default::default()
            }));
            items.push(MenuItem::Separator);

            // Favorites first: they are the user's own explicit shortlist, so
            // they rank above the automatic "recent" heuristic. Shown only when
            // the user has pinned something, exactly like Recent Connections.
            if !favorites.is_empty() {
                let favorite_items: Vec<MenuItem<Self>> = favorites
                    .iter()
                    .map(|(id, name)| {
                        let conn_id = *id;
                        MenuItem::Standard(StandardItem {
                            label: name.clone(),
                            activate: Box::new(move |tray: &mut Self, token: Option<String>| {
                                forward(&tray.sender, TrayMessage::Connect(conn_id), token);
                            }),
                            ..Default::default()
                        })
                    })
                    .collect();
                items.push(MenuItem::Submenu(ksni::menu::Submenu {
                    label: gettext("Favorites"),
                    submenu: favorite_items,
                    ..Default::default()
                }));
            }

            if !recent_connections.is_empty() {
                let recent_items: Vec<MenuItem<Self>> = recent_connections
                    .iter()
                    .take(10)
                    .map(|(id, name)| {
                        let conn_id = *id;
                        MenuItem::Standard(StandardItem {
                            label: name.clone(),
                            activate: Box::new(move |tray: &mut Self, token: Option<String>| {
                                forward(&tray.sender, TrayMessage::Connect(conn_id), token);
                            }),
                            ..Default::default()
                        })
                    })
                    .collect();
                items.push(MenuItem::Submenu(ksni::menu::Submenu {
                    label: gettext("Recent Connections"),
                    submenu: recent_items,
                    ..Default::default()
                }));
            }

            items.push(MenuItem::Standard(StandardItem {
                label: gettext("Quick Connect…"),
                activate: Box::new(|tray: &mut Self, token: Option<String>| {
                    forward(&tray.sender, TrayMessage::QuickConnect, token);
                }),
                ..Default::default()
            }));
            items.push(MenuItem::Standard(StandardItem {
                label: gettext("Local Shell"),
                activate: Box::new(|tray: &mut Self, token: Option<String>| {
                    forward(&tray.sender, TrayMessage::LocalShell, token);
                }),
                ..Default::default()
            }));
            items.push(MenuItem::Separator);

            items.push(MenuItem::Standard(StandardItem {
                label: gettext("Quit"),
                activate: Box::new(|tray: &mut Self, token: Option<String>| {
                    forward(&tray.sender, TrayMessage::Quit, token);
                }),
                ..Default::default()
            }));

            items
        }
    }

    /// Tray icon manager (with tray feature enabled)
    ///
    /// All D-Bus updates are dispatched to a dedicated background thread to
    /// avoid blocking the GTK main loop.  `handle.update()` internally calls
    /// `compat::block_on` which parks the *calling* thread until the D-Bus
    /// service loop processes the request.  Running that on the GTK thread
    /// can deadlock (the D-Bus thread may need the `TrayState` mutex that
    /// the GTK thread is about to take) or simply stall the UI.
    pub struct TrayManager {
        state: Arc<Mutex<TrayState>>,
        receiver: async_channel::Receiver<TrayMessage>,
        /// Channel to the background updater thread.
        update_tx: std::sync::mpsc::SyncSender<()>,
        /// Keep the handle alive so the D-Bus service loop is not dropped.
        _handle: Handle<PutterTray>,
    }

    impl TrayManager {
        #[must_use]
        pub fn new() -> Option<Self> {
            let (sender, receiver) = async_channel::unbounded();
            let state = Arc::new(Mutex::new(TrayState::default()));
            let icon_pixmap = render_svg_to_pixmap(32);
            let tray = PutterTray {
                state: Arc::clone(&state),
                sender,
                icon_pixmap,
            };

            // In Flatpak sandboxes the D-Bus well-known name
            // `StatusNotifierItem-PID-ID` cannot be owned; ksni documents
            // `disable_dbus_name(true)` as the required workaround.
            let in_flatpak = rustconn_core::flatpak::is_flatpak();
            let handle = tray.disable_dbus_name(in_flatpak).spawn().ok()?;

            // Spawn a dedicated thread that serialises all `handle.update()`
            // calls off the GTK main thread.  We use a bounded(1) channel so
            // that multiple rapid state changes coalesce into a single update
            // (the sender simply drops the message if the channel is full).
            let (update_tx, update_rx) = mpsc::sync_channel::<()>(1);
            let bg_handle = handle.clone();
            std::thread::Builder::new()
                .name("tray-updater".into())
                .spawn(move || {
                    while update_rx.recv().is_ok() {
                        // Drain any extra coalesced signals so we do one
                        // update per burst.
                        while update_rx.try_recv().is_ok() {}
                        if bg_handle.is_stopped() {
                            break;
                        }
                        let _ = bg_handle.update(|_| {});
                    }
                })
                .ok()?;

            Some(Self {
                state,
                receiver,
                update_tx,
                _handle: handle,
            })
        }

        /// Request a D-Bus menu/property refresh (non-blocking).
        ///
        /// The actual `handle.update()` runs on the background updater
        /// thread.  If an update is already queued the new request is
        /// coalesced (bounded channel capacity = 1).
        fn request_update(&self) {
            // `try_send` never blocks; if the channel is full an update is
            // already pending — exactly what we want.
            let _ = self.update_tx.try_send(());
        }

        pub fn force_refresh(&self) {
            self.request_update();
        }

        pub fn set_active_sessions(&self, count: u32) {
            if let Ok(mut state) = self.state.lock()
                && state.active_sessions != count
            {
                state.active_sessions = count;
                self.request_update();
            }
        }

        pub fn set_favorites(&self, connections: Vec<(Uuid, String)>) {
            if let Ok(mut state) = self.state.lock()
                && state.favorites != connections
            {
                state.favorites = connections;
                self.request_update();
            }
        }

        pub fn set_recent_connections(&self, connections: Vec<(Uuid, String)>) {
            if let Ok(mut state) = self.state.lock()
                && state.recent_connections != connections
            {
                state.recent_connections = connections;
                self.request_update();
            }
        }

        /// Returns a clone of the tray message receiver for the GTK main
        /// loop to await on (event-driven, no polling).
        #[must_use]
        pub fn message_receiver(&self) -> async_channel::Receiver<TrayMessage> {
            self.receiver.clone()
        }
    }
}

pub use tray_impl::TrayManager;


thread_local! {
    static TRAY: std::cell::RefCell<Option<TrayManager>> = const { std::cell::RefCell::new(None) };
}

pub fn stop() {
    TRAY.with(|t| t.borrow_mut().take());
}
pub fn is_running() -> bool {
    TRAY.with(|t| t.borrow().is_some())
}

/// Shows the icon if the settings ask for it, and keeps it up to date.
pub fn start(w: &std::rc::Rc<crate::window::MainWindow>) {
    if is_running() || !w.state.borrow().settings().ui.enable_tray_icon {
        return;
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    // The first registration on D-Bus can take a while.
    #[cfg(target_os = "linux")]
    std::thread::spawn(move || {
        let _ = tx.send(TrayManager::new());
    });
    // The icon belongs to the main thread there.
    #[cfg(not(target_os = "linux"))]
    let _ = tx.send(Some(TrayManager::new()).flatten());
    let w = w.clone();
    crate::glib::spawn_future_local(async move {
        let Ok(Some(tray)) = rx.await else {
            tracing::warn!("no tray on this desktop");
            return;
        };
        let messages = tray.message_receiver();
        TRAY.with(|t| *t.borrow_mut() = Some(tray));
        let w2 = w.clone();
        crate::glib::timeout_add_local(std::time::Duration::from_secs(1), move || {
            TRAY.with(|t| match &*t.borrow() {
                Some(tray) => {
                    update(tray, &w2);
                    crate::glib::ControlFlow::Continue
                }
                None => crate::glib::ControlFlow::Break,
            })
        });
        while let Ok(msg) = messages.recv().await {
            if !is_running() {
                break;
            }
            handle(msg);
        }
    });
}

fn handle(msg: TrayMessage) {
    if crate::app_lock::is_locked() {
        match msg {
            TrayMessage::Quit => crate::ui::run_action("app.quit"),
            _ => crate::ui::show_window(take_activation_token()),
        }
        return;
    }
    match msg {
        TrayMessage::Quit => return crate::ui::run_action("app.quit"),
        TrayMessage::ToggleWindow if crate::ui::window_active() => return crate::ui::hide_window(),
        _ => crate::ui::show_window(take_activation_token()),
    }
    match msg {
        TrayMessage::Connect(id) => crate::ui::run_action(&format!("win.connect-to::{id}")),
        TrayMessage::QuickConnect => crate::ui::run_action("win.quick-connect"),
        TrayMessage::LocalShell => crate::ui::run_action("win.local-shell"),
        _ => {}
    }
}

fn update(tray: &TrayManager, w: &crate::window::MainWindow) {
    let sessions = w.terminal_notebook.session_count();
    tray.set_active_sessions(u32::try_from(sessions).unwrap_or(u32::MAX));
    // The menu names connections, so it is empty while the app is locked.
    if crate::app_lock::is_locked() {
        tray.set_recent_connections(Vec::new());
        tray.set_favorites(Vec::new());
        return;
    }
    let Ok(state) = w.state.try_borrow() else { return };
    let all = state.list_connections();
    let mut recent: Vec<_> = all.iter().filter(|c| c.last_connected.is_some()).collect();
    recent.sort_by_key(|c| std::cmp::Reverse(c.last_connected));
    tray.set_recent_connections(recent.iter().take(10).map(|c| (c.id, c.name.clone())).collect());
    let mut favorites: Vec<_> = all.iter().filter(|c| c.is_pinned).collect();
    favorites.sort_by_key(|c| (c.pin_order, c.name.to_lowercase()));
    tray.set_favorites(favorites.iter().map(|c| (c.id, c.name.clone())).collect());
}
