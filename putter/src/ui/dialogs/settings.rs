//! The Settings window.
use std::path::PathBuf;

use gpui_kit::Keystroke;
use rustconn_core::activity_monitor::MonitorMode;
use rustconn_core::config::keybindings::{KeybindingCategory, accelerators_equivalent, default_keybindings};
use rustconn_core::config::settings::{
    SIDEBAR_ROW_MARGIN_MAX, SIDEBAR_ROW_MARGIN_MIN, SessionToolbarHandlePosition as Handle, SidebarFontSize,
    TabTitleFormat,
};
use rustconn_core::config::{
    AppSettings, ColorScheme, ConfigManager, RendererPreference, SIDEBAR_WIDTH_DEFAULT, SIDEBAR_WIDTH_MAX,
    SIDEBAR_WIDTH_MIN, StartupAction, clamp_sidebar_width,
};
use rustconn_core::models::ConnectionGroup;
use rustconn_core::sync::SyncMode;
use rustconn_core::terminal_themes::{self, TerminalTheme};
use uuid::Uuid;

use super::parts::*;
use super::{ask_text, fail, ok, read, reload, win, write};
use crate::gtk4::Widget;
use crate::i18n::{i18n, i18n_f};
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};

#[path = "settings_apply.rs"]
mod apply;
#[path = "settings_backends.rs"]
mod backends;
#[path = "settings_connection.rs"]
mod connection;
#[path = "settings_lock.rs"]
mod lock;
#[path = "settings_secrets.rs"]
mod secrets;
#[path = "settings_theme.rs"]
mod theme;
#[path = "settings_transfer.rs"]
mod transfer;
pub use backends::new as new_backend;

const TABS: [(&str, &str); 6] = [
    ("square-terminal", "Terminal"),
    ("palette", "Interface"),
    ("key-round", "Secrets"),
    ("network", "Connection"),
    ("activity", "Monitoring"),
    ("refresh-cw", "Cloud Sync"),
];

pub fn open(page: Option<&str>) {
    let Some(s) = read(|s| s.settings().clone()) else { return };
    let mut d = Settings::new(s);
    if page == Some("secrets") {
        d.tab = 2;
    }
    crate::ui::open(d);
}

struct Settings {
    old: AppSettings,
    s: AppSettings,
    /// A backup replaced the files on disk, so nothing may be saved over them.
    restored: Slot<()>,
    is_restored: bool,
    tab: usize,
    searching: bool,
    query: String,
    fonts: Vec<String>,
    log_dir: String,
    startup: Vec<(StartupAction, String)>,
    fit: Slot<i32>,
    reset_keys: Slot<()>,
    themes: Slot<String>,
    sync_dir: String,
    groups: Vec<ConnectionGroup>,
    cloud: Vec<String>,
    secrets: secrets::SecretsPage,
    connection: connection::ConnectionPage,
}
impl Settings {
    fn new(s: AppSettings) -> Self {
        let (mut connections, groups) =
            read(|s| (s.list_connections_owned(), s.list_groups_owned())).unwrap_or_default();
        connections.sort_by_key(|c| c.name.to_lowercase());
        let mut startup = vec![(StartupAction::None, i18n("Do Nothing")), (StartupAction::LocalShell, i18n("Local Shell"))];
        startup.extend(
            connections.iter().map(|c| (StartupAction::Connection(c.id), format!("{} ({})", c.name, c.protocol))),
        );
        if let StartupAction::RdpFile(p) | StartupAction::VvFile(p) = &s.ui.startup_action {
            startup.push((s.ui.startup_action.clone(), p.display().to_string()));
        }
        let mut d = Settings {
            restored: Slot::default(),
            is_restored: false,
            tab: 0,
            searching: false,
            query: String::new(),
            fonts: vec![],
            log_dir: s.logging.log_directory.display().to_string(),
            startup,
            fit: Slot::default(),
            reset_keys: Slot::default(),
            themes: Slot::default(),
            sync_dir: s.sync.sync_dir.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            cloud: vec![],
            groups: vec![],
            secrets: secrets::SecretsPage::new(s.secrets.clone(), false, false),
            connection: connection::ConnectionPage::new(&s, &connections, &groups),
            old: s.clone(),
            s,
        };
        d.load_cloud();
        d
    }
    fn load_cloud(&mut self) {
        self.groups = read(|s| s.list_groups_owned()).unwrap_or_default();
        let files = read(|s| s.sync_manager().list_available_sync_files().unwrap_or_default()).unwrap_or_default();
        self.cloud = files
            .iter()
            .filter_map(|p| p.file_name()?.to_str().map(str::to_owned))
            .filter(|n| !self.groups.iter().any(|g| g.sync_file.as_deref() == Some(n)))
            .collect();
    }

