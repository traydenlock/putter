//! Colors, icons and small widgets with the look of the original (Adwaita).
use std::borrow::Cow;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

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
    pub line: Hsla,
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
fn alpha(v: u32, a: f32) -> Hsla {
    let mut c: Hsla = rgb(v).into();
    c.a = a;
    c
}
pub fn fade(mut c: Hsla, a: f32) -> Hsla {
    c.a *= a;
    c
}

thread_local! {
    static ACCENT: std::cell::Cell<u32> = const { std::cell::Cell::new(0x3584e4) };
}

/// Takes the accent color that the desktop uses.
pub fn read_desktop_accent() {
    let out = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "accent-color"])
        .output();
    let name = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().replace('\'', "")).unwrap_or_default();
    ACCENT.set(match name.as_str() {
        "teal" => 0x2190a4,
        "green" => 0x3a944a,
        "yellow" => 0xc88800,
        "orange" => 0xed5b00,
        "red" => 0xe62d42,
        "pink" => 0xd56199,
        "purple" => 0x9141ac,
        "slate" => 0x6f8396,
        _ => 0x3584e4,
    });
}

pub fn pal() -> Palette {
    let accent = ACCENT.get();
    if crate::ui::is_dark() {
        Palette {
            dark: true,
            fg: hex(0xffffff),
            dim: alpha(0xffffff, 0.6),
            window: hex(0x222226),
            header: hex(0x2e2e32),
            sidebar: hex(0x2e2e32),
            view: hex(0x1d1d20),
            card: alpha(0xffffff, 0.08),
            dialog: hex(0x36363a),
            popover: hex(0x36363a),
            line: alpha(0xffffff, 0.12),
            button: alpha(0xffffff, 0.1),
            hover: alpha(0xffffff, 0.08),
            accent: hex(accent),
            accent_text: hex(accent).blend(alpha(0xffffff, 0.4)),
            accent_fg: hex(0xffffff),
            ok: hex(0x57e389),
            warn: hex(0xffc252),
            error: hex(0xff938c),
        }
    } else {
        Palette {
            dark: false,
            fg: alpha(0x000006, 0.8),
            dim: alpha(0x000006, 0.55),
            window: hex(0xfafafb),
            header: hex(0xffffff),
            sidebar: hex(0xebebed),
            view: hex(0xffffff),
            card: hex(0xffffff),
            dialog: hex(0xfafafb),
            popover: hex(0xffffff),
            line: alpha(0x000006, 0.12),
            button: alpha(0x000006, 0.08),
            hover: alpha(0x000006, 0.06),
            accent: hex(accent),
            accent_text: hex(accent).blend(alpha(0x000000, 0.2)),
            accent_fg: hex(0xffffff),
            ok: hex(0x1b8553),
            warn: hex(0x905400),
            error: hex(0xc30000),
        }
    }
}

/// Gives the text fields of the component library the same colors.
pub fn apply_theme(cx: &mut App) {
    let p = pal();
    Theme::change(if p.dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    let t = Theme::global_mut(cx);
    t.colors.background = p.window;
    t.colors.foreground = p.fg;
    t.colors.muted_foreground = p.dim;
    t.colors.border = p.line;
    t.colors.caret = p.fg;
    t.colors.ring = p.accent;
    t.colors.selection = fade(p.accent, 0.4);
    t.font_size = px(14.);
}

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
        .rounded(px(12.))
        .bg(p.card)
        .overflow_hidden()
        .when(!p.dark, |d| d.border_1().border_color(p.line))
}

/// The knob of an on/off setting.
pub fn switch_view(on: bool) -> Div {
    let p = pal();
    div()
        .flex()
        .flex_none()
        .items_center()
        .w(px(46.))
        .h(px(26.))
        .p(px(3.))
        .rounded_full()
        .bg(if on { p.accent } else { fade(p.fg, 0.2) })
        .when(on, |d| d.justify_end())
        .child(div().size(px(20.)).rounded_full().bg(hex(0xffffff)).shadow_sm())
}

pub fn check_view(on: bool) -> Div {
    let p = pal();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(20.))
        .rounded(px(6.))
        .bg(if on { p.accent } else { fade(p.fg, 0.12) })
        .when(on, |d| d.child(icon("check", 14., p.accent_fg)))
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
                .rounded(px(9.))
                .bg(gpui_kit::black().opacity(0.85))
                .text_color(gpui_kit::white())
                .text_size(px(13.))
                .child(self.0.clone()),
        )
    }
}
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}
