//! Colors, icons and small widgets with the look of Plasma's Breeze.
use std::borrow::Cow;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::schemes::{self, Colors, mix};

#[derive(rust_embed::RustEmbed)]
#[folder = "assets/icons"]
struct Files;

/// The icons built into the program.
pub struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        // The widget library asks for `icons/…`.
        let own = path.strip_prefix("icons/").map(|n| format!("lucide/{n}"));
        Ok(Files::get(own.as_deref().unwrap_or(path)).map(|f| f.data))
    }
    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(Files::iter().filter(|p| p.starts_with(path)).map(|p| p.to_string().into()).collect())
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub fg: Hsla,
    pub dim: Hsla,
    pub window: Hsla,
    pub header: Hsla,
    pub sidebar: Hsla,
    pub view: Hsla,
    pub card: Hsla,
    pub dialog: Hsla,
    pub popover: Hsla,
    /// Between parts of the window.
    pub line: Hsla,
    /// Around controls.
    pub outline: Hsla,
    /// The surface of a button.
    pub raised: Hsla,
    /// A quiet mark on any surface.
    pub button: Hsla,
    pub hover: Hsla,
    pub accent: Hsla,
    pub accent_text: Hsla,
    pub accent_fg: Hsla,
    pub ok: Hsla,
    pub warn: Hsla,
    pub error: Hsla,
}

pub fn hex(v: u32) -> Hsla {
    rgb(v).into()
}
pub fn fade(mut c: Hsla, a: f32) -> Hsla {
    c.a *= a;
    c
}

thread_local! {
    static NOW: std::cell::Cell<Option<Palette>> = const { std::cell::Cell::new(None) };
}

impl Palette {
    pub fn new(c: &Colors) -> Self {
        let fg = hex(c.fg);
        let t = |light: f32, dark: f32| fade(fg, if c.dark { dark } else { light });
        Palette {
            dark: c.dark,
            fg,
            dim: hex(c.dim),
            window: hex(c.window),
            header: hex(c.header),
            sidebar: hex(c.window),
            view: hex(c.view),
            card: hex(c.view),
            dialog: hex(c.window),
            popover: hex(if c.dark { mix(c.window, c.fg, 0.03) } else { c.window }),
            line: t(0.16, 0.14),
            outline: t(0.26, 0.24),
            raised: hex(c.button),
            button: t(0.09, 0.1),
            hover: fade(hex(c.accent), if c.dark { 0.18 } else { 0.16 }),
            accent: hex(c.accent),
            accent_text: hex(c.link),
            accent_fg: hex(c.accent_fg),
            ok: hex(c.ok),
            warn: hex(c.warn),
            error: hex(c.error),
        }
    }
    /// A surface tinted with the accent color, as Breeze marks what is chosen.
    pub fn tint(&self, part: f32) -> Hsla {
        fade(self.accent, part)
    }
}

pub fn pal() -> Palette {
    NOW.get().unwrap_or_else(|| {
        let p = Palette::new(&schemes::update(super::color_scheme(), super::system_dark()));
        NOW.set(Some(p));
        p
    })
}