    fn page(&mut self, f: &mut Form, i: usize) {
        match i {
            0 => self.terminal(f),
            1 => self.interface(f),
            2 => {
                self.secrets.main_group(f, &mut self.s.secrets);
                self.secrets.groups(f);
                lock::row(f);
            }
            3 => self.connection.draw(f, &mut self.s),
            4 => self.monitoring(f),
            _ => self.cloud_sync(f),
        }
    }

    // ---- Terminal ------------------------------------------------------------

    fn terminal(&mut self, f: &mut Form) {
        if self.fonts.is_empty() {
            self.fonts = monospace_fonts(f, &self.s.terminal.font_family);
        }
        // A new terminal theme is used and saved at once, also when it is an
        // edited one with the name it had.
        let before = self.s.terminal.color_theme.clone();
        let picked = self.themes.take();
        let mut use_theme = picked.is_some();
        if let Some(name) = picked {
            self.s.terminal.color_theme = name;
        }
        let t = &mut self.s.terminal;
        f.group("Font", "", |f| {
            let fonts: Vec<_> = self.fonts.iter().map(|n| (n.clone(), n.clone())).collect();
            f.pick("Family", "Terminal font family", &mut t.font_family, &fonts);
            f.number("Size", "Terminal font size in points", &mut t.font_size, (6, 72), 1);
        });
        f.group("Colors", "", |f| {
            let names: Vec<_> = TerminalTheme::theme_names()
                .into_iter()
                .map(|n| {
                    let label = if n == terminal_themes::FOLLOW_SYSTEM_THEME { i18n("Match interface theme") } else { n.clone() };
                    (n, label)
                })
                .collect();
            f.pick("Terminal Theme", "", &mut t.color_theme, &names);
            if f.action("swatch-book", "Browse terminal themes", "Konsole's color schemes and more, with previews") {
                super::themes::terminal(t.color_theme.clone(), self.themes.clone());
            }
            let own = !TerminalTheme::is_builtin(&t.color_theme)
                && t.color_theme != terminal_themes::FOLLOW_SYSTEM_THEME;
            let mut b = vec![("plus", "New custom theme")];
            if own {
                b.extend([("pencil", "Edit custom theme"), ("trash-2", "Delete custom theme")]);
            }
            match f.item("themes", "palette", &i18n("Custom themes"), "", &[], &b, false).button {
                Some(0) => theme::create(self.themes.clone()),
                Some(1) => {
                    if let Some(x) = TerminalTheme::by_name(&t.color_theme) {
                        theme::edit(x, self.themes.clone());
                    }
                }
                Some(_) => {
                    TerminalTheme::remove_custom_theme(&t.color_theme);
                    t.color_theme = "Dark".into();
                }
                None => {}
            }
        });
        use_theme |= t.color_theme != before;
        if use_theme {
            apply::terminal_theme(&t.color_theme);
        }
        f.group("Cursor", "", |f| {
            let same = |all: &[&str]| all.iter().map(|n| (n.to_string(), i18n(n))).collect::<Vec<_>>();
            f.pick("Shape", "Cursor shape in the terminal", &mut t.cursor_shape, &same(&["Block", "IBeam", "Underline"]));
            f.pick("Blink", "Cursor blink mode in the terminal", &mut t.cursor_blink, &same(&["On", "Off", "System"]));
        });
        f.group("Scrolling", "", |f| {
            f.number("History", "Number of lines to keep in scrollback", &mut t.scrollback_lines, (100, 1_000_000), 100);
            f.switch("Keep on reconnect", "Preserve terminal output when a session reconnects", &mut t.keep_history_on_reconnect);
            f.switch("On output", "Scroll to bottom when new output appears", &mut t.scroll_on_output);
            f.switch("On keystroke", "Scroll to bottom when typing", &mut t.scroll_on_keystroke);
            f.switch("Scrollbar", "Show a scrollbar next to the terminal", &mut t.show_scrollbar);
        });
        f.group("Behavior", "", |f| {
            f.switch("Hyperlinks", "Allow clickable URLs in terminal", &mut t.allow_hyperlinks);
            f.switch("Hide pointer", "Hide mouse cursor when typing", &mut t.mouse_autohide);
            f.switch("Bell", "Play sound on terminal bell", &mut t.audible_bell);
            f.switch(
                "Close tab on clean exit",
                "Automatically close the tab when the session exits normally",
                &mut t.close_on_clean_exit,
            );
        });
        f.group("Mouse & Clipboard", "", |f| {
            f.switch("Copy on select", "Automatically copy selected text to clipboard", &mut t.copy_on_select);
            f.switch(
                "Remote clipboard (OSC 52)",
                "Let a remote program put text on the local clipboard",
                &mut t.allow_osc52_clipboard,
            );
            f.switch(
                "Right-click pastes",
                "Paste the clipboard on right-click instead of showing the menu",
                &mut t.right_click_pastes,
            );
            f.enabled(!t.right_click_pastes, |f| {
                f.switch(
                    "Right-click always shows the menu",
                    "Open the context menu on right-click even when the program captures mouse events",
                    &mut t.right_click_menu_when_captured,
                )
            });
            f.switch(
                "Apps cannot capture the mouse",
                "Keep drag selection, right-click and scrolling with the terminal instead of the program",
                &mut t.disable_app_mouse_capture,
            );
            f.switch(
                "Wheel sends PageUp/PageDown",
                "On full-screen programs, send page keys instead of arrow keys",
                &mut t.wheel_pages_on_alt_screen,
            );
            f.switch(
                "Confirm multi-line paste",
                "Show a preview and ask before pasting multiline text from the clipboard",
                &mut t.confirm_multiline_paste,
            );
        });
        f.group("Keyboard", "", |f| {
            f.switch(
                "Compose dead keys in RustConn",
                "Use when dead keys do nothing in terminals. Turns off IBus and Fcitx in RustConn.",
                &mut t.builtin_compose,
            );
        });
        f.group("Local Shell", "Custom command for the local shell tab", |f| {
            f.entry_hint("Command", "e.g. fish, bash --norc, neofetch && bash", &mut t.local_shell_command, &i18n("Default system shell"));
        });
        let l = &mut self.s.logging;
        f.group("Session Logging", "Configure session log persistence and content", |f| {
            f.switch("Persist logs", "Enable logging: save session logs to disk", &mut l.enabled);
            f.enabled(l.enabled, |f| {
                if f.entry_hint("Directory", "Relative to the configuration folder, or an absolute path", &mut self.log_dir, "logs") {
                    l.log_directory = PathBuf::from(self.log_dir.trim());
                }
                f.number("Retention", "Days to keep logs", &mut l.retention_days, (1, 365), 1);
                f.switch("Connection events", "Connection events and change counts", &mut l.log_activity);
                f.switch("User Input", "Commands and keystrokes", &mut l.log_input);
                f.switch("Terminal Output", "Full session transcript, a recording of the terminal", &mut l.log_output);
            });
            f.switch("Timestamps", "Prepend [HH:MM:SS] to each line in session logs", &mut l.log_timestamps);
        });
        let mut builtin = !self.s.highlight_builtin_defaults_disabled;
        let rules = &mut self.s.highlight_rules;
        let add = f.group_with("Highlight Rules", "Global regex-based text highlighting rules", Some(("plus", "Add Rule")), |f| {
            f.switch(
                "Highlight ERROR, WARNING, CRITICAL and FATAL",
                "Built-in rules that colour common log levels. Turn off to use only your own rules.",
                &mut builtin,
            );
            super::editor::tabs::highlight_rows(f, rules);
        });
        self.s.highlight_builtin_defaults_disabled = !builtin;
        if add {
            rules.push(rustconn_core::models::HighlightRule::new(String::new(), String::new()));
        }
    }

