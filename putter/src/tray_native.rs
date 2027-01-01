//! The tray icon on Windows and macOS. The same interface as the D-Bus one
//! in `tray.rs`, which Linux desktops use. Everything runs on the main thread,
//! whose event loop serves the icon.

use std::cell::RefCell;

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use super::*;

const ICON_SIZE: u32 = if cfg!(target_os = "macos") { 44 } else { 32 };

fn icon() -> Option<Icon> {
    let (rgba, _) = render_svg_rgba(ICON_SIZE)?;
    Icon::from_rgba(rgba, ICON_SIZE, ICON_SIZE).ok()
}

/// What a menu entry's id stands for.
fn message(id: &str) -> Option<TrayMessage> {
    Some(match id {
        "show" => TrayMessage::ShowWindow,
        "quick" => TrayMessage::QuickConnect,
        "shell" => TrayMessage::LocalShell,
        "quit" => TrayMessage::Quit,
        id => TrayMessage::Connect(Uuid::parse_str(id.split(':').nth(1)?).ok()?),
    })
}

fn build_menu(state: &TrayState) -> Result<Menu, tray_icon::menu::Error> {
    let menu = Menu::new();
    let item = |id: &str, label: &str| MenuItem::with_id(id, label, true, None);
    menu.append(&item("show", &gettext("Show Window")))?;
    menu.append(&PredefinedMenuItem::separator())?;
    for (kind, title, entries) in [
        ("favorite", "Favorites", &state.favorites),
        ("recent", "Recent Connections", &state.recent_connections),
    ] {
        if entries.is_empty() {
            continue;
        }
        let sub = Submenu::new(gettext(title), true);
        for (id, name) in entries {
            // `&` marks a shortcut letter in a menu.
            sub.append(&item(&format!("{kind}:{id}"), &name.replace('&', "&&")))?;
        }
        menu.append(&sub)?;
    }
    menu.append(&item("quick", &gettext("Quick Connect…")))?;
    menu.append(&item("shell", &gettext("Local Shell")))?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&item("quit", &gettext("Quit")))?;
    Ok(menu)
}

pub struct TrayManager {
    state: RefCell<TrayState>,
    icon: TrayIcon,
    receiver: async_channel::Receiver<TrayMessage>,
}

impl TrayManager {
    /// Shows the icon. Call it on the main thread.
    #[must_use]
    pub fn new() -> Option<Self> {
        let state = TrayState::default();
        let icon = TrayIconBuilder::new()
            .with_icon(icon()?)
            .with_tooltip("Putter")
            .with_menu(Box::new(build_menu(&state).ok()?))
            // A click on the icon shows or hides the window on Windows. On
            // macOS it opens the menu, as all icons in the menu bar do.
            .with_menu_on_left_click(cfg!(target_os = "macos"))
            .build()
            .inspect_err(|e| tracing::warn!(%e, "no tray icon"))
            .ok()?;
        let (sender, receiver) = async_channel::unbounded();
        let menu_sender = sender.clone();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
            if let Some(m) = message(&e.id().0) {
                let _ = menu_sender.try_send(m);
            }
        })));
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            let click = matches!(
                e,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            );
            if click && cfg!(windows) {
                let _ = sender.try_send(TrayMessage::ToggleWindow);
            }
        }));
        Some(Self { state: RefCell::new(state), icon, receiver })
    }

    fn change(&self, edit: impl FnOnce(&mut TrayState)) {
        let mut state = self.state.borrow_mut();
        edit(&mut state);
        match build_menu(&state) {
            Ok(menu) => self.icon.set_menu(Some(Box::new(menu))),
            Err(e) => tracing::warn!(%e, "the tray menu could not be built"),
        }
    }

    pub fn force_refresh(&self) {
        self.change(|_| {});
    }

    pub fn set_active_sessions(&self, count: u32) {
        if self.state.borrow().active_sessions != count {
            self.state.borrow_mut().active_sessions = count;
            let text = format!("Putter\n{}", sessions_description(count));
            let _ = self.icon.set_tooltip(Some(text));
        }
    }

    pub fn set_favorites(&self, connections: Vec<(Uuid, String)>) {
        if self.state.borrow().favorites != connections {
            self.change(|s| s.favorites = connections);
        }
    }

    pub fn set_recent_connections(&self, connections: Vec<(Uuid, String)>) {
        if self.state.borrow().recent_connections != connections {
            self.change(|s| s.recent_connections = connections);
        }
    }

    #[must_use]
    pub fn message_receiver(&self) -> async_channel::Receiver<TrayMessage> {
        self.receiver.clone()
    }
}