/// Works the colors out again and gives them to the component library too.
pub fn apply_theme(cx: &mut App) {
    NOW.set(None);
    let p = pal();
    Theme::change(if p.dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    let font = interface_font(cx);
    let t = Theme::global_mut(cx);
    t.colors.background = p.window;
    t.colors.foreground = p.fg;
    t.colors.muted_foreground = p.dim;
    t.colors.border = p.line;
    t.colors.caret = p.fg;
    t.colors.ring = p.accent;
    t.colors.selection = fade(p.accent, 0.4);
    t.font_size = px(14.);
    if let Some(f) = font {
        t.font_family = f.into();
    }
}
/// Plasma's font, or Noto Sans, which Plasma uses unless told otherwise.
fn interface_font(cx: &App) -> Option<String> {
    let all = cx.text_system().all_font_names();
    schemes::desktop_font().into_iter().chain(["Noto Sans".to_string()]).find(|f| all.contains(f))
}

/// Corner sizes: of controls, of cards and menus, of windows and dialogs.
pub const R_CONTROL: Pixels = px(5.);
pub const R_CARD: Pixels = px(7.);
pub const R_DIALOG: Pixels = px(9.);

/// Lucide's name for a GNOME symbolic icon.
fn lucide(name: &str) -> &str {
    let n = name.strip_suffix("-symbolic").unwrap_or(name);
    if n.starts_with("fa-brands") {
        return "cloud";
    }
    match n {
        "dialog-warning" => "triangle-alert",
        "dialog-error" => "circle-x",
        "object-select" | "emblem-ok" => "check",
        "drive-harddisk" | "drive-multidisk" => "hard-drive",
        "computer" => "monitor",
        "video-display" | "preferences-desktop-remote-desktop" => "monitor",
        "view-refresh" => "refresh-cw",
        "user-trash" | "trash-2" => "trash",
        "system-run" => "play",
        "preferences-system" | "emblem-system" | "applications-system" => "settings",
        "network-transmit-receive" => "arrow-up-down",
        "media-playback-start" => "play",
        "media-playback-stop" => "square",
        "media-record" => "circle-dot",
        "folder" | "folder-remote" => "folder",
        "dialog-password" => "key-round",
        "dialog-information" => "info",
        "content-loading" => "loader",
        "changes-prevent" | "system-lock-screen" => "lock",
        "changes-allow" => "lock-open",
        "action-unavailable" => "ban",
        "utilities-terminal" => "terminal",
        "network-server" => "server",
        "network-workgroup" => "network",
        "network-wired" => "ethernet-port",
        "network-cellular" | "network-wireless" => "wifi",
        "web-browser" => "globe",
        "weather-few-clouds" | "weather-overcast" => "cloud",
        "starred" | "emblem-favorite" => "star",
        "phone" | "call-start" => "phone",
        "computer-apple-ipad" => "tablet",
        "tv" => "tv",
        "display-projector" => "projector",
        "printer-network" => "printer",
        "modem" => "router",
        "network-vpn" => "shield-check",
        "drive-harddisk-solidstate" | "drive-removable-media" => "hard-drive",
        "media-tape" => "cassette-tape",
        "uninterruptible-power-supply" => "battery-charging",
        "input-keyboard" => "keyboard",
        "input-gaming" => "gamepad-2",
        "applications-engineering" => "wrench",
        "applications-science" => "flask-conical",
        "folder-documents" => "folder-open",
        "user-home" => "house",
        "user-desktop" => "monitor",
        "start-here" => "app-window",
        "channel-secure" => "lock",
        "security-high" => "shield",
        "auth-smartcard" => "id-card",
        "auth-fingerprint" => "fingerprint-pattern",
        "application-certificate" => "file-badge",
        "package-x-generic" => "package",
        "application-x-addon" => "puzzle",
        "application-x-firmware" => "cpu",
        "x-office-spreadsheet" => "table",
        "text-x-generic" => "file-text",
        "mail-unread" => "mail",
        "x-office-calendar" => "calendar",
        "emblem-important" => "circle-alert",
        "weather-clear" => "sun",
        "alarm" => "alarm-clock",
        "avatar-default" => "user",
        "system-users" => "users",
        "emote-love" => "heart",
        "face-smile" | "smile" => "face-slightly-smiling",
        "airplane-mode" => "plane",
        "camera-web" => "camera",
        "audio-speakers" => "speaker",
        "bookmark-new" => "bookmark",
        "image-x-generic" => "image",
        "view-reveal" => "eye",
        other => other,
    }
}

/// A one-color icon, by Lucide or GNOME name.
pub fn icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(SharedString::from(format!("lucide/{}.svg", lucide(name))))
        .size(px(size))
        .flex_none()
        .text_color(color)
}
pub fn has_icon(name: &str) -> bool {
    Files::get(&format!("lucide/{}.svg", lucide(name))).is_some()
}

/// The icon of a protocol, as the wizard, the sidebar and tabs show it.
pub fn protocol_icon(protocol: &str) -> &'static str {
    let p = protocol.split(':').next().unwrap_or(protocol);
    let provider = protocol.split(':').nth(1).unwrap_or_default();
    match p {
        "ssh" => "terminal",
        "sftp" => "folder",
        "mosh" => "radio",
        "rdp" => "app-window",
        "vnc" => "monitor",
        "spice" => "monitor-smartphone",
        "winrm" => "square-terminal",
        "telnet" => "phone",
        "serial" => "cable",
        "kubernetes" => "ship-wheel",
        "web" => "globe",
        "local" => "square-terminal",
        "zerotrust" => match provider {
            "aws_ssm" | "gcp_iap" | "azure_bastion" | "azure_ssh" | "oci_bastion" => "cloud",
            "cloudflare" | "cloudflare_access" => "cloud",
            "tailscale" | "tailscale_ssh" => "network",
            "generic" => "square-chevron-right",
            _ => "shield",
        },
        _ => "terminal",
    }
}

pub fn card() -> Div {
    let p = pal();
    div()
        .flex()
        .flex_col()
        .w_full()
        .rounded(R_CARD)
        .bg(p.card)
        .overflow_hidden()
        .border_1()
        .border_color(p.line)
}

/// The knob of an on/off setting.
pub fn switch_view(on: bool) -> Div {
    let p = pal();
    div()
        .flex()
        .flex_none()
        .items_center()
        .w(px(38.))
        .h(px(20.))
        .rounded_full()
        .border_1()
        .border_color(if on { p.accent } else { p.outline })
        .bg(if on { p.tint(0.45) } else { p.button })
        .when(on, |d| d.justify_end())
        .child(
            div()
                .size(px(20.))
                .mx(px(-1.))
                .rounded_full()
                .bg(p.raised)
                .border_1()
                .border_color(if on { p.accent } else { p.outline })
                .shadow_sm(),
        )
}

pub fn check_view(on: bool) -> Div {
    let p = pal();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(18.))
        .rounded(px(4.))
        .border_1()
        .border_color(if on { p.accent } else { p.outline })
        .bg(if on { p.tint(0.35) } else { p.raised })
        .when(on, |d| d.child(icon("check", 13., p.fg)))
}

pub fn dot(color: Hsla) -> Div {
    div().size(px(8.)).flex_none().rounded_full().bg(color)
}

/// Shows its text while the pointer rests on an element.
pub struct Tip(pub SharedString);
impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if super::menu_open() {
            return div();
        }
        div().pt(px(8.)).child(
            div()
                .px(px(10.))
                .py(px(6.))
                .max_w(px(420.))
                .rounded(R_CONTROL)
                .bg(pal().popover)
                .border_1()
                .border_color(pal().outline)
                .shadow_md()
                .text_color(pal().fg)
                .text_size(px(13.))
                .child(self.0.clone()),
        )
    }
}
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}