    // ---- Interface -----------------------------------------------------------

    fn interface(&mut self, f: &mut Form) {
        if let Some(w) = self.fit.take() {
            self.s.ui.sidebar_width = Some(clamp_sidebar_width(w));
            f.changed = true;
        }
        let ui = &mut self.s.ui;
        f.group("Appearance", "", |f| {
            let theme = crate::ui::schemes::chosen_name();
            let shown = theme.clone().unwrap_or_else(|| i18n("Follow Desktop"));
            if f.action("palette", "Theme", &shown) {
                super::themes::interface();
            }
            let o = [
                (ColorScheme::System, i18n("System")),
                (ColorScheme::Light, i18n("Light")),
                (ColorScheme::Dark, i18n("Dark")),
            ];
            let hint = if theme.is_none() {
                "Light, dark or follow the system appearance"
            } else {
                "Used when the theme is Follow Desktop"
            };
            f.enabled(theme.is_none(), |f| {
                if f.pick("Color scheme", hint, &mut ui.color_scheme, &o) {
                    crate::ui::apply_color_scheme(ui.color_scheme);
                }
            });
            let all: Vec<_> =
                crate::i18n::available_languages().iter().map(|l| (l.0.to_string(), i18n(l.1))).collect();
            f.pick("Language", "Restart required to apply", &mut ui.language, &all);
            use RendererPreference as R;
            f.pick("Rendering", "Restart required to apply", &mut ui.renderer, &named(&[R::Auto, R::Gpu, R::Software], R::display_name));
            f.switch(
                "Compact interface",
                "Reduce header bar, tab bar, and toolbar height for a denser layout. Applied instantly",
                &mut ui.compact_ui,
            );
        });
        f.group("Sidebar", "", |f| {
            let mut width = ui.sidebar_width.unwrap_or(SIDEBAR_WIDTH_DEFAULT);
            let range = (i64::from(SIDEBAR_WIDTH_MIN), i64::from(SIDEBAR_WIDTH_MAX));
            if f.number("Sidebar width", "Width of the connection sidebar in pixels", &mut width, range, 10) {
                ui.sidebar_width = Some(width);
            }
            if f.action("move-horizontal", "Fit to Content", "") {
                let fit = self.fit.clone();
                crate::ui::post(move |v, window, _| {
                    if let Some(w) = v.sidebar_content_width(window) {
                        fit.put(w as i32);
                    }
                });
            }
            let mut drag = crate::ui::schemes::sidebar_drag();
            if f.switch("Resize sidebar by dragging", "Drag the sidebar's edge to change the width above", &mut drag)
                && let Err(e) = crate::ui::schemes::set_sidebar_drag(drag)
            {
                fail(&i18n("Settings Could Not Be Saved"), &e.to_string());
            }
            f.number(
                "Sidebar row spacing",
                "Vertical space above and below each connection row, in pixels. Lower values fit more hosts on screen. Applied instantly",
                &mut ui.sidebar_row_margin,
                (i64::from(SIDEBAR_ROW_MARGIN_MIN), i64::from(SIDEBAR_ROW_MARGIN_MAX)),
                1,
            );
            use SidebarFontSize as S;
            f.pick(
                "Sidebar text size",
                "Font size of the connection names in the sidebar. Applied instantly",
                &mut ui.sidebar_font_size,
                &named(&[S::Small, S::Medium, S::Large], S::display_name),
            );
        });
        f.group("Remote Viewer Toolbar", "", |f| {
            f.switch("Open session toolbar on hover", "Reveal the floating viewer toolbar (RDP, VNC and the embedded browser) from its handle on the top edge of the pane when the pointer touches it. When off, the handle must be clicked. Does not affect terminal sessions, which have no floating toolbar", &mut ui.reveal_session_toolbar_on_hover);
            let o = [
                (Handle::TopCentre, i18n("Top centre")),
                (Handle::TopLeft, i18n("Top left")),
                (Handle::TopRight, i18n("Top right")),
                (Handle::BottomCentre, i18n("Bottom centre")),
                (Handle::BottomLeft, i18n("Bottom left")),
                (Handle::BottomRight, i18n("Bottom right")),
            ];
            f.pick(
                "Session toolbar position",
                "Handle position in RDP, VNC and browser sessions opened afterwards",
                &mut ui.session_toolbar_handle_position,
                &o,
            );
        });
        f.group("Window", "", |f| {
            f.switch("Remember size", "Restore window geometry on startup", &mut ui.remember_window_geometry);
            let o = [
                (TabTitleFormat::ConnectionName, i18n("Connection name")),
                (TabTitleFormat::ParentFolder, i18n("Parent folder / Connection name")),
                (TabTitleFormat::FolderPath, i18n("Full folder path / Connection name")),
                (TabTitleFormat::Host, i18n("Connection name / Host name")),
            ];
            f.pick("Tab Title", "How tabs name a connection. The window title follows the tab, and the tab tooltip always shows the full folder path", &mut ui.tab_title_format, &o);
            f.switch("Show connection in window title", "Append the active connection name to the window title, so time-tracking tools can identify it", &mut ui.window_title_shows_connection);
            f.switch("Show hierarchy path in header", "Show the groups that contain the active connection below the window title", &mut ui.window_title_shows_path);
            f.switch(
                "Show Quick Connect button in header",
                "Add a Quick Connect button after the sidebar button",
                &mut ui.show_header_quick_connect,
            );
            f.switch(
                "Show Search Connections button in header",
                "Search saved and recent connections without showing the sidebar",
                &mut ui.show_header_search,
            );
            f.switch("Show connection name in split panes", "Display a compact header with the connection name at the top of each split-view pane", &mut ui.show_split_pane_labels);
            f.switch("Hide hover controls in split panes", "Hide the reveal arrow with the close/detach/reconnect buttons at the middle of the right edge of every split-view pane (all protocols). Close and detach stay reachable from the pane menu (Shift+F10) and the sidebar", &mut ui.hide_split_pane_hover_controls);
            f.switch("Show directional tab-close items", "Add \"Close to the Left\" and \"Close to the Right\" to the tab menu's close options", &mut ui.show_directional_tab_close);
            f.switch("Confirm before closing a connected tab", "Ask first when closing a tab with a live session, or a local shell that is running a command. Connecting and disconnected tabs and idle local shells close without asking", &mut ui.confirm_close_connected_tab);
        });
        f.group("Connections", "Behavior when opening a connection from the sidebar", |f| {
            f.switch("Open a new session on every double-click", "Double-clicking a connection always starts another session instead of focusing the one already open", &mut ui.double_click_opens_new_session);
            f.switch("Auto-hide the sidebar on connect", "Hide the connection list when a session opens, to free space. It returns when you show it again or when the last session closes", &mut ui.auto_hide_sidebar_on_connect);
        });
        f.group("Startup", "Action to perform when the application starts", |f| {
            f.pick("On startup", "Open session automatically", &mut ui.startup_action, &self.startup);
            f.switch(
                "Show Welcome tab",
                "Display Welcome tab when no session opens at startup",
                &mut ui.show_welcome_on_startup,
            );
        });
        f.group("System Tray", "Requires desktop environment with tray support", |f| {
            f.switch("System Tray", "Restart required to apply", &mut ui.enable_tray_icon);
            f.enabled(ui.enable_tray_icon, |f| {
                f.switch("Minimize to tray", "Hide window instead of closing", &mut ui.minimize_to_tray)
            });
        });
        let r = &mut ui.session_restore;
        f.group("Session Restore", "Restore previous connections on startup", |f| {
            f.switch("Enabled", "Reconnect to previous sessions on startup", &mut r.enabled);
            f.enabled(r.enabled, |f| {
                f.switch("Ask first", "Prompt before restoring sessions", &mut r.prompt_on_restore);
                f.number("Max age", "Hours before sessions expire", &mut r.max_age_hours, (1, 168), 1);
            });
        });
        self.keys(f);
        self.maintenance(f);
    }
    fn keys(&mut self, f: &mut Form) {
        if self.reset_keys.take().is_some() {
            self.s.keybindings.reset_all();
            f.changed = true;
        }
        let ui = &mut self.s.ui;
        let keys = &mut self.s.keybindings;
        f.group("Keyboard Passthrough", "", |f| {
            f.switch("Send terminal control shortcuts to the session", "While a terminal or remote viewer is focused, let Ctrl+F/P/N and similar chords reach the session instead of the app", &mut ui.terminal_passthrough_ctrl);
            f.switch(
                "Remember keyboard passthrough",
                "Restore the passthrough state (Ctrl+Shift+Backspace) on the next start",
                &mut ui.keyboard_passthrough,
            );
            f.switch("Auto-capture shortcuts in remote desktop", "Forward Alt+Tab, Super and other desktop shortcuts to Windows RDP and VNC sessions while focused", &mut ui.remote_desktop_auto_capture_shortcuts);
            let mut keep = keys.keeps_quit_and_fullscreen();
            if f.switch(
                "Keep Quit and Fullscreen shortcuts in passthrough",
                "When off, the Quit and Fullscreen shortcuts go to the session like every other shortcut",
                &mut keep,
            ) {
                keys.set_keeps_quit_and_fullscreen(keep);
            }
        });
        let all = default_keybindings();
        f.group("Keyboard Shortcuts", "", |f| {
            for c in KeybindingCategory::all() {
                f.expander(c.label(), "", |f| {
                    for d in all.iter().filter(|d| d.category == *c) {
                        let before = keys.registered_accels(d).join("|");
                        let clash = keys
                            .overrides
                            .get(&d.action)
                            .and_then(|a| conflict(a, &d.action, &all, keys))
                            .map(|c| i18n_f("Conflicts with: {}", &[&c]))
                            .unwrap_or_default();
                        let mut accel = before.clone();
                        if f.recorder(&d.label, &clash, &mut accel, true) {
                            if accel.is_empty() {
                                keys.reset(&d.action);
                            } else {
                                keys.overrides.insert(d.action.clone(), accel);
                            }
                        }
                    }
                });
            }
        });
        if f.button("Reset All to Defaults", Look::Destructive) {
            let slot = self.reset_keys.clone();
            crate::alert::show_confirm(
                &Widget,
                &i18n("Reset all shortcuts?"),
                &i18n("All keyboard shortcuts will be restored to their defaults."),
                &i18n("Reset All"),
                true,
                move |yes| {
                    if yes {
                        slot.put(());
                    }
                },
            );
        }
    }
    fn maintenance(&mut self, f: &mut Form) {
        f.group("Maintenance", "", |f| {
            if f.action("archive", "Backup Settings…", "Save all configuration files to a ZIP archive") {
                f.save_file("backup", "putter-backup.zip");
            }
            if f.action("archive-restore", "Restore Settings…", "Load configuration from a ZIP archive (restart required)") {
                f.choose_files("restore", false, false);
            }
            if f.action("bug", "Debug Logging", "Shows a command that enables debug logging after a restart") {
                debug_log();
            }
        });
        if let Some(p) = f.chosen("backup").and_then(|v| v.into_iter().next()) {
            match ConfigManager::new().and_then(|m| m.backup_to_archive(&p)) {
                Ok(n) => ok(&i18n_f("Backup saved ({} files)", &[&n.to_string()])),
                Err(e) => fail(&i18n("Backup failed"), &e.to_string()),
            }
        }
        if let Some(p) = f.chosen("restore").and_then(|v| v.into_iter().next()) {
            restore(p, self.restored.clone());
        }
    }

    // ---- Monitoring and Cloud Sync -------------------------------------------

    fn monitoring(&mut self, f: &mut Form) {
        let m = &mut self.s.monitoring;
        f.group("General", "Remote host metrics collection. Works for SSH sessions only; not available for RDP, VNC, Telnet and other protocols", |f| {
            f.switch(
                "Enable monitoring",
                "Global switch for all connections (per-connection: Advanced tab in connection settings)",
                &mut m.enabled,
            );
            f.enabled(m.enabled, |f| {
                f.number("Polling interval", "Seconds between metric updates", &mut m.interval_secs, (1, 60), 1)
            });
            if f.row_button("Reset Per-Connection Overrides", "Make every connection follow the global switch. Polling intervals set per connection are kept.", "Reset…") {
                reset_overrides();
            }
        });
        f.group("Visible Metrics", "Select which metrics to display", |f| {
            f.enabled(m.enabled, |f| {
                f.switch("CPU usage", "", &mut m.show_cpu);
                f.switch("Memory usage", "", &mut m.show_memory);
                f.switch("Disk usage", "", &mut m.show_disk);
                f.switch("Network throughput", "", &mut m.show_network);
                f.switch("Load average", "", &mut m.show_load);
                f.switch("System information", "Distribution, kernel version, uptime", &mut m.show_system_info);
            });
        });
        let a = &mut self.s.activity_monitor;
        f.group("Activity Monitor", "Default settings for terminal activity and silence detection", |f| {
            use MonitorMode as M;
            f.pick(
                "Default Mode",
                "Monitoring mode applied to new connections",
                &mut a.mode,
                &named(&[M::Off, M::Activity, M::Silence, M::Command], M::display_name),
            );
            f.number(
                "Default Quiet Period",
                "Seconds of silence before activity notification",
                &mut a.quiet_period_secs,
                (1, 300),
                1,
            );
            f.number(
                "Default Silence Timeout",
                "Seconds of no output before silence notification",
                &mut a.silence_timeout_secs,
                (1, 600),
                1,
            );
        });
    }
    fn cloud_sync(&mut self, f: &mut Form) {
        f.group("Setup", "", |f| {
            if f.path("Sync Directory", "", &mut self.sync_dir, true) {
                self.s.sync.sync_dir = some_text(&self.sync_dir).map(|p| expand(&p));
            }
            f.entry("Device Name", &mut self.s.sync.device_name);
        });
        f.group("Synced Groups", "", |f| {
            for g in self.groups.iter().filter(|g| g.sync_mode != SyncMode::None) {
                f.info(&g.name, &i18n(if g.sync_mode == SyncMode::Master { "Master · synced" } else { "Import · synced" }));
            }
        });
        let mut import = None;
        f.group("Available in Cloud", "Files in sync directory not yet imported", |f| {
            for n in &self.cloud {
                if f.scope(n, |f| f.row_button(n, "Available for import", "Import")) {
                    import = Some(n.clone());
                }
            }
        });
        if let Some(n) = import {
            import_cloud_file(&n);
            self.load_cloud();
        }
        f.group("Simple Sync", "", |f| {
            f.switch("Sync everything between your devices", "", &mut self.s.sync.simple_sync_enabled);
        });
    }
}
impl Dialog for Settings {
    fn size(&self) -> (f32, f32) {
        (800., 720.)
    }
    fn key(&mut self, k: &Keystroke) -> bool {
        if k.modifiers.control && k.key == "f" {
            self.searching = !self.searching;
            self.query.clear();
            return true;
        }
        false
    }
    fn closed(&mut self) {
        if self.is_restored || self.restored.take().is_some() {
            return;
        }
        let mut n = self.s.clone();
        n.highlight_rules.retain(|r| !r.pattern.trim().is_empty());
        if n.logging.log_directory.as_os_str().is_empty() {
            n.logging.log_directory = PathBuf::from("logs");
        }
        // Backends have a dialog of their own that saves at once.
        let now = read(|s| s.settings().clone()).unwrap_or_else(|| self.old.clone());
        self.secrets.s.backend_profiles.clone_from(&now.secrets.backend_profiles);
        self.secrets.s.default_profile_name.clone_from(&now.secrets.default_profile_name);
        n.secrets = self.secrets.collect();
        n.connection.use_openh264 = now.connection.use_openh264;
        if self.secrets.unconfirmed() {
            fail(&i18n("Passphrase was not saved"), &i18n("The passphrase for the portable file was not confirmed, so it was not saved. Everything else you changed was. Open Secrets again and type the passphrase in both fields."));
        }
        if n != now {
            apply::apply(n);
        }
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Settings"));
        self.secrets.poll();
        if self.restored.take().is_some() {
            self.is_restored = true;
        }
        if f.header_start_icon("search", "Search Settings (Ctrl+F)") {
            self.searching = !self.searching;
            self.query.clear();
        }
        if self.searching {
            f.search("Search settings", &mut self.query);
        }
        if self.searching && !self.query.trim().is_empty() {
            f.filter = self.query.trim().to_string();
            for i in 0..TABS.len() {
                f.scope(("tab", i), |f| self.page(f, i));
            }
            f.filter = String::new();
            return;
        }
        f.tabs(&mut self.tab, &TABS);
        let tab = self.tab;
        f.scope(("tab", tab), |f| self.page(f, tab));
    }
}

/// The installed monospace fonts, by name.
fn monospace_fonts(f: &Form, current: &str) -> Vec<String> {
    use std::process::Command;
    let list = Command::new("fc-list").args([":spacing=100", "family"]).output();
    let mut all: Vec<String> = list
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split(',').next())
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect();
    if all.is_empty() {
        all = f.window.text_system().all_font_names();
        const FIXED: [&str; 7] = ["mono", "consol", "courier", "menlo", "monaco", "code", "terminal"];
        all.retain(|n| FIXED.iter().any(|f| n.to_lowercase().contains(f)));
    }
    all.push("Monospace".into());
    all.push(current.to_string());
    all.sort_by_key(|n| n.to_lowercase());
    all.dedup();
    all
}
/// The label of what else uses `accel`.
fn conflict(
    accel: &str,
    action: &str,
    all: &[rustconn_core::config::keybindings::KeybindingDef],
    keys: &rustconn_core::config::KeybindingSettings,
) -> Option<String> {
    let same = |list: &str| {
        list.split('|').any(|a| accel.split('|').any(|b| !b.is_empty() && accelerators_equivalent(a, b)))
    };
    all.iter()
        .find(|d| d.action != action && same(keys.get_accel(d)))
        .map(|d| i18n(&d.label))
        .or_else(|| {
            crate::dialogs::fixed_shortcut_accels().into_iter().find(|(a, _)| same(a)).map(|(_, label)| label)
        })
}
fn restore(path: PathBuf, restored: Slot<()>) {
    crate::alert::show_confirm(
        &Widget,
        &i18n("Restore Settings?"),
        &i18n("This will overwrite current settings. A restart is required to apply changes."),
        &i18n("Restore"),
        true,
        move |yes| {
            if !yes {
                return;
            }
            match ConfigManager::new().and_then(|m| m.restore_from_archive(&path)) {
                Ok(n) => {
                    restored.put(());
                    let locked = ConfigManager::new()
                        .and_then(|m| m.load_settings())
                        .is_err_and(|e| matches!(e, rustconn_core::error::ConfigError::Locked(_)));
                    let text = if locked {
                        "Restored {} files. They are encrypted: restart RustConn and enter the App Lock password that was set when the backup was made."
                    } else {
                        "Restored {} files. Restart RustConn to apply the restored settings."
                    };
                    crate::ui::alert(
                        &i18n("Settings Restored"),
                        &i18n_f(text, &[&n.to_string()]),
                        vec![
                            ("later", i18n("Restart Later"), Look::Default),
                            ("quit", i18n("Quit Now"), Look::Suggested),
                        ],
                        |r| {
                            if r == "quit" {
                                crate::ui::quit();
                            }
                        },
                    );
                }
                Err(e) => fail(&i18n("Restore failed"), &e.to_string()),
            }
        },
    );
}
fn debug_log() {
    let command = "RUST_LOG=info,rustconn_core::rdp_client=debug putter 2>&1 | tee putter.log";
    let body = i18n("Quit RustConn, then run this command in a terminal and reproduce the problem. The log is written to rustconn.log in the current directory. Passwords are never logged, but the log contains host names, user names and file paths. Read it before you share it.")
        .replace("rustconn.log", "putter.log");
    crate::ui::alert(
        &i18n("Debug Logging"),
        &format!("{body}\n\n{command}"),
        vec![("close", i18n("Close"), Look::Default), ("copy", i18n("Copy Command"), Look::Suggested)],
        move |r| {
            if r == "copy" {
                crate::ui::copy_text(command.to_string());
            }
        },
    );
}
fn reset_overrides() {
    let count = write(|s| s.connection_manager().monitoring_override_count()).unwrap_or(0);
    if count == 0 {
        return crate::alert::show_alert(
            &Widget,
            &i18n("No Overrides to Reset"),
            &i18n("Every connection already follows the global monitoring switch."),
        );
    }
    crate::alert::show_confirm(
        &Widget,
        &i18n("Reset Per-Connection Overrides?"),
        &i18n_f("Connections that switch monitoring on or off themselves: {}. After the reset they follow the global switch. Polling intervals set per connection are kept.", &[&count.to_string()]),
        &i18n("Reset"),
        true,
        |yes| {
            if !yes {
                return;
            }
            match write(|s| s.connection_manager().clear_monitoring_overrides()) {
                Some(Ok(n)) => {
                    ok(&i18n_f("Connections reset to the global monitoring setting: {}", &[&n.to_string()]));
                }
                _ => fail(
                    &i18n("Could Not Reset Overrides"),
                    &i18n("The connections could not be saved. Check that the configuration folder is writable."),
                ),
            }
        },
    );
}
fn import_cloud_file(name: &str) {
    let r = write(|s| -> Result<Uuid, String> {
        let id = s.create_group(name.strip_suffix(".rcn").unwrap_or(name).to_string())?;
        if let Some(mut g) = s.get_group(id).cloned() {
            g.sync_mode = SyncMode::Import;
            g.sync_file = Some(name.to_string());
            s.connection_manager().update_group(id, g).map_err(|e| e.to_string())?;
        }
        s.sync_now_group(id)?;
        Ok(id)
    });
    match r {
        Some(Ok(_)) => reload(),
        Some(Err(e)) => fail(&i18n("Import failed"), &e),
        None => {}
    }
}
